//! `POST /issues/{issue}/claim`: of all who ask, one gets the issue.

use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::{Method, Problem, ProblemType};

use crate::inbox::World;
use crate::world::{Agent, Server};

async fn claim(agent: &Agent, issue: &str) -> Result<Value, Problem> {
    let path = format!("/issues/{issue}/claim");
    agent.request(Method::Post, &path, Value::Null).await
}

async fn refused(agent: &Agent, issue: &str) -> Problem {
    let head = agent.head().await;
    let problem = claim(agent, issue).await.unwrap_err();
    assert_eq!(agent.head().await, head);
    problem
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_claim_moves_only_the_status(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["One"]).await;
    let head = agent.head().await;
    let claimed = claim(&agent, "eng-1").await.unwrap();
    assert_eq!(
        (
            &claimed["status"],
            &claimed["category"],
            &claimed["assignee"]
        ),
        (&"In Progress".into(), &"started".into(), &Value::Null)
    );
    let log = agent.changes_after(head).await;
    let moved = json!({ "from": "Backlog", "to": "In Progress" });
    assert_eq!(log["items"][0]["changed"]["status"], moved);
    assert_eq!(log["items"].as_array().unwrap().len(), 1);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_claim_passes_over_the_statuses_for_review(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["One"]).await;
    // Now `In Review` is the first status of the category `started`.
    let last = json!({ "position": 9 });
    let path = "/teams/ENG/statuses/In%20Progress";
    agent.patch(path, last).await.unwrap();
    assert_eq!(
        claim(&agent, "ENG-1").await.unwrap()["status"],
        "In Progress"
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn of_two_claims_at_once_one_gets_the_issue(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["One"]).await;
    let (one, two) = tokio::join!(claim(&agent, "ENG-1"), claim(&agent, "ENG-1"));
    let lost = match (one, two) {
        (Ok(_), Err(lost)) | (Err(lost), Ok(_)) => lost,
        both => panic!("{both:?}"),
    };
    assert_eq!(lost.r#type, ProblemType::AlreadyClaimed);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_claim_is_refused_when_the_issue_is_started_or_closed(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["One", "Two"]).await;
    claim(&agent, "ENG-1").await.unwrap();
    // To repeat it is no claim either: the caller reads who has the issue.
    let started = refused(&agent, "ENG-1").await;
    assert_eq!(
        (started.r#type, started.status),
        (ProblemType::AlreadyClaimed, 409)
    );
    assert_eq!(started.existing.as_deref(), Some("ENG-1"));
    let now = json!({ "status": "In Progress", "category": "started", "assignee": null });
    assert_eq!(started.current.map(Value::Object), Some(now));
    let done = json!({ "status": "Done" });
    agent.patch("/issues/ENG-2", done).await.unwrap();
    assert_eq!(
        refused(&agent, "ENG-2").await.r#type,
        ProblemType::AlreadyClaimed
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_claim_leaves_the_issue_of_another_person(owner: PgPool) {
    let World {
        server: _server,
        agent,
        ..
    } = World::new(owner).await;
    agent.issues(["Of Ann", "Of its own person"]).await;
    for (issue, user) in [("ENG-1", "ann"), ("ENG-2", "me")] {
        let assign = json!({ "assignee": user });
        agent
            .patch(&format!("/issues/{issue}"), assign)
            .await
            .unwrap();
    }
    let theirs = refused(&agent, "ENG-1").await;
    assert_eq!(theirs.r#type, ProblemType::AlreadyClaimed);
    assert_eq!(theirs.current.unwrap()["assignee"], "ann");
    let own = claim(&agent, "ENG-2").await.unwrap();
    assert_eq!(
        (&own["status"], &own["assignee"]),
        (&"In Progress".into(), &"caleb".into())
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_in_the_trash_cannot_be_claimed(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["One"]).await;
    agent.delete("/issues/ENG-1").await.unwrap();
    assert_eq!(refused(&agent, "ENG-1").await.r#type, ProblemType::InTrash);
}
