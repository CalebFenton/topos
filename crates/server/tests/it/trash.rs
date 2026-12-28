//! What goes to the trash: how it reads there, how it comes back, and how it ends after 30 days.

use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::{Method, Problem, ProblemType};

use crate::acme::{a_month_later, field, keys, two_teams};
use crate::batch;
use crate::world::{Agent, Server};

async fn trash(agent: &Agent, issue: &str) {
    let answer = agent.delete(&format!("/issues/{issue}")).await.unwrap();
    assert_eq!(answer, Value::Null);
}

async fn put_under(agent: &Agent, issue: &str, parent: &str) -> Result<Value, Problem> {
    let path = format!("/issues/{issue}");
    agent.patch(&path, json!({ "parent": parent })).await
}

async fn erase(server: &Server) {
    a_month_later(&server.owner).await;
    server.store.prune().await.unwrap();
}

/// Every text that the database still has.
async fn texts(server: &Server) -> String {
    let texts: Vec<String> = sqlx::query_scalar(
        "select changed::text from changes
         union all select title from issues union all select description from description_versions
         union all select body from comments union all select body from comment_versions
         union all select name from files union all select url from links",
    )
    .fetch_all(&server.owner)
    .await
    .unwrap();
    texts.join("\n")
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_in_the_trash_is_in_no_list_unless_asked(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent.issues(["top", "middle", "low"]).await;
    put_under(&agent, "ENG-2", "ENG-1").await.unwrap();
    put_under(&agent, "ENG-3", "ENG-2").await.unwrap();
    trash(&agent, "ENG-2").await;
    assert!(agent.get("/issues/ENG-2").await["trashedAt"].is_string());
    assert_eq!(keys(&agent, "sort=created").await, ["ENG-1", "ENG-3"]);
    let roots = keys(&agent, "filter=parent:none&sort=created").await;
    assert_eq!(roots, ["ENG-1", "ENG-3"], "its child has no parent to show");
    assert_eq!(keys(&agent, "filter=trashed:yes").await, ["ENG-2"]);
    assert_eq!(agent.get("/issues/ENG-1").await["subIssues"]["total"], 0);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn to_trash_an_issue_twice_changes_nothing(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent.issues(["one"]).await;
    trash(&agent, "ENG-1").await;
    let (head, trashed) = (agent.head().await, agent.get("/issues/ENG-1").await);
    trash(&agent, "ENG-1").await;
    assert_eq!(
        agent.get("/issues/ENG-1").await,
        trashed,
        "the 30 days go on"
    );
    assert_eq!(agent.head().await, head);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_in_the_trash_takes_no_change_and_no_reference(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent.issues(["one", "gone"]).await;
    trash(&agent, "ENG-2").await;
    for (issue, change) in [
        ("ENG-2", json!({ "title": "changed" })),
        ("ENG-1", json!({ "parent": "ENG-2" })),
        ("ENG-1", json!({ "rankAfter": "ENG-2" })),
    ] {
        let path = format!("/issues/{issue}");
        let problem = agent.patch(&path, change.clone()).await.unwrap_err();
        assert_eq!(problem.r#type, ProblemType::InTrash, "{change}");
        assert_eq!(problem.existing.as_deref(), Some("ENG-2"), "{change}");
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_parent_in_the_trash_still_makes_a_loop(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent.issues(["top", "middle", "low"]).await;
    put_under(&agent, "ENG-2", "ENG-1").await.unwrap();
    put_under(&agent, "ENG-3", "ENG-2").await.unwrap();
    trash(&agent, "ENG-2").await;
    let problem = put_under(&agent, "ENG-1", "ENG-3").await.unwrap_err();
    assert_eq!(problem.r#type, ProblemType::Cycle);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_status_is_in_use_by_an_issue_in_the_trash(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    let odd = json!({ "name": "Odd", "category": "started" });
    agent.post("/teams/ENG/statuses", odd).await;
    let new = json!({ "team": "ENG", "title": "one", "status": "Odd" });
    agent.post("/issues", new).await;
    trash(&agent, "ENG-1").await;
    let odd = "/teams/ENG/statuses/Odd";
    let problem = agent.delete(odd).await.unwrap_err();
    assert_eq!((problem.count, problem.trashed_count), (Some(0), Some(1)));
    agent.delete(&format!("{odd}?moveTo=Todo")).await.unwrap();
    assert_eq!(agent.get("/issues/ENG-1").await["status"], "Todo");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_restored_issue_is_as_it_was(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent.issues(["top", "middle", "low"]).await;
    put_under(&agent, "ENG-2", "ENG-1").await.unwrap();
    put_under(&agent, "ENG-3", "ENG-2").await.unwrap();
    let before = agent.get("/issues/ENG-2").await;
    trash(&agent, "ENG-2").await;
    let mut restored = agent.post("/issues/ENG-2/restore", Value::Null).await;
    restored["updatedAt"] = before["updatedAt"].clone();
    assert_eq!(restored, before);
    assert_eq!(agent.get("/issues/ENG-1").await["subIssues"]["total"], 1);
    let log = agent.get("/changes?after=0&issue=ENG-2&limit=200").await;
    assert_eq!(field(&log, "op"), ["create", "update", "trash", "restore"]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_in_the_trash_blocks_nothing(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent.issues(["blocker", "waits"]).await;
    let related = "/issues/ENG-1/relations/blocks/ENG-2";
    agent.put(related, Value::Null).await.unwrap();
    assert_eq!(keys(&agent, "filter=blocked:yes").await, ["ENG-2"]);
    trash(&agent, "ENG-1").await;
    assert_eq!(keys(&agent, "filter=blocked:yes").await, [""; 0]);
    let near = &agent.get("/issues/ENG-2/context").await["issues"][0];
    assert_eq!(
        (&near["key"], &near["trashed"]),
        (&json!("ENG-1"), &json!(true))
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_parts_of_an_issue_in_the_trash_are_read_only(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent.issues(["gone", "waits"]).await;
    let (comments, links) = ("/issues/ENG-1/comments", "/issues/ENG-1/links");
    let (words, url) = (json!({ "body": "x" }), json!({ "url": "https://a.test/1" }));
    let comment = agent.post(comments, words.clone()).await;
    let comment = format!("/comments/{}", comment["id"].as_str().unwrap());
    let link = agent.post(links, url.clone()).await;
    let link = format!("/links/{}", link["id"].as_str().unwrap());
    let related = "/issues/ENG-2/relations/blocked_by/ENG-1";
    agent.put(related, Value::Null).await.unwrap();
    trash(&agent, "ENG-1").await;
    let head = agent.head().await;
    for (method, path, body) in [
        (Method::Post, comments, words.clone()),
        (Method::Patch, &comment, words),
        (Method::Delete, &comment, Value::Null),
        (Method::Post, links, url),
        (Method::Delete, &link, Value::Null),
        (Method::Delete, related, Value::Null),
    ] {
        let refused = agent.request(method, path, body).await.unwrap_err();
        assert_eq!(refused.r#type, ProblemType::InTrash, "{method:?} {path}");
    }
    assert_eq!(agent.head().await, head);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_trash_keeps_an_issue_for_30_days(owner: PgPool) {
    let (server, agent) = two_teams(owner).await;
    agent.issues(["old", "fresh"]).await;
    for issue in ["ENG-1", "ENG-2"] {
        trash(&agent, issue).await;
    }
    sqlx::raw_sql(
        "begin; set local session_replication_role = replica;
         update issues set trashed_at = now() - interval '30 days 1 minute' where number = 1;
         update issues set trashed_at = now() - interval '29 days 23 hours' where number = 2;
         commit",
    )
    .execute(&server.owner)
    .await
    .unwrap();
    server.store.prune().await.unwrap();
    assert_eq!(keys(&agent, "filter=trashed:yes").await, ["ENG-2"]);
    let gone = agent.request(Method::Get, "/issues/ENG-1", Value::Null);
    assert_eq!(gone.await.unwrap_err().status, 404);
    assert_eq!(
        agent.issues(["next"]).await,
        ["ENG-3"],
        "its key stays taken"
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_end_of_an_issue_is_logged_without_its_fields(owner: PgPool) {
    let (server, agent) = two_teams(owner).await;
    agent.issues(["one"]).await;
    trash(&agent, "ENG-1").await;
    let head = agent.head().await;
    erase(&server).await;
    let log = agent.changes_after(head).await;
    let [end] = &log["items"].as_array().unwrap()[..] else {
        panic!("{log}")
    };
    assert_eq!(
        (&end["op"], &end["handle"]),
        (&json!("delete"), &json!("ENG-1"))
    );
    assert_eq!(end["changed"], json!({}));
    let topos = json!({ "user": null, "agent": false, "client": "topos" });
    assert_eq!(end["actor"], topos);
    let head = agent.head().await;
    server.store.prune().await.unwrap();
    assert_eq!(agent.head().await, head, "there is nothing left to erase");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_erased_issue_leaves_none_of_its_texts(owner: PgPool) {
    let (server, agent) = two_teams(owner).await;
    let secret = json!({ "team": "ENG", "title": "hunter2", "description": "hunter2 again" });
    agent.post("/issues", secret).await;
    let text = json!({ "description": "third hunter2", "descriptionVersion": 1 });
    agent.patch("/issues/ENG-1", text).await.unwrap();
    agent
        .post("/issues/ENG-1/comments", json!({ "body": "hunter2" }))
        .await;
    let link = json!({ "url": "https://a.test/hunter2" });
    agent.post("/issues/ENG-1/links", link).await;
    assert!(texts(&server).await.contains("hunter2"));
    trash(&agent, "ENG-1").await;
    erase(&server).await;
    assert!(!texts(&server).await.contains("hunter2"));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_erased_issue_leaves_the_issues_that_named_it(owner: PgPool) {
    let (server, agent) = two_teams(owner).await;
    agent.issues(["gone", "waits"]).await;
    let related = "/issues/ENG-1/relations/blocks/ENG-2";
    agent.put(related, Value::Null).await.unwrap();
    // More than one write of the clean-up takes.
    let children: Vec<_> = (0..250)
        .map(|n| json!({ "team": "OPS", "title": n.to_string(), "parent": "ENG-1" }))
        .collect();
    for some in children.chunks(50) {
        agent.send(batch::create(&json!(some))).await.unwrap();
    }
    trash(&agent, "ENG-1").await;
    let head = agent.head().await;
    erase(&server).await;
    assert_eq!(agent.get("/issues/ENG-2").await["blockedBy"], json!([]));
    let (mut freed, mut after) = (0, head);
    loop {
        let log = agent
            .get(&format!("/changes?after={after}&limit=200"))
            .await;
        let rows = log["items"].as_array().unwrap();
        let Some(last) = rows.last() else { break };
        after = last["seq"].as_i64().unwrap();
        let orphan =
            |row: &&Value| row["changed"]["parent"]["to"].is_null() && row["op"] == "update";
        freed += rows
            .iter()
            .filter(|row| row["changed"].get("parent").is_some())
            .filter(orphan)
            .count();
    }
    assert_eq!(
        freed,
        children.len(),
        "each child logs that its parent went"
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn after_30_days_a_comment_and_a_file_are_erased(owner: PgPool) {
    let (server, agent) = two_teams(owner).await;
    agent.issues(["one"]).await;
    let file = agent.upload("hunter2.log", b"hunter2").await.unwrap();
    let comments = "/issues/ENG-1/comments";
    let secret = agent.post(comments, json!({ "body": "hunter2" })).await;
    let comment = format!("/comments/{}", secret["id"].as_str().unwrap());
    let edited = json!({ "body": "hunter2, edited" });
    agent.patch(&comment, edited).await.unwrap();
    // A text that stays names the file, or the file would go with the comment.
    let shown = json!({ "body": format!("See [it](/files/{})", file.id) });
    agent.post(comments, shown).await;
    agent.delete(&comment).await.unwrap();
    agent.delete(&format!("/files/{}", file.id)).await.unwrap();
    server.store.prune().await.unwrap();
    assert!(
        texts(&server).await.contains("hunter2"),
        "not before the time"
    );

    let (head, updated) = (agent.head().await, agent.updated("ENG-1").await);
    erase(&server).await;
    assert_eq!(agent.updated("ENG-1").await, updated, "it is no news");
    let restore = format!("/files/{}/restore", file.id);
    for (method, path) in [
        (Method::Get, &comment),
        (Method::Get, &format!("{comment}/versions")),
        (Method::Post, &restore),
    ] {
        let gone = agent.request(method, path, Value::Null).await;
        assert_eq!(gone.unwrap_err().status, 404, "{path}");
    }
    let log = agent.get(&format!("/changes?after={head}")).await;
    assert_eq!(field(&log, "op"), ["delete", "delete"]);
    assert_eq!(field(&log, "object"), ["comment", "file"]);
    assert_eq!(log["items"][0]["actor"]["client"], "topos");
    assert!(!texts(&server).await.contains("hunter2"));
}

/// A write holds the workspace, so the clean-up makes many short ones.
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_trash_empties_in_writes_of_at_most_200_rows(owner: PgPool) {
    let (server, agent) = two_teams(owner).await;
    agent.issues(["one"]).await;
    sqlx::raw_sql(
        "begin; set local session_replication_role = replica;
         insert into comments (workspace_id, id, issue_id, body, created_by_is_agent,
                               created_by_client, created_at, updated_at, trashed_at)
           select workspace_id, uuidv7(), id, 'x', true, 'test', now(), now(), now()
           from issues, generate_series(1, 250);
         insert into files (workspace_id, id, name, content_type, size, created_by_is_agent,
                            created_by_client, created_at, trashed_at)
           select id, uuidv7(), 'x', 'text/plain', 1, true, 'test', now(), now()
           from workspaces, generate_series(1, 250);
         commit",
    )
    .execute(&server.owner)
    .await
    .unwrap();
    erase(&server).await;
    let writes = "select count(*) from changes where op = 'delete' group by txid";
    let writes = sqlx::query_scalar::<_, i64>(writes).fetch_all(&server.owner);
    let writes = writes.await.unwrap();
    assert!(writes.iter().all(|rows| *rows <= 200), "{writes:?}");
    let left = "select (select count(*) from comments) + (select count(*) from files)";
    let left = sqlx::query_scalar::<_, i64>(left).fetch_one(&server.owner);
    assert_eq!(left.await.unwrap(), 0);
}
