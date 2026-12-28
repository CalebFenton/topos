//! `?dryRun=true` answers as the write would, and leaves nothing.

use serde_json::json;
use sqlx::PgPool;
use topos_api::{FieldCode, Method, ProblemType};

use crate::world::Server;

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_dry_run_leaves_nothing(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["One"]).await;
    let head = agent.head().await;
    let kept = async || {
        let keys = sqlx::query_scalar::<_, i64>("select count(*) from idempotency_keys");
        keys.fetch_one(&server.owner).await.unwrap()
    };
    let keys = kept().await;

    let new = json!({ "team": "ENG", "title": "Two", "status": "Todo" });
    let made = agent
        .request(Method::Post, "/issues?dryRun=true", new.clone())
        .await
        .unwrap();
    assert_eq!(
        (&made["key"], &made["status"]),
        (&"ENG-2".into(), &"Todo".into())
    );
    let patch = json!({ "status": "Done" });
    let done = agent
        .patch("/issues/ENG-1?dryRun=true&fields=status", patch)
        .await;
    assert_eq!(done.unwrap(), json!({ "status": "Done" }));
    agent.delete("/issues/ENG-1?dryRun=true").await.unwrap();

    assert_eq!(agent.head().await, head);
    assert_eq!(kept().await, keys);
    assert_eq!(agent.get("/issues/ENG-1").await["status"], "Backlog");
    assert_eq!(
        agent.get("/issues").await["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // The write itself comes after, and `false` is a write.
    let made = agent
        .request(Method::Post, "/issues?dryRun=false", new)
        .await
        .unwrap();
    assert_eq!(made["key"], "ENG-2");
    assert!(agent.head().await > head);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_dry_run_is_refused_as_the_write_would_be(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["One"]).await;
    let wrong = agent
        .patch("/issues/ENG-1?dryRun=true", json!({ "status": "Dnoe" }))
        .await;
    assert_eq!(
        wrong.unwrap_err().violations[0].code,
        FieldCode::UnknownReference
    );
    let stale = json!({ "status": "Done", "expect": { "status": "Todo" } });
    let stale = agent.patch("/issues/ENG-1?dryRun=true", stale).await;
    assert_eq!(stale.unwrap_err().r#type, ProblemType::ValueChanged);
    let wrong = agent
        .patch("/issues/ENG-1?dryRun=yes", json!({ "status": "Done" }))
        .await;
    assert_eq!(wrong.unwrap_err().violations[0].field, "dryRun");

    // What does more than write to the database has no such parameter, and does nothing.
    let caleb = server.sign_in("caleb@acme.test").await.open("acme");
    let invite = json!({ "emails": ["x@example.com"], "role": "member" });
    let token = json!({ "name": "x", "kind": "agent" });
    for (method, path, body) in [
        (Method::Post, "/invitations", invite),
        (Method::Post, "/tokens", token),
        (Method::Put, "/integrations/github", json!(null)),
        (Method::Get, "/issues", json!(null)),
    ] {
        let refused = caleb
            .request(method, &format!("{path}?dryRun=true"), body)
            .await;
        let refused = refused.unwrap_err();
        assert_eq!(refused.r#type, ProblemType::ValidationFailed, "{path}");
        assert_eq!(
            refused.violations[0].code,
            FieldCode::UnknownField,
            "{path}"
        );
    }
}
