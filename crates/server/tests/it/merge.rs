use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::{Method, ProblemType};

use crate::world::{Agent, Server};

async fn merge(agent: &Agent, issue: &str, into: &str) -> Result<Value, topos_api::Problem> {
    let path = format!("/issues/{issue}/merge");
    agent
        .request(Method::Post, &path, json!({ "into": into }))
        .await
}

async fn relate(agent: &Agent, issue: &str, how: &str, other: &str) {
    let path = format!("/issues/{issue}/relations/{how}/{other}");
    agent.put(&path, Value::Null).await.unwrap();
}

async fn context(agent: &Agent, issue: &str) -> Value {
    agent.get(&format!("/issues/{issue}/context")).await
}

fn field<'a>(list: &'a Value, name: &str) -> Vec<&'a str> {
    let list = list.as_array().unwrap().iter();
    list.map(|one| one[name].as_str().unwrap()).collect()
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_merge_loses_nothing_and_both_keys_live(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let ops = json!({ "key": "OPS", "name": "Ops" });
    agent.post("/teams", ops).await;
    let [stays, waits, child, blocker] = agent.issues(["stays", "waits", "child", "blocker"]).await;
    let new = json!({
        "team": "OPS", "title": "Goes", "description": "What was *seen*.",
        "blocks": [waits, stays], "blockedBy": [blocker]
    });
    let goes = agent.post("/issues", new).await;
    let goes = goes["key"].as_str().unwrap();
    let path = format!("/issues/{goes}");
    let moved = agent.patch(&path, json!({ "team": "ENG" })).await.unwrap();
    let moved = moved["key"].as_str().unwrap().to_owned();
    agent
        .patch(&format!("/issues/{child}"), json!({ "parent": moved }))
        .await
        .unwrap();
    relate(&agent, &stays, "blocks", &waits).await;
    for (issue, text) in [(&moved, "first"), (&stays, "second"), (&moved, "third")] {
        let comment = json!({ "body": text });
        agent
            .post(&format!("/issues/{issue}/comments"), comment)
            .await;
    }
    for (issue, url) in [
        (&moved, "https://a.test/1"),
        (&moved, "https://a.test/2"),
        (&stays, "https://a.test/1"),
    ] {
        let link = json!({ "url": url });
        agent.post(&format!("/issues/{issue}/links"), link).await;
    }

    let merged = merge(&agent, &moved, &stays).await.unwrap();
    assert_eq!(merged["key"], json!(stays));
    assert_eq!(merged["title"], "stays");
    assert_eq!(
        (&merged["blocks"], &merged["blockedBy"]),
        (&json!([waits]), &json!([blocker]))
    );
    assert_eq!(merged["subIssues"]["total"], 1);
    for key in [goes, &moved, &stays] {
        assert_eq!(agent.get(&format!("/issues/{key}")).await, merged, "{key}");
    }
    let whole = context(&agent, goes).await;
    assert_eq!(
        field(&whole["links"], "url"),
        ["https://a.test/2", "https://a.test/1"]
    );
    let comments = field(&whole["comments"], "body");
    assert_eq!(comments[..3], ["first", "second", "third"]);
    assert!(comments[3].starts_with(&format!("{moved} was merged into this issue. caleb ")));
    assert!(comments[3].ends_with("# Goes\n\nWhat was *seen*."));
    assert_eq!(whole["comments"][0]["issue"], json!(stays));
    let list = agent.get("/issues?sort=created").await;
    assert_eq!(
        field(&list["items"], "key"),
        [&stays, &waits, &child, &blocker]
    );

    let head = agent.head().await;
    assert_eq!(merge(&agent, &moved, &stays).await.unwrap(), merged);
    assert_eq!(agent.head().await, head);
    assert_eq!(agent.issues(["new"]).await, ["ENG-6"]);
    let log = agent
        .get(&format!("/changes?after=0&limit=200&issue={goes}"))
        .await;
    let log = log["items"].as_array().unwrap();
    assert!(
        log.iter()
            .any(|row| row["handle"] == json!(goes) && row["op"] == "create")
    );
    assert!(log.iter().all(|row| row["issue"] == json!(stays)));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_merge_closes_no_loop(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let [top, goes, branch, stays, other] = agent
        .issues(["top", "goes", "branch", "stays", "other"])
        .await;
    let chain = [
        (&goes, &top),
        (&branch, &goes),
        (&stays, &branch),
        (&other, &goes),
    ];
    for (issue, parent) in chain {
        let under = json!({ "parent": parent });
        agent
            .patch(&format!("/issues/{issue}"), under)
            .await
            .unwrap();
    }
    merge(&agent, &goes, &stays).await.unwrap();
    for (issue, parent) in [(&branch, &top), (&stays, &branch), (&other, &stays)] {
        let issue = agent.get(&format!("/issues/{issue}")).await;
        assert_eq!(issue["parent"], json!(parent));
    }

    let [a, between, b, original] = agent.issues(["a", "between", "b", "original"]).await;
    relate(&agent, &a, "blocks", &between).await;
    relate(&agent, &between, "blocks", &b).await;
    let head = agent.head().await;
    let problem = merge(&agent, &a, &b).await.unwrap_err();
    assert_eq!(problem.r#type, ProblemType::Cycle);
    let into_nothing = merge(&agent, &a, "ENG-99").await.unwrap_err();
    assert_eq!(into_nothing.violations[0].field, "into");
    assert_eq!(agent.head().await, head);

    relate(&agent, &a, "duplicate_of", &original).await;
    let merged = merge(&agent, &a, &original).await.unwrap();
    assert_eq!(merged["duplicatedBy"], json!([]));
    assert_eq!(merged["blocks"], json!([between]));

    agent.delete(&format!("/issues/{b}")).await.unwrap();
    for (from, to) in [(&b, &original), (&original, &b)] {
        let problem = merge(&agent, from, to).await.unwrap_err();
        assert_eq!(problem.r#type, ProblemType::InTrash);
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn in_the_trash_the_parts_are_read_only_and_block_nothing(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let [blocker, waits] = agent.issues(["blocker", "waits"]).await;
    relate(&agent, &blocker, "blocks", &waits).await;
    let of = |rest: &str| format!("/issues/{blocker}/{rest}");
    let comment = agent
        .post(&of("comments"), json!({ "body": "hunter2" }))
        .await;
    let comment = format!("/comments/{}", comment["id"].as_str().unwrap());
    let link = json!({ "url": "https://a.test/hunter2" });
    let made = agent.post(&of("links"), link.clone()).await;
    let made = format!("/links/{}", made["id"].as_str().unwrap());
    let blocked = async || {
        agent.get("/issues?filter=blocked:yes").await["items"]
            .as_array()
            .unwrap()
            .len()
    };
    assert_eq!(blocked().await, 1);

    agent.delete(&format!("/issues/{blocker}")).await.unwrap();
    assert_eq!(blocked().await, 0);
    let near = &context(&agent, &waits).await["issues"][0];
    assert_eq!(
        (&near["key"], &near["trashed"]),
        (&json!(blocker), &json!(true))
    );
    let head = agent.head().await;
    let related = format!("/issues/{waits}/relations/blocked_by/{blocker}");
    for problem in [
        agent
            .request(Method::Post, &of("comments"), json!({ "body": "x" }))
            .await,
        agent.patch(&comment, json!({ "body": "x" })).await,
        agent.delete(&comment).await,
        agent.request(Method::Post, &of("links"), link).await,
        agent.delete(&made).await,
        agent.delete(&related).await,
    ] {
        assert_eq!(problem.unwrap_err().r#type, ProblemType::InTrash);
    }
    assert_eq!(agent.head().await, head);

    sqlx::raw_sql(
        "begin; set local session_replication_role = replica;
         update issues set trashed_at = now() - interval '31 days' where number = 1; commit",
    )
    .execute(&server.owner)
    .await
    .unwrap();
    server.store.prune().await.unwrap();
    assert_eq!(
        agent.get(&format!("/issues/{waits}")).await["blockedBy"],
        json!([])
    );
    let log = agent.get(&format!("/changes?after={head}")).await;
    let mut kinds = field(&log["items"], "object");
    kinds.sort_unstable();
    assert_eq!(kinds, ["comment", "issue", "issue", "link"]);
    let all = agent.get("/changes?after=0&limit=200").await.to_string();
    assert!(!all.contains("hunter2"), "{all}");
}
