use std::collections::HashSet;

use serde_json::{Value, json};
use sqlx::PgPool;
use strum::VariantArray as _;
use topos_api::{Method, Sort};

use crate::world::Server;

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_walk_returns_each_issue_once_in_every_order(owner: PgPool) {
    let server = Server::start(owner.clone()).await;
    let agent = server.acme().await;
    let titles: [String; 45] = std::array::from_fn(|n| format!("Issue {n}"));
    agent
        .issues(std::array::from_fn::<_, 45, _>(|n| titles[n].as_str()))
        .await;
    // Duplicate and null sort keys exercise keyset pagination tie-breakers.
    for n in (1..=45).step_by(3) {
        let day = json!({ "dueDate": format!("2026-12-0{}", n % 4 + 1), "status": "Done" });
        agent.patch(&format!("/issues/ENG-{n}"), day).await.unwrap();
    }
    for sort in Sort::VARIANTS {
        let sort = json!(sort).as_str().unwrap().to_owned();
        let whole = agent.get(&format!("/issues?sort={sort}&limit=200")).await;
        let mut cursor = String::new();
        let mut walked = Vec::new();
        loop {
            let page = agent
                .get(&format!("/issues?sort={sort}&limit=7{cursor}"))
                .await;
            assert_eq!(page["head"], whole["head"]);
            walked.extend(page["items"].as_array().unwrap().iter().cloned());
            match page["nextCursor"].as_str() {
                Some(next) => cursor = format!("&cursor={next}"),
                None => break,
            }
        }
        assert_eq!(Value::Array(walked), whole["items"], "{sort}");
    }
    let rows = agent.get("/issues?limit=200").await;
    let keys = rows["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["key"].to_string());
    assert_eq!(keys.collect::<HashSet<_>>().len(), 45);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_cursor_belongs_to_its_list(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["a", "b", "c"]).await;
    let page = agent.get("/issues?limit=1&sort=created").await;
    let cursor = page["nextCursor"].as_str().unwrap();
    for path in [
        format!("/issues?cursor={cursor}&sort=-created"),
        format!("/issues?cursor={cursor}&sort=created&filter=priority:none"),
        "/issues?cursor=nonsense".to_owned(),
    ] {
        let problem = agent
            .request(Method::Get, &path, Value::Null)
            .await
            .unwrap_err();
        assert_eq!(problem.violations[0].field, "cursor", "{path}");
    }
    for (query, field) in [
        ("limit=0", "limit"),
        ("limit=201", "limit"),
        ("limit=x", "limit"),
        ("sort=title", "sort"),
        ("limit=1&limit=2", "limit"),
    ] {
        let path = format!("/issues?{query}");
        let problem = agent
            .request(Method::Get, &path, Value::Null)
            .await
            .unwrap_err();
        assert_eq!(problem.violations[0].field, field, "{path}");
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_list_of_small_things_is_whole_and_in_order(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    for name in ["zeta", "Alpha", "beta"] {
        agent.post("/labels", json!({ "name": name })).await;
    }
    agent
        .post("/teams", json!({ "key": "ABC", "name": "First" }))
        .await;
    let listed = async |path: &str, field: &str| {
        let page = agent.get(path).await;
        assert_eq!(page["nextCursor"], Value::Null, "{path}");
        let items = page["items"].as_array().unwrap().iter();
        Value::Array(items.map(|item| item[field].clone()).collect())
    };
    let statuses = json!([
        "Backlog",
        "Todo",
        "In Progress",
        "In Review",
        "Done",
        "Canceled"
    ]);
    assert_eq!(listed("/teams/ENG/statuses", "name").await, statuses);
    let labels = json!(["Alpha", "beta", "zeta"]);
    assert_eq!(listed("/labels", "name").await, labels);
    assert_eq!(listed("/teams", "key").await, json!(["ABC", "ENG"]));
    assert_eq!(listed("/users", "username").await, json!(["caleb"]));
    for name in ["zeta", "Alpha"] {
        let new = json!({ "name": name, "teams": ["ENG"] });
        agent.post("/projects", new).await;
    }
    assert_eq!(listed("/projects", "name").await, json!(["Alpha", "zeta"]));
    let limited = agent.request(Method::Get, "/labels?limit=2", Value::Null);
    assert_eq!(limited.await.unwrap_err().violations[0].field, "limit");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_list_leaves_out_long_text_unless_asked(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let new = json!({ "team": "ENG", "title": "t", "description": "long" });
    agent.post("/issues", new).await;
    let row = &agent.get("/issues").await["items"][0];
    assert!(row.get("description").is_none() && row.get("subIssues").is_none());
    let row = &agent.get("/issues?fields=key,description").await["items"][0];
    assert_eq!(row, &json!({ "key": "ENG-1", "description": "long" }));
    let one = agent
        .patch(
            "/issues/ENG-1?fields=priority",
            json!({ "priority": "low" }),
        )
        .await;
    assert_eq!(one.unwrap(), json!({ "priority": "low" }));
    assert!(
        agent.get("/teams").await["items"][0]
            .get("statuses")
            .is_none()
    );
}
