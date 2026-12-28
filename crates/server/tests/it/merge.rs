//! `POST /issues/{issue}/merge`: one issue takes in another, and nothing is lost.

use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::{Method, Problem, ProblemType};

use crate::acme::{field, keys, two_teams};
use crate::world::Agent;

async fn merge(agent: &Agent, issue: &str, into: &str) -> Result<Value, Problem> {
    let path = format!("/issues/{issue}/merge");
    let into = json!({ "into": into });
    agent.request(Method::Post, &path, into).await
}

async fn relate(agent: &Agent, issue: &str, how: &str, other: &str) {
    let path = format!("/issues/{issue}/relations/{how}/{other}");
    agent.put(&path, Value::Null).await.unwrap();
}

async fn put_under(agent: &Agent, issue: &str, parent: &str) {
    let path = format!("/issues/{issue}");
    let under = json!({ "parent": parent });
    agent.patch(&path, under).await.unwrap();
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_merge_brings_relations_and_sub_issues(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent
        .issues(["stays", "goes", "waits", "blocker", "child"])
        .await;
    relate(&agent, "ENG-1", "blocks", "ENG-3").await;
    for (how, other) in [
        ("blocks", "ENG-3"),
        ("blocks", "ENG-1"),
        ("blocked_by", "ENG-4"),
    ] {
        relate(&agent, "ENG-2", how, other).await;
    }
    put_under(&agent, "ENG-5", "ENG-2").await;
    let merged = merge(&agent, "ENG-2", "ENG-1").await.unwrap();
    assert_eq!(
        (&merged["key"], &merged["title"]),
        (&json!("ENG-1"), &json!("stays"))
    );
    // Each once, and none to itself.
    assert_eq!(merged["blocks"], json!(["ENG-3"]));
    assert_eq!(merged["blockedBy"], json!(["ENG-4"]));
    assert_eq!(merged["subIssues"]["total"], 1);
    assert_eq!(agent.get("/issues/ENG-5").await["parent"], "ENG-1");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_merge_brings_links_and_comments_in_their_order(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent.issues(["stays", "goes"]).await;
    for (issue, text) in [("ENG-2", "first"), ("ENG-1", "second"), ("ENG-2", "third")] {
        let path = format!("/issues/{issue}/comments");
        agent.post(&path, json!({ "body": text })).await;
    }
    for (issue, page) in [("ENG-2", 1), ("ENG-2", 2), ("ENG-1", 1)] {
        let link = json!({ "url": format!("https://a.test/{page}") });
        agent.post(&format!("/issues/{issue}/links"), link).await;
    }
    merge(&agent, "ENG-2", "ENG-1").await.unwrap();
    let links = agent.get("/issues/ENG-1/links").await;
    assert_eq!(
        field(&links, "url"),
        ["https://a.test/2", "https://a.test/1"]
    );
    let comments = agent.get("/issues/ENG-1/comments").await;
    assert_eq!(field(&comments, "body")[..3], ["first", "second", "third"]);
    assert_eq!(comments["items"][0]["issue"], "ENG-1");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_merge_writes_down_what_the_issue_said(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent.issues(["stays"]).await;
    let new = json!({ "team": "ENG", "title": "Goes", "description": "What was *seen*." });
    agent.post("/issues", new).await;
    merge(&agent, "ENG-2", "ENG-1").await.unwrap();
    let comments = field(&agent.get("/issues/ENG-1/comments").await, "body");
    let [said] = &comments[..] else {
        panic!("{comments:?}")
    };
    assert!(
        said.starts_with("ENG-2 was merged into this issue. caleb "),
        "{said}"
    );
    assert!(said.ends_with("# Goes\n\nWhat was *seen*."), "{said}");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn every_key_of_a_merged_issue_finds_the_one_that_stays(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent.issues(["stays"]).await;
    agent
        .post("/issues", json!({ "team": "OPS", "title": "goes" }))
        .await;
    let moved = agent.patch("/issues/OPS-1", json!({ "team": "ENG" })).await;
    assert_eq!(moved.unwrap()["key"], "ENG-2");
    let merged = merge(&agent, "ENG-2", "ENG-1").await.unwrap();
    for key in ["OPS-1", "ENG-2", "ENG-1"] {
        assert_eq!(agent.get(&format!("/issues/{key}")).await, merged, "{key}");
    }
    assert_eq!(keys(&agent, "").await, ["ENG-1"]);
    assert_eq!(
        agent.issues(["new"]).await,
        ["ENG-3"],
        "a key is given once"
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_merge_that_is_sent_again_changes_nothing(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent.issues(["stays", "goes"]).await;
    let merged = merge(&agent, "ENG-2", "ENG-1").await.unwrap();
    let head = agent.head().await;
    assert_eq!(merge(&agent, "ENG-2", "ENG-1").await.unwrap(), merged);
    assert_eq!(agent.head().await, head);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_history_of_a_merged_issue_is_of_the_one_that_stays(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent.issues(["stays", "goes"]).await;
    merge(&agent, "ENG-2", "ENG-1").await.unwrap();
    let log = agent.get("/changes?after=0&limit=200&issue=ENG-2").await;
    let rows = log["items"].as_array().unwrap();
    let made = |row: &&Value| row["op"] == "create" && row["object"] == "issue";
    let handles: Vec<_> = rows.iter().filter(made).map(|row| &row["handle"]).collect();
    assert_eq!(
        handles,
        ["ENG-1", "ENG-2"],
        "a row keeps the key of its time"
    );
    assert!(rows.iter().all(|row| row["issue"] == "ENG-1"), "{log}");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_merge_into_an_issue_below_makes_no_loop_of_parents(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    let [top, goes, branch, stays, other] = agent
        .issues(["top", "goes", "branch", "stays", "other"])
        .await;
    for (issue, parent) in [
        (&goes, &top),
        (&branch, &goes),
        (&stays, &branch),
        (&other, &goes),
    ] {
        put_under(&agent, issue, parent).await;
    }
    merge(&agent, &goes, &stays).await.unwrap();
    for (issue, parent) in [(&branch, &top), (&stays, &branch), (&other, &stays)] {
        let issue = agent.get(&format!("/issues/{issue}")).await;
        assert_eq!(issue["parent"], json!(parent));
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_merge_that_would_block_itself_is_refused(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent.issues(["a", "between", "b"]).await;
    relate(&agent, "ENG-1", "blocks", "ENG-2").await;
    relate(&agent, "ENG-2", "blocks", "ENG-3").await;
    let head = agent.head().await;
    let problem = merge(&agent, "ENG-1", "ENG-3").await.unwrap_err();
    assert_eq!(problem.r#type, ProblemType::Cycle);
    assert_eq!(agent.head().await, head);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_merge_into_its_original_ends_the_duplicate(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent.issues(["copy", "original"]).await;
    relate(&agent, "ENG-1", "duplicate_of", "ENG-2").await;
    let merged = merge(&agent, "ENG-1", "ENG-2").await.unwrap();
    assert_eq!(merged["duplicatedBy"], json!([]));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_merge_needs_an_issue_to_go_to(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent.issues(["one"]).await;
    let nowhere = merge(&agent, "ENG-1", "ENG-99").await.unwrap_err();
    assert_eq!(nowhere.violations[0].field, "into");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_in_the_trash_is_not_merged(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent.issues(["one", "gone"]).await;
    agent.delete("/issues/ENG-2").await.unwrap();
    for (from, to) in [("ENG-2", "ENG-1"), ("ENG-1", "ENG-2")] {
        let problem = merge(&agent, from, to).await.unwrap_err();
        assert_eq!(problem.r#type, ProblemType::InTrash, "{from} into {to}");
    }
}
