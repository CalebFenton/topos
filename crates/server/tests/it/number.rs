//! The `number` that an admin or an agent of one gives to a new issue.

use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::{FieldCode, Method, Problem, ProblemType};

use crate::world::{Agent, Server};

fn numbered(number: i32) -> Value {
    json!({ "team": "ENG", "title": format!("Number {number}"), "number": number })
}

async fn create(agent: &Agent, new: Value) -> Result<Value, Problem> {
    agent.request(Method::Post, "/issues", new).await
}

async fn create_all(agent: &Agent, issues: Value) -> Result<Value, Problem> {
    let new = json!({ "issues": issues });
    agent.request(Method::Post, "/issues/batch", new).await
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_admin_and_their_agent_number_issues_and_the_team_goes_on_from_there(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let caleb = server.sign_in("caleb@acme.test").await.open("acme");
    let person = caleb.token("laptop", "person").await;
    for (admin, number) in [(&agent, 42), (&person, 142)] {
        assert_eq!(
            create(admin, numbered(number)).await.unwrap()["key"],
            format!("ENG-{number}")
        );
        let next = format!("ENG-{}", number + 1);
        assert_eq!(admin.issues(["Next"]).await, [next]);
    }
    let made = caleb.post("/issues", numbered(242)).await;
    assert_eq!(made["key"], "ENG-242");

    // One in a gap does not move the team back, and in a batch the others come after the highest.
    create(&agent, numbered(7)).await.unwrap();
    let plain = json!({ "team": "ENG", "title": "Plain" });
    let made = create_all(&agent, json!([plain, numbered(300), numbered(12), plain])).await;
    let made = made.unwrap();
    let keys = made["items"].as_array().unwrap().iter();
    let keys: Vec<_> = keys.map(|issue| issue["key"].as_str().unwrap()).collect();
    assert_eq!(keys, ["ENG-301", "ENG-300", "ENG-12", "ENG-302"]);

    for number in [0, -1, 1_000_000_001] {
        let error = create(&agent, numbered(number)).await.unwrap_err();
        assert_eq!(error.violations[0].field, "number", "{number}");
        assert_eq!(error.violations[0].code, FieldCode::InvalidValue);
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_member_and_their_agent_number_nothing(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let caleb = server.sign_in("caleb@acme.test").await.open("acme");
    let ann = caleb.invite(&server, "ann@acme.test", "member").await;
    let hers = [
        ann.token("laptop", "person").await,
        ann.token("claude", "agent").await,
    ];
    let head = agent.head().await;
    for caller in &hers {
        for refused in [
            create(caller, numbered(42)).await,
            create_all(caller, json!([numbered(42)])).await,
        ] {
            assert_eq!(refused.unwrap_err().r#type, ProblemType::Forbidden);
        }
    }
    assert_eq!(agent.head().await, head);
    assert_eq!(hers[1].issues(["Hers"]).await, ["ENG-1"]);

    // The role counts, and not when the token was made.
    let role = json!({ "role": "admin" });
    let ann = "/users/ann@acme.test";
    caleb.request(Method::Patch, ann, role).await.unwrap();
    let made = create(&hers[1], numbered(42)).await.unwrap();
    assert_eq!(made["key"], "ENG-42");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_number_is_given_once_and_for_ever(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent
        .post("/teams", json!({ "key": "OPS", "name": "Ops" }))
        .await;
    let [taken, merged, trashed, moved, erased] = agent
        .issues(["taken", "merged", "trashed", "moved", "erased"])
        .await;
    let into = json!({ "into": taken });
    agent.post(&format!("/issues/{merged}/merge"), into).await;
    for key in [&trashed, &erased] {
        agent.delete(&format!("/issues/{key}")).await.unwrap();
    }
    let away = json!({ "team": "OPS" });
    agent
        .patch(&format!("/issues/{moved}"), away)
        .await
        .unwrap();
    sqlx::raw_sql(
        "begin; set local session_replication_role = replica;
         update issues set trashed_at = now() - interval '31 days' where number = 5; commit",
    )
    .execute(&server.owner)
    .await
    .unwrap();
    server.store.prune().await.unwrap();

    let head = agent.head().await;
    for (number, key) in (1..).zip([&taken, &merged, &trashed, &moved, &erased]) {
        for refused in [
            create(&agent, numbered(number)).await,
            create_all(&agent, json!([numbered(50), numbered(number)])).await,
        ] {
            let problem = refused.unwrap_err();
            assert_eq!(problem.r#type, ProblemType::NameTaken, "{key}");
            assert_eq!(problem.existing.as_ref(), Some(key));
            assert!(problem.detail.contains(key), "{}", problem.detail);
        }
    }
    let twice = create_all(&agent, json!([numbered(50), numbered(51), numbered(50)])).await;
    let twice = twice.unwrap_err();
    assert_eq!((twice.status, twice.violations.len()), (422, 1));
    assert_eq!(twice.violations[0].field, "issues[2].number");
    assert_eq!(agent.head().await, head);

    // Another team has numbers of its own.
    let ops = json!({ "team": "OPS", "title": "x", "number": 50 });
    let made = create_all(&agent, json!([numbered(50), ops]))
        .await
        .unwrap();
    assert_eq!(made["items"][1]["key"], "OPS-50");
}
