//! What an issue may be: its references, its values, its parent and its times.

use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::{FieldCode, ProblemType};

use crate::world::Server;

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn every_bad_reference_is_reported_at_once(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let wrong = json!({
        "team": "ENG", "title": "x", "status": "In Rev", "assignee": "clab", "parent": "ENG-9"
    });
    let problem = agent
        .request(topos_api::Method::Post, "/issues", wrong)
        .await
        .unwrap_err();
    let mut fields: Vec<_> = problem
        .violations
        .iter()
        .map(|error| error.field.as_str())
        .collect();
    fields.sort_unstable();
    assert_eq!(fields, ["assignee", "parent", "status"]);
    let status = problem
        .violations
        .iter()
        .find(|error| error.field == "status")
        .unwrap();
    assert_eq!(status.candidates[0], "In Review");
    assert_eq!(agent.get("/issues").await["items"], json!([]));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn every_bad_reference_of_a_change_is_reported_at_once(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["One"]).await;
    let wrong = json!({ "parent": "ENG-9", "status": "In Rev", "rankAfter": "ENG-8" });
    let problem = agent.patch("/issues/ENG-1", wrong).await.unwrap_err();
    let fields = problem.violations.iter().map(|error| error.field.as_str());
    let fields: Vec<_> = fields.collect();
    assert_eq!(fields, ["status", "parent", "rankAfter"]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_title_is_one_line_of_1_to_255_characters(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let long = "x".repeat(256);
    for title in ["", "   ", "two\nlines", long.as_str()] {
        let new = json!({ "team": "ENG", "title": title });
        let problem = agent
            .request(topos_api::Method::Post, "/issues", new)
            .await
            .unwrap_err();
        assert_eq!(problem.violations[0].field, "title", "{title:?}");
    }
    let missing = json!({ "team": "ENG" });
    let missing = agent.request(topos_api::Method::Post, "/issues", missing);
    let missing = missing.await.unwrap_err();
    assert_eq!(missing.violations[0].field, "title");
    assert_eq!(missing.violations[0].code, FieldCode::Required);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_value_of_the_wrong_type_names_its_field(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["One"]).await;
    for (field, wrong) in [
        ("title", json!({})),
        ("title", Value::Null),
        ("title", json!("a\0b")),
        ("assignee", json!("a\0b")),
        ("priority", json!("huge")),
        ("estimate", json!("3")),
        ("labels", Value::Null),
        ("labels", json!("bug")),
        ("expect", json!("text")),
    ] {
        let patch = json!({ field: wrong });
        let problem = agent.patch("/issues/ENG-1", patch).await.unwrap_err();
        let error = &problem.violations[0];
        assert_eq!(
            (&*error.field, error.code),
            (field, FieldCode::InvalidValue)
        );
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_field_that_is_there_twice_is_refused(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let http = reqwest::Client::new().post(format!("{}/api/v1/issues", server.url));
    let twice = r#"{"team":"ENG","title":"a","title":"b"}"#;
    let answer = http
        .bearer_auth(&agent.token)
        .header("content-type", "application/json");
    let answer = answer.body(twice).send().await.unwrap();
    assert_eq!(answer.status(), 422, "{}", answer.text().await.unwrap());
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_key_that_cannot_be_is_not_found(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    for key in [
        "ENG-0",
        "ENG-+5",
        "ENG-٣",
        "ENG-99999999999999999999",
        "ENG",
        "-1",
        "a%2Fb%3Fc",
    ] {
        let path = format!("/issues/{key}");
        let get = agent.request(topos_api::Method::Get, &path, Value::Null);
        assert_eq!(get.await.unwrap_err().status, 404, "{key}");
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_parent_chain_never_returns_to_its_start(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let [a, b, c] = agent.issues(["a", "b", "c"]).await;
    let under = |child: &str, parent: &str| {
        let (path, body) = (format!("/issues/{child}"), json!({ "parent": parent }));
        let agent = &agent;
        async move { agent.patch(&path, body).await }
    };
    under(&b, &a).await.unwrap();
    under(&c, &b).await.unwrap();
    let problem = under(&a, &c).await.unwrap_err();
    assert_eq!(problem.r#type, ProblemType::Cycle);
    assert_eq!(problem.path.join(" "), format!("{a} {c} {b} {a}"));
    assert_eq!(under(&a, &a).await.unwrap_err().r#type, ProblemType::Cycle);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn of_two_parents_at_once_that_make_a_loop_one_is_refused(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["x", "y"]).await;
    let (one, two) = tokio::join!(
        agent.patch("/issues/ENG-1", json!({ "parent": "ENG-2" })),
        agent.patch("/issues/ENG-2", json!({ "parent": "ENG-1" }))
    );
    assert_eq!(u8::from(one.is_ok()) + u8::from(two.is_ok()), 1);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_parent_counts_its_closed_sub_issues(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["parent", "open", "closed"]).await;
    for (issue, status) in [("ENG-2", "Todo"), ("ENG-3", "Done")] {
        let under = json!({ "parent": "ENG-1", "status": status });
        agent
            .patch(&format!("/issues/{issue}"), under)
            .await
            .unwrap();
    }
    let parent = agent.get("/issues/ENG-1").await;
    assert_eq!(parent["subIssues"], json!({ "total": 2, "closed": 1 }));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn times_follow_the_category(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let shipped = json!({ "name": "Shipped", "category": "completed" });
    agent.post("/teams/ENG/statuses", shipped).await;
    let [key] = agent.issues(["Times"]).await;
    let path = format!("/issues/{key}");
    let done = agent
        .patch(&path, json!({ "status": "Done" }))
        .await
        .unwrap();
    assert!(done["completedAt"].is_string());
    let shipped = agent
        .patch(&path, json!({ "status": "Shipped" }))
        .await
        .unwrap();
    assert_eq!(shipped["completedAt"], done["completedAt"]);
    assert_ne!(shipped["updatedAt"], done["updatedAt"]);
    let open = agent
        .patch(&path, json!({ "status": "Todo" }))
        .await
        .unwrap();
    assert_eq!(open["completedAt"], Value::Null);
}
