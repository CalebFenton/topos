use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use sqlx::PgPool;

use crate::world::{LOOK, Server, TRIES};

/// Without `pg_notify`, or without the connection that listens to it, a follower would hear of a
/// change only when it looks again by itself, which this server does once a minute.
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_write_wakes_a_follower_at_once(owner: PgPool) {
    let server = Server::that_waits_for_news(owner).await;
    let agent = Arc::new(server.acme().await);
    let [key] = agent.issues(["One"]).await;
    let mut tries = TRIES;
    while server.store.ready().await.is_err() {
        tries -= 1;
        assert!(tries > 0, "the change listener does not connect");
        tokio::time::sleep(LOOK).await;
    }
    let head = agent.head().await;
    let waiting = tokio::spawn({
        let agent = agent.clone();
        async move {
            let page = agent.get(&format!("/changes?after={head}&wait=5")).await;
            (page, Instant::now())
        }
    });
    // Long enough for the follower to have read the log and to wait.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!waiting.is_finished());
    let written = Instant::now();
    let change = json!({ "status": "Done" });
    agent
        .patch(&format!("/issues/{key}"), change)
        .await
        .unwrap();

    let (page, woke) = waiting.await.unwrap();
    assert_eq!(page["items"].as_array().unwrap().len(), 1, "{page}");
    let took = woke.duration_since(written);
    assert!(took < Duration::from_secs(3), "it took {took:?}");
}
