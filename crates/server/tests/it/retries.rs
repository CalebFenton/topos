//! The same write sent twice, many writes at once, and the limit on their rate.

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::json;
use sqlx::PgPool;
use topos_api::{Call, ClientError, Issue, NewIssue, ProblemType};

use crate::world::Server;

fn new_issue(title: &str) -> Call<Issue> {
    let new: NewIssue =
        serde_json::from_value(json!({ "team": "ENG", "title": title, "assignee": "me" })).unwrap();
    Issue::create(&new)
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn idempotency_key_makes_one_issue_of_twenty_requests_at_once(owner: PgPool) {
    // Two servers prove deduplication happens in Postgres, not in-process.
    let servers = [
        Server::start(owner.clone()).await,
        Server::start(owner).await,
    ];
    let agent = servers[0].acme().await;
    let agents = servers.each_ref().map(|server| Arc::new(agent.at(server)));
    let before = agent.head().await;
    let sent = (0..20).map(|number| {
        let agent = agents[number % 2].clone();
        tokio::spawn(async move {
            let call = new_issue("Once").key("the-same-key");
            agent.client.answer(&call).await.unwrap()
        })
    });
    let mut answers = Vec::new();
    for answer in sent.collect::<Vec<_>>() {
        answers.push(answer.await.unwrap());
    }
    assert!(
        answers
            .iter()
            .all(|answer| answer.value == answers[0].value)
    );
    assert_eq!(answers.iter().filter(|answer| !answer.replayed).count(), 1);
    assert_eq!(agent.count_after(before).await, 1);
    assert_eq!(
        agent.get("/issues").await["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn fifty_creates_at_once_get_fifty_keys(owner: PgPool) {
    let servers = [
        Server::start(owner.clone()).await,
        Server::start(owner).await,
    ];
    let agent = servers[0].acme().await;
    let agents = servers.each_ref().map(|server| Arc::new(agent.at(server)));
    let before = agent.head().await;
    let sent = (0..50).map(|number| {
        let agent = agents[number % 2].clone();
        tokio::spawn(async move {
            agent
                .send(new_issue(&format!("Issue {number}")))
                .await
                .unwrap()
        })
    });
    let mut keys = HashSet::new();
    for issue in sent.collect::<Vec<_>>() {
        keys.insert(issue.await.unwrap().key);
    }
    let expected: HashSet<_> = (1..=50).map(|number| format!("ENG-{number}")).collect();
    assert_eq!(keys, expected);
    assert_eq!(agent.count_after(before).await, 50);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn idempotency_key_stays_free_after_a_refusal(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let wrong = json!({ "team": "ENG", "title": "x", "status": "Dnoe" });
    let mut call = Issue::create(&serde_json::from_value(wrong).unwrap()).key("k");
    assert!(agent.send(call.clone()).await.is_err());
    call.body.as_mut().unwrap()["status"] = json!("Done");
    assert_eq!(agent.send(call).await.unwrap().status, "Done");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn idempotency_key_is_of_one_request(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let first = agent.send(new_issue("First").key("k")).await.unwrap();
    let head = agent.head().await;
    let label = Call::<serde_json::Value>::post(["labels"], &json!({ "name": "x" }));
    let other_body = agent.send(new_issue("Second").key("k")).await.err();
    let other_path = agent.send(label.key("k")).await.err();
    for refused in [other_body, other_path] {
        assert_eq!(refused.unwrap().r#type, ProblemType::IdempotencyKeyReused);
    }
    assert_eq!(agent.head().await, head);
    let again = agent.client.answer(&new_issue("First").key("k")).await;
    let again = again.unwrap();
    assert!(again.replayed);
    assert_eq!(again.value["key"], first.key);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn idempotency_key_gets_the_answer_that_was_lost(owner: PgPool) {
    use tokio::io::AsyncWriteExt as _;

    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let call = new_issue("Sent once, asked for twice").key("lost");
    let before = agent.head().await;
    let body = call.body.as_ref().unwrap().to_string();
    let address = server.url.strip_prefix("http://").unwrap();
    let mut connection = tokio::net::TcpStream::connect(address).await.unwrap();
    let request = format!(
        "POST /api/v1/issues HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {}\r\n\
         Idempotency-Key: lost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        agent.token,
        body.len()
    );
    connection.write_all(request.as_bytes()).await.unwrap();
    // Wait for the write to commit without reading the HTTP response.
    let done = agent.changes_after(before).await;
    assert_eq!(done["items"].as_array().unwrap().len(), 1);
    drop(connection);

    let answer = agent.client.answer(&call).await.unwrap();
    assert!(answer.replayed);
    assert_eq!(answer.value["key"], "ENG-1");
    assert_eq!(agent.count_after(before).await, 1);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn idempotency_key_expires_after_24_hours(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let again = async || {
        let answer = agent.client.answer(&new_issue("Again").key("k")).await;
        let answer = answer.unwrap();
        (answer.replayed, answer.value["key"].clone())
    };
    let kept_for = async |hours: i32| {
        let old = "update idempotency_keys set created_at = now() - make_interval(hours => $1)";
        let old = sqlx::query(old).bind(hours).execute(&server.owner).await;
        assert!(old.unwrap().rows_affected() > 0);
    };
    assert_eq!(again().await, (false, json!("ENG-1")));
    kept_for(23).await;
    assert_eq!(again().await, (true, json!("ENG-1")));
    kept_for(25).await;
    assert_eq!(again().await, (false, json!("ENG-2")));
}

/// The operator makes a workspace as the owner of the tables, whom no policy binds.
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn idempotency_key_ends_with_a_write_to_its_own_workspace(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.send(new_issue("Old").key("old")).await.unwrap();
    let old = "update idempotency_keys set created_at = now() - interval '25 hours'";
    sqlx::query(old).execute(&server.owner).await.unwrap();
    let kept = async || {
        let kept = "select count(*) from idempotency_keys where key = 'old'";
        let kept = sqlx::query_scalar::<_, i64>(kept).fetch_one(&server.owner);
        kept.await.unwrap()
    };
    server.workspace("other", "ann").await;
    assert_eq!(kept().await, 1, "a write to another workspace");
    agent.issues(["New"]).await;
    assert_eq!(kept().await, 0);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn idempotency_key_is_of_one_credential(owner: PgPool) {
    let server = Server::start(owner).await;
    server.acme().await;
    let caleb = server.sign_in("caleb@acme.test").await.open("acme");
    // Two tokens of one person: the key is the token's, not the person's.
    for (name, key) in [("laptop", "ENG-1"), ("desktop", "ENG-2")] {
        let token = caleb.token(name, "agent").await;
        let made = token.client.answer(&new_issue("Same").key("k")).await;
        let made = made.unwrap();
        assert_eq!((made.replayed, &made.value["key"]), (false, &json!(key)));
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_held_workspace_does_not_stop_the_others(owner: PgPool) {
    let server = Server::start(owner.clone()).await;
    let agent = Arc::new(server.acme().await);
    let other = server.workspace("other", "ann").await;

    let mut lock = owner.begin().await.unwrap();
    sqlx::query("select from workspaces where slug = 'acme' for update")
        .execute(&mut *lock)
        .await
        .unwrap();
    // 32 exceeds the 16-connection pool.
    let waiting: Vec<_> = (0..32)
        .map(|number| {
            let agent = agent.clone();
            tokio::spawn(async move { agent.send(new_issue(&format!("Issue {number}"))).await })
        })
        .collect();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let label = other.post("/labels", json!({ "name": "free" })).await;
    assert_eq!(label["name"], "free");
    let held = waiting.iter().all(|write| !write.is_finished());
    assert!(held, "the other workspace waited");
    lock.rollback().await.unwrap();
    for issue in waiting {
        issue.await.unwrap().unwrap();
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_burst_over_the_limit_is_told_how_long_to_wait(owner: PgPool) {
    let limits = topos_server::Limits {
        per_second: 1.try_into().unwrap(),
        burst: 5.try_into().unwrap(),
        sign_ins: 1.try_into().unwrap(),
    };
    let server = Server::with_limits(owner, limits).await;
    let agent = server.workspace("acme", "caleb").await;
    let other = server.workspace("other", "ann").await;
    let http = reqwest::Client::new();
    let labels = format!("{}/api/v1/labels", server.url);
    let mut refused = None;
    for _ in 0..200 {
        let answer = http
            .get(&labels)
            .bearer_auth(&agent.token)
            .send()
            .await
            .unwrap();
        if answer.status() == 429 {
            refused = Some(answer);
            break;
        }
    }
    let refused = refused.expect("200 requests pass");
    let wait = refused.headers()["retry-after"].to_str().unwrap();
    assert!(wait.parse::<u64>().unwrap() >= 1);
    let labels = Call::<serde_json::Value>::get(["labels"]);
    assert!(!matches!(
        agent.client.send(&labels).await,
        Err(ClientError::NoAnswer { .. })
    ));
    other.get("/labels").await;

    // Concurrent callers sharing one throttled token spread across Retry-After windows instead of failing after 2 tries.
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..8 {
        let client = agent.client.clone();
        tasks.spawn(async move {
            let call = Call::<serde_json::Value>::get(["labels"]);
            client.send(&call).await
        });
    }
    while let Some(joined) = tasks.join_next().await {
        assert!(joined.unwrap().is_ok());
    }
}
