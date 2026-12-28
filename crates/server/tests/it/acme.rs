//! The workspace that most tests start from, and short ways to read its lists.

use serde_json::{Value, json};
use sqlx::PgPool;

use crate::world::{Agent, Server};

/// Acme with the teams ENG and OPS.
pub async fn two_teams(owner: PgPool) -> (Server, Agent) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let ops = json!({ "key": "OPS", "name": "Ops" });
    agent.post("/teams", ops).await;
    (server, agent)
}

/// One text field of each item of a list.
pub fn field(list: &Value, name: &str) -> Vec<String> {
    let items = list["items"].as_array().unwrap().iter();
    let texts = items.map(|item| item[name].as_str().unwrap_or_default().to_owned());
    texts.collect()
}

/// The keys of `GET /issues?QUERY`.
pub async fn keys(agent: &Agent, query: &str) -> Vec<String> {
    field(&agent.get(&format!("/issues?{query}")).await, "key")
}

/// Puts everything in the trash there a month earlier.
pub async fn a_month_later(owner: &PgPool) {
    // Without the triggers, which want a row in `changes`.
    sqlx::raw_sql(
        "begin; set local session_replication_role = replica;
         update issues set trashed_at = trashed_at - interval '31 days';
         update comments set trashed_at = trashed_at - interval '31 days';
         update files set trashed_at = trashed_at - interval '31 days';
         commit",
    )
    .execute(owner)
    .await
    .unwrap();
}
