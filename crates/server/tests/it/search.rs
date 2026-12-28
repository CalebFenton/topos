//! `GET /search` and `GET /issues/{issue}/similar`: by words at once, and by meaning when the
//! model has read a text.

use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::{MatchedIn, Method, SearchQuery, SearchResult, SimilarQuery};

use crate::acme::{a_month_later, field};
use crate::world::{self, Agent, Server};

pub async fn search(agent: &Agent, query: &str) -> Vec<SearchResult> {
    let query = SearchQuery {
        query: query.to_owned(),
        ..SearchQuery::default()
    };
    let found = agent.send(SearchResult::search(&query)).await;
    found.unwrap().items
}

async fn with_words(agent: &Agent, query: &str) -> Vec<String> {
    let found = search(agent, query).await.into_iter();
    found
        .filter(|found| found.matched_in != MatchedIn::Semantic)
        .map(|found| found.key)
        .collect()
}

async fn similar(agent: &Agent, issue: &str) -> Vec<SearchResult> {
    let call = SearchResult::similar(&issue.into(), &SimilarQuery::default());
    agent.send(call).await.unwrap().items
}

pub async fn file(agent: &Agent, title: &str, description: &str) {
    let new = json!({ "team": "ENG", "title": title, "description": description });
    agent.post("/issues", new).await;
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
async fn words_are_found_at_once_wherever_they_are(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    for (title, text) in [
        (
            "The queue stops",
            "- `connect` failed:\n  ECONNREFUSED in crates/store/src/tx.rs.",
        ),
        (
            "Reconnect the queue",
            "Authentication by <b>email</b>, version 1.2.3",
        ),
        ("Ünïcode 漢字 and foo_bar", ""),
    ] {
        file(&agent, title, text).await;
    }
    for (query, keys) in [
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
        assert_eq!(with_words(&agent, query).await, keys, "{query}");
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_snippet_shows_the_words_and_what_is_around_them(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let long = "Nothing to see. ".repeat(30);
    let trace = format!("{long}\n\n- `connect` failed:\n  ECONNREFUSED in src/tx.rs. {long}");
    file(&agent, "The queue stops", &trace).await;
    let found = &search(&agent, "tx.rs").await[0];
    assert_eq!(found.matched_in, MatchedIn::Description);
    let snippet = found.snippet.as_deref().unwrap();
    assert!(snippet.contains("ECONNREFUSED in src/tx.rs."), "{snippet}");
    assert!(snippet.starts_with('…') && snippet.ends_with('…') && !snippet.contains('\n'));
    let found = &search(&agent, "stops").await[0];
    assert_eq!(
        (found.matched_in, found.similarity),
        (MatchedIn::Title, None)
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_comment_is_found_as_a_part_of_its_issue(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    file(&agent, "Reconnect the queue", "").await;
    let words = json!({ "body": "Seen with a *Yubikey*" });
    let comment = agent.post("/issues/ENG-1/comments", words).await;
    // The second one has a word of the title too.
    for query in ["yubikey", "queue yubikeys"] {
        let found = &search(&agent, query).await[0];
        assert_eq!(
            (found.key.as_str(), found.matched_in),
            ("ENG-1", MatchedIn::Comment)
        );
        assert_eq!(json!(found.comment), comment["id"]);
        assert_eq!(found.snippet.as_deref(), Some("Seen with a *Yubikey*"));
    }
    assert_eq!(
        search(&agent, "reconnect").await[0].matched_in,
        MatchedIn::Title
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_search_follows_each_edit_at_once(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    file(&agent, "Reconnect the queue", "Refused").await;
    let words = json!({ "body": "A yubikey" });
    let comment = agent.post("/issues/ENG-1/comments", words).await;
    let comment = format!("/comments/{}", comment["id"].as_str().unwrap());
    let text = json!({ "description": "Timeout", "descriptionVersion": 1 });
    for (path, change, before, after) in [
        (
            "/issues/ENG-1",
            json!({ "title": "Restart the broker" }),
            "queue yubikey",
            "broker yubikey",
        ),
        ("/issues/ENG-1", text, "refused", "timeout"),
        (
            &comment,
            json!({ "body": "A passkey" }),
            "yubikey",
            "passkey",
        ),
    ] {
        assert_eq!(with_words(&agent, before).await, ["ENG-1"], "{before}");
        agent.patch(path, change).await.unwrap();
        assert_eq!(with_words(&agent, before).await, [""; 0], "{before}");
        assert_eq!(with_words(&agent, after).await, ["ENG-1"], "{after}");
    }
    agent.delete(&comment).await.unwrap();
    assert_eq!(with_words(&agent, "passkey").await, [""; 0]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_search_keeps_to_its_workspace(owner: PgPool) {
    let server = Server::start(owner).await;
    server.acme().await.issues(["Login"]).await;
    let other = server.workspace("other", "peter").await;
    for query in ["login", "ENG-1"] {
        assert_eq!(search(&other, query).await, [], "{query}");
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_search_takes_a_filter_and_a_limit(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent
        .issues(["Login one", "Login two", "Login three"])
        .await;
    let done = json!({ "status": "Done" });
    agent.patch("/issues/ENG-2", done).await.unwrap();
    for (query, keys) in [
        ("login&filter=category:completed", &["ENG-2"][..]),
        ("eng-1&filter=status:Canceled", &[]),
    ] {
        let found = agent.get(&format!("/search?query={query}")).await;
        assert_eq!(field(&found, "key"), keys, "{query}");
    }
    let two = agent.get("/search?query=login&limit=2").await;
    assert_eq!(field(&two, "key").len(), 2);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_search_names_the_parameter_that_is_wrong(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["One"]).await;
    let long = format!("/search?query={}", "a".repeat(2001));
    for (path, field) in [
        ("/search", "query"),
        ("/search?query=", "query"),
        ("/search?query=a%00b", "query"),
        (&long, "query"),
        ("/search?query=a&limit=51", "limit"),
        ("/search?query=a&filter=colour:red", "filter"),
        ("/issues/ENG-1/similar?limit=0", "limit"),
    ] {
        let wrong = agent.request(Method::Get, path, Value::Null).await;
        assert_eq!(wrong.unwrap_err().violations[0].field, field, "{path}");
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_in_the_trash_is_found_only_when_asked(owner: PgPool) {
    let server = Server::start(owner).await;
    server.read_issues();
    let agent = server.acme().await;
    agent.issues(["Alpha", "Bravo"]).await;
    let comment = json!({ "body": "A yak appears" });
    agent.post("/issues/ENG-1/comments", comment).await;
    all_read(&server).await;
    agent.delete("/issues/ENG-1").await.unwrap();
    for query in ["yak", "ENG-1"] {
        assert_eq!(with_words(&agent, query).await, [""; 0], "{query}");
    }
    for path in ["/issues/ENG-2/similar", "/search?query=mountains"] {
        let found = agent.get(path).await;
        assert!(
            !field(&found, "key").contains(&"ENG-1".to_owned()),
            "{path}"
        );
    }
    let trashed = agent.get("/search?query=yak&filter=trashed:yes").await;
    assert_eq!(field(&trashed, "key"), ["ENG-1"]);
    agent.post("/issues/ENG-1/restore", Value::Null).await;
    assert_eq!(with_words(&agent, "yak").await, ["ENG-1"]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_merged_issue_is_found_as_the_one_that_stays(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["Alpha", "Bravo"]).await;
    let comment = json!({ "body": "A yak appears" });
    agent.post("/issues/ENG-1/comments", comment).await;
    let into = json!({ "into": "ENG-2" });
    agent.post("/issues/ENG-1/merge", into).await;
    for (query, keys) in [
        ("bravo yak", &["ENG-2"][..]),
        ("alpha", &["ENG-2"]),
        ("eng-1", &["ENG-2"]),
        // The comment has no word of the title that went.
        ("alpha yak", &[]),
    ] {
        assert_eq!(with_words(&agent, query).await, keys, "{query}");
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_erased_issue_leaves_no_words_and_no_vectors(owner: PgPool) {
    let server = Server::start(owner).await;
    server.read_issues();
    let agent = server.acme().await;
    agent.issues(["Alpha"]).await;
    let comment = json!({ "body": "A yak appears" });
    agent.post("/issues/ENG-1/comments", comment).await;
    all_read(&server).await;
    agent.delete("/issues/ENG-1").await.unwrap();
    a_month_later(&server.owner).await;
    server.store.prune().await.unwrap();
    for table in [
        "comment_words",
        "issue_words",
        "passages",
        "passage_vectors",
    ] {
        let left = sqlx::AssertSqlSafe(format!("select count(*) from {table}"));
        let left: i64 = sqlx::query_scalar(left)
            .fetch_one(&server.owner)
            .await
            .unwrap();
        assert_eq!(left, 0, "{table}");
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_key_finds_its_issue_and_nothing_else(owner: PgPool) {
    let server = Server::start(owner).await;
    server.read_issues();
    let agent = server.acme().await;
    agent.issues(["Alpha", "Bravo", "Charlie"]).await;
    all_read(&server).await;
    let found = search(&agent, " eng-2 ").await;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        (&*found[0].key, found[0].matched_in),
        ("ENG-2", MatchedIn::Key)
    );
    let found = search(&agent, "UTF-8").await;
    assert_eq!(found.len(), 3, "it looks like a key, and is a text");
}

/// Four issues, of which the first and the last are about the same.
async fn with_a_duplicate(owner: PgPool) -> (Server, Agent) {
    let server = Server::start(owner).await;
    server.read_issues();
    let agent = server.acme().await;
    for (title, text) in [
        (
            "Users cannot sign in after changing their password",
            "They see a blank page.",
        ),
        (
            "Dark mode for the settings page",
            "The colors hurt at night.",
        ),
        (
            "Export invoices as PDF",
            "Accounting asks for it each month.",
        ),
        (
            "Login is broken once a password was reset",
            "Nothing shows but white.",
        ),
    ] {
        file(&agent, title, text).await;
    }
    all_read(&server).await;
    (server, agent)
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_duplicate_in_other_words_is_the_most_similar(owner: PgPool) {
    let (_server, agent) = with_a_duplicate(owner).await;
    let head = agent.head().await;
    let found = similar(&agent, "eng-4").await;
    let keys: Vec<_> = found.iter().map(|found| found.key.as_str()).collect();
    assert_eq!(keys[0], "ENG-1");
    assert!(!keys.contains(&"ENG-4") && keys.len() == 3, "{keys:?}");
    assert_eq!(found[0].matched_in, MatchedIn::Semantic);
    assert!(found[0].similarity > found[1].similarity);
    let found = search(&agent, "Authentication fails when credentials are renewed").await;
    assert!(["ENG-1", "ENG-4"].contains(&&*found[0].key), "{found:?}");
    assert_eq!(agent.head().await, head, "to read a text is no change");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_new_title_is_read_by_the_model_again(owner: PgPool) {
    let (server, agent) = with_a_duplicate(owner).await;
    let edit = json!({ "title": "Bills should be downloadable documents" });
    agent.patch("/issues/ENG-4", edit).await.unwrap();
    all_read(&server).await;
    assert_eq!(similar(&agent, "ENG-3").await[0].key, "ENG-4");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn similar_issues_come_from_the_vector_that_is_kept(owner: PgPool) {
    let (server, agent) = with_a_duplicate(owner).await;
    // No reading of ENG-3 gives this vector.
    let odd = "update passage_vectors set vector = (
                 select v.vector from passage_vectors v join issues i on i.id = v.source_id
                 where i.number = 2)
               where source_id = (select id from issues where number = 3)";
    sqlx::query(odd).execute(&server.owner).await.unwrap();
    let nearest = &similar(&agent, "ENG-3").await[0];
    assert_eq!(nearest.key, "ENG-2");
    assert!(nearest.similarity.unwrap() > 0.99);
}
