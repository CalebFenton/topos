//! API tokens: what each kind may do, and how a token ends.

use std::time::Duration;

use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::{Call, Client, FieldCode, Method, ProblemType};

use crate::people::acme;
use crate::world::{Agent, Server};

async fn is_refused(token: &Agent) {
    let refused = token.request(Method::Get, "/me", Value::Null).await;
    assert_eq!(refused.unwrap_err().r#type, ProblemType::Unauthenticated);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_token_makes_no_other_token(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    for kind in ["person", "agent", "read_only"] {
        let token = caleb.token(kind, kind).await;
        let new = json!({ "name": "another", "kind": "person" });
        let refused = token.request(Method::Post, "/tokens", new).await;
        assert_eq!(
            refused.unwrap_err().r#type,
            ProblemType::Forbidden,
            "{kind}"
        );
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_token_name_is_given_once_whatever_its_case(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    caleb.token("script", "person").await;
    let taken = json!({ "name": "SCRIPT", "kind": "agent" });
    let taken = caleb.request(Method::Post, "/tokens", taken).await;
    let taken = taken.unwrap_err();
    assert_eq!(taken.r#type, ProblemType::NameTaken);
    assert_eq!(taken.existing.as_deref(), Some("script"));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_read_only_token_reads(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    let reader = caleb.token("reader", "read_only").await;
    assert_eq!(reader.get("/me").await["token"]["kind"], "read_only");
    assert_eq!(reader.get("/issues").await["items"], json!([]));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_token_writes_as_its_person_and_with_its_name(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    let ann = caleb.invite(&server, "ann@example.com", "member").await;
    for (kind, agent) in [("agent", true), ("person", false)] {
        let token = ann.token(kind, kind).await;
        let new = json!({ "team": "ENG", "title": "Hers" });
        let actor = json!({ "user": "ann", "agent": agent, "client": kind });
        assert_eq!(token.post("/issues", new).await["createdBy"], actor);
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_secret_of_a_token_is_shown_once_and_never_kept(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    let token = caleb.token("codex@laptop", "agent").await;
    token.post("/labels", json!({ "name": "bug" })).await;
    let listed = caleb.get("/tokens").await.to_string();
    assert!(listed.contains("codex@laptop") && !listed.contains(&token.token));
    let kept = "select convert_from(body, 'UTF8') from idempotency_keys";
    let kept = sqlx::query_scalar::<_, String>(kept).fetch_all(&server.owner);
    let kept = kept.await.unwrap();
    assert!(!kept.is_empty() && !kept.join("").contains("topos_"));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_agent_token_revokes_only_itself(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    caleb.token("script", "person").await;
    let agent = caleb.token("agent", "agent").await;
    let other = agent.delete("/tokens/script").await.unwrap_err();
    assert_eq!(other.r#type, ProblemType::Forbidden);
    agent.delete("/tokens/me").await.unwrap();
    is_refused(&agent).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_person_revokes_their_own_tokens_and_nobody_elses(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    let script = caleb.token("script", "person").await;
    let reader = caleb.token("reader", "read_only").await;
    script.delete("/tokens/reader").await.unwrap();
    is_refused(&reader).await;
    let ann = caleb.invite(&server, "ann@example.com", "admin").await;
    let absent = ann.request(Method::Delete, "/tokens/script", Value::Null);
    assert_eq!(absent.await.unwrap_err().r#type, ProblemType::NotFound);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn token_expiry_is_in_the_future(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    let late = json!({ "name": "late", "kind": "agent", "expiresAt": "2020-01-01T00:00:00Z" });
    let late = caleb.request(Method::Post, "/tokens", late).await;
    let wrong = &late.unwrap_err().violations[0];
    assert_eq!(
        (&*wrong.field, wrong.code),
        ("expiresAt", FieldCode::InvalidValue)
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn token_expiry_ends_the_token(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    let soon = jiff::Timestamp::now() + Duration::from_hours(1);
    let soon = json!({ "name": "soon", "kind": "agent", "expiresAt": soon });
    let made = caleb.post("/tokens", soon).await;
    let secret = made["secret"].as_str().unwrap().to_owned();
    let client = Client::new(&server.url, Some(secret));
    let me = Call::<Value>::get(["me"]);
    assert!(client.send(&me).await.is_ok());
    let old = "update tokens set expires_at = now() where name = 'soon'";
    sqlx::query(old).execute(&server.owner).await.unwrap();
    assert!(client.send(&me).await.is_err());
}
