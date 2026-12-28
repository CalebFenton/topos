//! Relations, labels and links of an issue, and the one call that reads all of its parts.

use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::{Method, ProblemType};

use crate::world::{Agent, Server};

async fn relate(agent: &Agent, path: &str) -> Result<Value, topos_api::Problem> {
    let [issue, how, other] = path.split(' ').collect::<Vec<_>>()[..] else {
        panic!("{path}: not `issue how other`");
    };
    let path = format!("/issues/{issue}/relations/{how}/{other}");
    agent.put(&path, Value::Null).await
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_relation_shows_on_both_issues(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["a", "b", "c"]).await;
    let [before, other] = [
        agent.get("/issues/ENG-1").await,
        agent.get("/issues/ENG-2").await,
    ];
    let head = agent.head().await;
    let one = relate(&agent, "ENG-1 blocked_by eng-2").await.unwrap();
    assert_eq!(one["blockedBy"], json!(["ENG-2"]));
    let two = agent.get("/issues/ENG-2").await;
    assert_eq!(two["blocks"], json!(["ENG-1"]));
    assert!(one["updatedAt"].as_str() > before["updatedAt"].as_str());
    assert!(two["updatedAt"].as_str() > other["updatedAt"].as_str());
    for (issue, field, to) in [
        ("ENG-1", "blockedBy", "ENG-2"),
        ("ENG-2", "blocks", "ENG-1"),
    ] {
        let log = agent
            .get(&format!("/changes?after={head}&issue={issue}"))
            .await;
        let expected = json!([{ field: { "from": [], "to": [to] } }]);
        assert_eq!(json!([log["items"][0]["changed"]]), expected);
        assert_eq!(log["items"].as_array().unwrap().len(), 1);
    }
}

/// A clock that is set back gives a write the time of the one before it.
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_relation_is_logged_in_the_microsecond_of_the_last_change(owner: PgPool) {
    // The server connects after this, and finds this clock before that of Postgres.
    sqlx::raw_sql(
        "create schema stopped;
         grant usage on schema stopped to topos_app;
         create function stopped.clock_timestamp() returns timestamptz language sql immutable
           return timestamptz '2026-12-28T00:00:00Z';
         do $$ begin
           execute format('alter database %I set search_path = stopped, pg_catalog, public',
                          current_database());
         end $$",
    )
    .execute(&owner)
    .await
    .unwrap();
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["a", "b", "c"]).await;
    let before = agent.updated("ENG-2").await;
    relate(&agent, "ENG-1 blocks ENG-2").await.unwrap();
    let new = json!({ "team": "ENG", "title": "d", "blocks": ["ENG-2"] });
    agent.post("/issues", new).await;
    let into = json!({ "into": "ENG-3" });
    agent.post("/issues/ENG-1/merge", into).await;
    let two = agent.get("/issues/ENG-2").await;
    assert_eq!(two["blockedBy"], json!(["ENG-3", "ENG-4"]));
    assert_eq!(
        agent.updated("ENG-2").await,
        before,
        "the clock stood still"
    );
    let log = agent.get("/changes?after=0&limit=200&issue=ENG-2").await;
    assert_eq!(log["items"].as_array().unwrap().len(), 4, "{log}");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_relation_that_is_there_already_is_no_change(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["a", "b", "c"]).await;
    relate(&agent, "ENG-1 blocked_by ENG-2").await.unwrap();
    let two = agent.get("/issues/ENG-2").await;
    let head = agent.head().await;
    assert_eq!(relate(&agent, "ENG-2 blocks ENG-1").await.unwrap(), two);
    relate(&agent, "ENG-3 related ENG-1").await.unwrap();
    relate(&agent, "ENG-1 related ENG-3").await.unwrap();
    assert_eq!(agent.head().await, head + 2);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_relation_ends_on_both_issues(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["a", "b", "c"]).await;
    relate(&agent, "ENG-3 related ENG-1").await.unwrap();
    let gone = agent.delete("/issues/ENG-1/relations/related/ENG-3").await;
    assert_eq!(gone.unwrap()["related"], json!([]));
    assert_eq!(agent.get("/issues/ENG-3").await["related"], json!([]));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_unknown_relation_names_those_there_are(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["a", "b"]).await;
    let problem = relate(&agent, "ENG-1 hates ENG-2").await.unwrap_err();
    assert_eq!((problem.status, problem.candidates.len()), (404, 5));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn no_chain_of_relations_returns_to_its_start(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["a", "b", "c"]).await;
    for how in ["blocks", "duplicate_of"] {
        relate(&agent, &format!("ENG-1 {how} ENG-2")).await.unwrap();
        relate(&agent, &format!("ENG-2 {how} ENG-3")).await.unwrap();
        let back = format!("ENG-3 {how} ENG-1");
        let problem = relate(&agent, &back).await.unwrap_err();
        assert_eq!(problem.r#type, ProblemType::Cycle);
        assert_eq!(problem.path, ["ENG-3", "ENG-1", "ENG-2", "ENG-3"]);
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_has_no_relation_to_itself(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["a"]).await;
    for how in ["blocks", "duplicated_by", "related"] {
        let itself = format!("ENG-1 {how} ENG-1");
        let problem = relate(&agent, &itself).await.unwrap_err();
        assert_eq!(problem.r#type, ProblemType::Cycle, "{how}");
        assert_eq!(problem.path, ["ENG-1", "ENG-1"]);
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_new_issue_closes_no_loop(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["a", "b", "c", "d"]).await;
    relate(&agent, "ENG-1 blocks ENG-2").await.unwrap();
    relate(&agent, "ENG-2 blocks ENG-3").await.unwrap();
    let new = json!({ "team": "ENG", "title": "e", "blocks": ["ENG-1"], "blockedBy": ["ENG-3"] });
    let refused = agent.request(topos_api::Method::Post, "/issues", new).await;
    assert_eq!(refused.unwrap_err().r#type, ProblemType::Cycle);
    let new = json!({ "team": "ENG", "title": "e", "blocks": ["ENG-1", "ENG-4"] });
    assert_eq!(agent.post("/issues", new).await["key"], "ENG-5");
    let four = agent.get("/issues/ENG-4").await;
    assert_eq!(four["blockedBy"], json!(["ENG-5"]));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn of_two_relations_at_once_that_make_a_loop_one_is_refused(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["x", "y"]).await;
    let (one, two) = tokio::join!(
        relate(&agent, "ENG-1 blocks ENG-2"),
        relate(&agent, "ENG-2 blocks ENG-1")
    );
    assert_eq!(u8::from(one.is_ok()) + u8::from(two.is_ok()), 1);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_duplicate_is_closed_in_the_same_write(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["a", "b", "c"]).await;
    let head = agent.head().await;
    let one = relate(&agent, "ENG-1 duplicate_of ENG-2").await.unwrap();
    assert_eq!(
        (&one["duplicateOf"], &one["status"]),
        (&json!("ENG-2"), &json!("Canceled"))
    );
    assert!(one["canceledAt"].is_string());
    let log = agent
        .get(&format!("/changes?after={head}&issue=ENG-1"))
        .await;
    assert_eq!(log["items"].as_array().unwrap().len(), 1, "one write");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_duplicates_one_other(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["a", "b", "c"]).await;
    relate(&agent, "ENG-1 duplicate_of ENG-2").await.unwrap();
    let problem = relate(&agent, "ENG-3 duplicated_by ENG-1")
        .await
        .unwrap_err();
    assert_eq!(problem.r#type, ProblemType::AlreadyDuplicate);
    assert_eq!(problem.existing.as_deref(), Some("ENG-2"));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_duplicate_that_is_closed_keeps_its_status(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["a", "b", "c"]).await;
    let done = json!({ "status": "Done" });
    agent.patch("/issues/ENG-3", done).await.unwrap();
    relate(&agent, "ENG-2 duplicated_by ENG-3").await.unwrap();
    let three = agent.get("/issues/ENG-3").await;
    assert_eq!(three["status"], "Done");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_that_is_no_duplicate_any_more_stays_closed(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["a", "b"]).await;
    relate(&agent, "ENG-1 duplicate_of ENG-2").await.unwrap();
    let path = "/issues/ENG-1/relations/duplicate_of/ENG-2";
    let one = agent.delete(path).await.unwrap();
    assert_eq!(
        (&one["duplicateOf"], &one["status"]),
        (&Value::Null, &json!("Canceled"))
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_has_each_label_once_and_in_order(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    for name in ["Zeta", "alpha"] {
        agent.post("/labels", json!({ "name": name })).await;
    }
    let new = json!({ "team": "ENG", "title": "a", "labels": ["zeta", "alpha", "Zeta"] });
    let one = agent.post("/issues", new).await;
    assert_eq!(one["labels"], json!(["alpha", "Zeta"]));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_label_that_is_not_there_names_the_nearest(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.post("/labels", json!({ "name": "alpha" })).await;
    agent.issues(["a"]).await;
    let wrong = json!({ "addLabels": ["alpha", "alphas"] });
    let problem = agent.patch("/issues/ENG-1", wrong).await.unwrap_err();
    assert_eq!(problem.violations[0].field, "addLabels[1]");
    assert_eq!(problem.violations[0].candidates[0], "alpha");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_label_leaves_every_issue_when_it_goes(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    for name in ["Zeta", "alpha"] {
        agent.post("/labels", json!({ "name": name })).await;
    }
    let new = json!({ "team": "ENG", "title": "a", "labels": ["alpha", "Zeta"] });
    agent.post("/issues", new).await;
    let head = agent.head().await;
    agent.delete("/labels/zeta").await.unwrap();
    let log = agent
        .get(&format!("/changes?after={head}&issue=ENG-1"))
        .await;
    let change = json!({ "labels": { "from": ["alpha", "Zeta"], "to": ["alpha"] } });
    assert_eq!(log["items"][0]["changed"], change);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_labels_that_an_issue_has_already_are_no_change(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.post("/labels", json!({ "name": "alpha" })).await;
    let new = json!({ "team": "ENG", "title": "a", "labels": ["alpha"] });
    let one = agent.post("/issues", new).await;
    let head = agent.head().await;
    let same = json!({ "labels": ["ALPHA"], "removeLabels": [] });
    let now = agent.patch("/issues/ENG-1", same).await.unwrap();
    assert_eq!(now["updatedAt"], one["updatedAt"]);
    assert_eq!(agent.head().await, head);
}

/// Path of the link of an issue that has this URL.
pub async fn link_to(agent: &Agent, issue: &str, url: &str) -> Option<String> {
    let path = format!("/issues/{issue}/links");
    let links = agent.request(Method::Get, &path, Value::Null).await.ok()?;
    let mut links = links["items"].as_array().unwrap().iter();
    let link = links.find(|link| link["url"] == url)?;
    Some(format!("/links/{}", link["id"].as_str().unwrap()))
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_has_one_link_for_each_url(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["a"]).await;
    let links = "/issues/ENG-1/links";
    let created = agent.updated("ENG-1").await;
    let put = |url: &str, title: Option<Value>| {
        let mut link = json!({ "url": url });
        if let Some(title) = title {
            link["title"] = title;
        }
        agent.request(Method::Post, links, link)
    };
    let first = put("HTTPS://GitHub.com:443/acme/api/../api/pull/7", None);
    let first = first.await.unwrap();
    assert_eq!(first["url"], "https://github.com/acme/api/pull/7");
    let url = "https://github.com/acme/api/pull/7";
    let titled = put(url, Some(json!("Fix it"))).await.unwrap();
    assert_eq!(
        (&titled["id"], &titled["title"]),
        (&first["id"], &json!("Fix it"))
    );
    assert_eq!(put(url, None).await.unwrap()["title"], "Fix it");
    let bare = put(url, Some(Value::Null)).await.unwrap();
    assert_eq!(bare["title"], Value::Null);
    assert!(agent.updated("ENG-1").await > created);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_link_is_a_whole_web_address(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["a"]).await;
    for wrong in [
        "javascript:alert(1)",
        "data:text/html,x",
        "file:///etc/passwd",
        "github.com/acme",
        "https://",
        &format!("https://example.com/{}", "é".repeat(400)),
    ] {
        let link = json!({ "url": wrong });
        let refused = agent
            .request(Method::Post, "/issues/ENG-1/links", link)
            .await;
        let problem = refused.unwrap_err();
        assert_eq!(problem.violations[0].field, "url", "{wrong}");
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_link_is_read_and_deleted_by_its_id(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["a"]).await;
    let links = "/issues/ENG-1/links";
    let first = agent
        .post(links, json!({ "url": "https://a.test/1" }))
        .await;
    let link = format!("/links/{}", first["id"].as_str().unwrap());
    assert_eq!(agent.get(&link).await, first);
    agent.delete(&link).await.unwrap();
    let gone = agent.delete(&link).await.unwrap_err();
    assert_eq!(gone.r#type, ProblemType::NotFound);
    assert_eq!(agent.get(links).await["items"], json!([]));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn one_call_reads_the_issue_and_what_is_around_it(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["Parent", "Blocker", "Asked"]).await;
    let edit = json!({ "parent": "ENG-1", "description": "Text" });
    agent.patch("/issues/ENG-3", edit).await.unwrap();
    let child = json!({ "team": "ENG", "title": "Child", "parent": "ENG-3", "blocks": ["ENG-3"] });
    agent.post("/issues", child).await;
    relate(&agent, "ENG-2 blocks ENG-3").await.unwrap();
    let link = json!({ "url": "https://github.com/acme/api/pull/7" });
    agent.post("/issues/ENG-3/links", link).await;

    let context = agent.get("/issues/ENG-3/context").await;
    let issue = agent.get("/issues/ENG-3").await;
    for (field, value) in issue.as_object().unwrap() {
        assert_eq!(&context[field], value, "{field}");
    }
    let around = context["issues"].as_array().unwrap().iter();
    let around: Vec<_> = around
        .map(|near| ["type", "key", "title", "status"].map(|f| near[f].as_str().unwrap()))
        .collect();
    assert_eq!(
        around,
        [
            ["parent", "ENG-1", "Parent", "Backlog"],
            ["blocked_by", "ENG-2", "Blocker", "Backlog"],
            ["blocked_by", "ENG-4", "Child", "Backlog"],
            ["sub_issue", "ENG-4", "Child", "Backlog"],
        ]
    );
    assert_eq!(context["links"].as_array().unwrap().len(), 1);
    let few = agent.get("/issues/ENG-3/context?fields=key,links").await;
    assert_eq!(few.as_object().unwrap().len(), 2);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_comments_after_the_first_200_are_on_the_next_page(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["Asked"]).await;
    for n in 0..203 {
        let body = json!({ "body": format!("{n}") });
        agent.post("/issues/ENG-1/comments", body).await;
    }
    let context = agent.get("/issues/ENG-1/context").await;
    let bodies = |comments: &Value| -> Vec<_> {
        let comments = comments.as_array().unwrap().iter();
        comments
            .map(|c| c["body"].as_str().unwrap().to_owned())
            .collect()
    };
    let mut all = bodies(&context["comments"]);
    let cursor = context["nextCursor"].as_str().unwrap();
    let rest = agent
        .get(&format!("/issues/ENG-1/comments?cursor={cursor}"))
        .await;
    all.extend(bodies(&rest["items"]));
    assert_eq!(rest["nextCursor"], Value::Null);
    let expected: Vec<_> = (0..203).map(|n| n.to_string()).collect();
    assert_eq!(all, expected);
}
