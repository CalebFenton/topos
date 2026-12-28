use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::{MatchedIn, Method, Problem, SearchQuery, SearchResult, SimilarQuery};

use crate::world::{self, Agent, Server};

pub async fn search(agent: &Agent, q: &str) -> Vec<SearchResult> {
    let query = SearchQuery {
        query: q.to_owned(),
        ..SearchQuery::default()
    };
    agent
        .send(SearchResult::search(&query))
        .await
        .unwrap()
        .items
}

async fn with_words(agent: &Agent, q: &str) -> Vec<String> {
    let found = search(agent, q).await.into_iter();
    found
        .filter(|found| found.matched_in != MatchedIn::Semantic)
        .map(|found| found.key)
        .collect()
}

pub async fn file(agent: &Agent, title: &str, description: &str) {
    let new = json!({ "team": "ENG", "title": title, "description": description });
    agent.post("/issues", new).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn words_are_found_at_once_wherever_they_are(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let long = "Nothing to see. ".repeat(30);
    let trace =
        format!("{long}\n\n- `connect` failed:\n  ECONNREFUSED in crates/store/src/tx.rs. {long}");
    file(&agent, "The queue stops", &trace).await;
    file(
        &agent,
        "Reconnect the queue",
        "Authentication by <b>email</b>, version 1.2.3",
    )
    .await;
    file(&agent, "Ünïcode 漢字 and foo_bar", "").await;

    for (q, keys) in [
        ("econnrefused", &["ENG-1"] as &[&str]),
        ("tx.rs", &["ENG-1"]),
        ("store/src", &["ENG-1"]),
        ("src/store", &[]),
        ("reconnect queue", &["ENG-2"]),
        ("auth", &["ENG-2"]),
        ("\"auth\"", &[]),
        ("\"by email\"", &["ENG-2"]),
        ("\"version email\"", &[]),
        ("1.2.3", &["ENG-2"]),
        ("queues stopped", &["ENG-1"]),
        ("queue email", &["ENG-2"]),
        ("foo_bar", &["ENG-3"]),
        ("bar", &["ENG-3"]),
        ("ünïcode 漢字", &["ENG-3"]),
        ("eng-3", &["ENG-3"]),
        ("the", &[]),
        ("queue stops the", &["ENG-1"]),
        ("' & | ! ( ) :* \\ \" <->", &[]),
        ("%_*", &[]),
    ] {
        assert_eq!(with_words(&agent, q).await, keys, "{q}");
    }

    let found = &search(&agent, "tx.rs").await[0];
    assert_eq!(found.matched_in, MatchedIn::Description);
    let snippet = found.snippet.as_deref().unwrap();
    assert!(
        snippet.contains("ECONNREFUSED in crates/store/src/tx.rs."),
        "{snippet}"
    );
    assert!(snippet.starts_with('…') && snippet.ends_with('…') && !snippet.contains('\n'));
    let found = &search(&agent, "stops").await[0];
    assert_eq!(found.matched_in, MatchedIn::Title);
    assert_eq!(found.similarity, None);

    let path = "/issues/ENG-2/comments";
    let comment = agent
        .post(path, json!({ "body": "Seen with a *Yubikey*" }))
        .await;
    let comment = comment["id"].as_str().unwrap();
    for q in ["yubikey", "queue yubikeys"] {
        let found = &search(&agent, q).await[0];
        assert_eq!(
            (found.key.as_str(), found.matched_in),
            ("ENG-2", MatchedIn::Comment)
        );
        assert_eq!(found.comment.unwrap().to_string(), comment);
        assert_eq!(found.snippet.as_deref(), Some("Seen with a *Yubikey*"));
    }
    assert_eq!(
        search(&agent, "reconnect").await[0].matched_in,
        MatchedIn::Title
    );
    let title = json!({ "title": "Restart the broker" });
    agent.patch("/issues/ENG-2", title).await.unwrap();
    assert_eq!(with_words(&agent, "broker yubikey").await, ["ENG-2"]);
    assert_eq!(with_words(&agent, "queue yubikey").await, [""; 0]);
    let path = format!("/comments/{comment}");
    agent
        .patch(&path, json!({ "body": "Seen with a passkey" }))
        .await
        .unwrap();
    assert_eq!(with_words(&agent, "yubikey").await, [""; 0]);
    assert_eq!(with_words(&agent, "passkey").await, ["ENG-2"]);
    agent.delete(&path).await.unwrap();
    assert_eq!(with_words(&agent, "passkey").await, [""; 0]);

    let edit = json!({ "description": "Timeout", "descriptionVersion": 1 });
    agent.patch("/issues/ENG-1", edit).await.unwrap();
    assert_eq!(with_words(&agent, "econnrefused").await, [""; 0]);
    assert_eq!(with_words(&agent, "timeout").await, ["ENG-1"]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_search_keeps_to_its_filter_its_limit_and_its_workspace(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent
        .issues(["Login one", "Login two", "Login three"])
        .await;
    agent
        .patch("/issues/ENG-2", json!({ "status": "Done" }))
        .await
        .unwrap();
    let other = server.workspace("other", "peter").await;
    assert_eq!(search(&other, "login").await, []);
    assert_eq!(search(&other, "ENG-1").await, []);

    let get = |path: &'static str| {
        let agent = &agent;
        async move { agent.request(Method::Get, path, Value::Null).await }
    };
    let keys = |found: Result<Value, Problem>| -> Vec<String> {
        let items = found.unwrap()["items"].as_array().unwrap().clone();
        let keys = items
            .iter()
            .map(|item| item["key"].as_str().unwrap().to_owned());
        keys.collect()
    };
    let done = get("/search?query=login&filter=category:completed").await;
    assert_eq!(keys(done), ["ENG-2"]);
    assert_eq!(keys(get("/search?query=login&limit=2").await).len(), 2);
    assert_eq!(
        keys(get("/search?query=eng-1&filter=status:Canceled").await),
        [""; 0]
    );

    for (path, field) in [
        ("/search", "query"),
        ("/search?query=", "query"),
        ("/search?query=a%00b", "query"),
        ("/search?query=a&limit=51", "limit"),
        ("/search?query=a&filter=colour:red", "filter"),
        ("/issues/ENG-1/similar?limit=0", "limit"),
    ] {
        assert_eq!(
            get(path).await.unwrap_err().violations[0].field,
            field,
            "{path}"
        );
    }
    let long = format!("/search?query={}", "a".repeat(2001));
    let refused = agent.request(Method::Get, &long, Value::Null).await;
    assert_eq!(refused.unwrap_err().violations[0].field, "query");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_search_follows_the_trash_a_merge_and_a_purge(owner: PgPool) {
    let server = Server::start(owner).await;
    server.read_issues();
    let agent = server.acme().await;
    agent.issues(["Alpha", "Bravo", "Alpine"]).await;
    let comment = json!({ "body": "A yak appears" });
    agent.post("/issues/ENG-1/comments", comment).await;
    all_read(&server).await;

    agent.delete("/issues/ENG-1").await.unwrap();
    assert_eq!(with_words(&agent, "yak").await, [""; 0]);
    assert_eq!(with_words(&agent, "ENG-1").await, [""; 0]);
    for path in ["/issues/ENG-2/similar", "/search?query=mountains"] {
        let found = agent.get(path).await.to_string();
        assert!(!found.contains("ENG-1"), "{found}");
    }
    let trashed = agent.get("/search?query=yak&filter=trashed:yes").await;
    assert_eq!(trashed["items"][0]["key"], "ENG-1");
    agent.post("/issues/ENG-1/restore", Value::Null).await;

    let into = json!({ "into": "ENG-2" });
    agent.post("/issues/ENG-1/merge", into).await;
    assert_eq!(with_words(&agent, "bravo yak").await, ["ENG-2"]);
    assert_eq!(with_words(&agent, "alpha yak").await, [""; 0]);
    assert_eq!(with_words(&agent, "alpha").await, ["ENG-2"]);
    assert_eq!(with_words(&agent, "eng-1").await, ["ENG-2"]);

    agent.delete("/issues/ENG-2").await.unwrap();
    sqlx::raw_sql(
        "set session_replication_role = replica;
         update issues set trashed_at = trashed_at - interval '31 days' where trashed_at is not null;
         set session_replication_role = origin",
    )
    .execute(&server.owner)
    .await
    .unwrap();
    server.store.prune().await.unwrap();
    let left: i64 = sqlx::query_scalar(
        "select (select count(*) from comment_words) + (select count(*) from issue_words)
              + (select count(*) from passages) + (select count(*) from passage_vectors)",
    )
    .fetch_one(&server.owner)
    .await
    .unwrap();
    assert_eq!(left, 3, "the words, the passage and the vector of ENG-3");
}

pub async fn all_read(server: &Server) {
    for _ in 0..world::TRIES {
        let unread = "select count(*) from passages where needs_embedding";
        let unread: i64 = sqlx::query_scalar(unread)
            .fetch_one(&server.owner)
            .await
            .unwrap();
        if unread == 0 {
            return;
        }
        tokio::time::sleep(world::LOOK).await;
    }
    panic!("waited two minutes for the model");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_duplicate_in_other_words_is_found(owner: PgPool) {
    let server = Server::start(owner).await;
    server.read_issues();
    let agent = server.acme().await;
    file(
        &agent,
        "Users cannot sign in after changing their password",
        "They see a blank page.",
    )
    .await;
    file(
        &agent,
        "Dark mode for the settings page",
        "The colors hurt at night.",
    )
    .await;
    file(
        &agent,
        "Export invoices as PDF",
        "Accounting asks for it each month.",
    )
    .await;
    file(
        &agent,
        "Login is broken once a password was reset",
        "Nothing shows but white.",
    )
    .await;
    all_read(&server).await;

    let head = agent.head().await;
    let query = SimilarQuery::default();
    let similar = agent
        .send(SearchResult::similar(&"eng-4".into(), &query))
        .await
        .unwrap();
    assert_eq!(similar.head, head, "reading a text is not a change");
    let keys: Vec<_> = similar
        .items
        .iter()
        .map(|found| found.key.as_str())
        .collect();
    assert_eq!(keys[0], "ENG-1");
    assert!(!keys.contains(&"ENG-4") && keys.len() == 3, "{keys:?}");
    assert_eq!(similar.items[0].matched_in, MatchedIn::Semantic);
    assert!(similar.items[0].similarity > similar.items[1].similarity);

    let found = search(&agent, "Authentication fails when credentials are renewed").await;
    assert!(
        ["ENG-1", "ENG-4"].contains(&found[0].key.as_str()),
        "{found:?}"
    );

    let found = search(&agent, " eng-2 ").await;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].matched_in, MatchedIn::Key);
    assert_eq!(search(&agent, "UTF-8").await.len(), 4);

    let edit = json!({ "title": "Bills should be downloadable documents" });
    agent.patch("/issues/ENG-4", edit).await.unwrap();
    all_read(&server).await;
    let similar = agent
        .send(SearchResult::similar(&"ENG-3".into(), &query))
        .await
        .unwrap();
    assert_eq!(similar.items[0].key, "ENG-4");

    // A vector that no reading of ENG-3 gives shows that the kept one is compared.
    let odd = "update passage_vectors set vector = (
                 select v.vector from passage_vectors v join issues i on i.id = v.source_id
                 where i.number = 2)
               where source_id = (select id from issues where number = 3)";
    sqlx::query(odd).execute(&server.owner).await.unwrap();
    let similar = agent
        .send(SearchResult::similar(&"ENG-3".into(), &query))
        .await;
    let nearest = &similar.unwrap().items[0];
    assert_eq!(nearest.key, "ENG-2");
    assert!(nearest.similarity.unwrap() > 0.99);
}
