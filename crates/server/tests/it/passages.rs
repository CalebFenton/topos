//! What a search finds by meaning: every passage of a description and of a comment.

use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, PgPool};
use topos_api::{MatchedIn, Method, SearchPage, SearchQuery, SearchResult, SimilarQuery};
use topos_server::Model;
use topos_server::store::search::{self, Meaning};

use crate::search::{all_read, file, search};
use crate::world::{Agent, Server, model};

const NIGHTS: &str = "The job started at two and wrote its usual report. ";

async fn count(server: &Server, what: &str) -> i64 {
    let count = format!("select count(*) from {what}");
    let count = sqlx::query_scalar(AssertSqlSafe(count)).fetch_one(&server.owner);
    count.await.unwrap()
}

async fn comment(agent: &Agent, issue: &str, body: &str) -> String {
    let path = format!("/issues/{issue}/comments");
    let made = agent.post(&path, json!({ "body": body })).await;
    made["id"].as_str().unwrap().to_owned()
}

async fn page(agent: &Agent, q: &str) -> SearchPage {
    let query = SearchQuery {
        query: q.to_owned(),
        ..SearchQuery::default()
    };
    agent.send(SearchResult::search(&query)).await.unwrap()
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_fact_deep_in_a_comment_is_found_by_its_meaning(owner: PgPool) {
    let server = Server::start(owner).await;
    server.read_issues();
    let agent = server.acme().await;
    let [export, dark] = agent
        .issues(["Nightly export is killed", "Dark mode for the settings"])
        .await;
    comment(&agent, &export, "Seen again on Tuesday.").await;
    let fact = "Swapped the default allocator for jemalloc. Memory still grew, so it is ruled out.";
    let long = format!("{}\n\n{fact}", NIGHTS.repeat(40));
    let long = comment(&agent, &export, &long).await;
    comment(&agent, &dark, "The colors hurt at night.").await;
    all_read(&server).await;
    assert_eq!(count(&server, "passages").await, 6);

    let question = "did anybody try another malloc library as the memory grows";
    let found = &search(&agent, question).await[0];
    assert_eq!(
        (found.key.as_str(), found.matched_in),
        (export.as_str(), MatchedIn::Semantic)
    );
    assert_eq!(found.comment.map(|id| id.to_string()), Some(long.clone()));
    let snippet = found.snippet.as_deref().unwrap();
    assert!(
        snippet.starts_with('…') && snippet.contains("Memory still grew"),
        "{snippet}"
    );

    // A duplicate is like the issue, and not like something that was said about it.
    let similar = SearchResult::similar(&dark.as_str().into(), &SimilarQuery::default());
    let similar = agent.send(similar).await.unwrap().items;
    assert!(similar.iter().all(|found| found.comment.is_none()));

    let path = format!("/comments/{long}");
    agent.delete(&path).await.unwrap();
    let comments = |found: Vec<SearchResult>| found.into_iter().filter_map(|found| found.comment);
    let mut left = comments(search(&agent, question).await);
    assert!(left.all(|id| id.to_string() != long));
    agent.post(&format!("{path}/restore"), Value::Null).await;
    all_read(&server).await;
    let mut back = comments(search(&agent, question).await);
    assert!(back.any(|id| id.to_string() == long));

    agent
        .patch(&path, json!({ "body": "Nothing new." }))
        .await
        .unwrap();
    all_read(&server).await;
    assert_eq!(count(&server, "passages").await, 5, "the later part went");
    assert_eq!(count(&server, "passage_vectors").await, 5);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_later_passage_of_a_description_is_found_and_shown(owner: PgPool) {
    let server = Server::start(owner).await;
    server.read_issues();
    let agent = server.acme().await;
    let end = "Customers in Norway pay the wrong tax on their invoices.";
    file(
        &agent,
        "Notes of the week",
        &format!("{}\n\n{end}", NIGHTS.repeat(60)),
    )
    .await;
    file(&agent, "Dark mode", "The colors hurt at night.").await;
    all_read(&server).await;

    let found = &search(&agent, "incorrect VAT on invoices of Norwegian clients").await[0];
    assert_eq!((found.key.as_str(), found.comment), ("ENG-1", None));
    let snippet = found.snippet.as_deref().unwrap();
    assert!(
        snippet.starts_with('…') && snippet.contains("Norway"),
        "{snippet}"
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_that_the_model_has_not_read_is_no_perfect_match(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    // This one is read as it is created, and the other one waits.
    let new = json!({ "team": "ENG", "title": "Login fails after a password reset" });
    agent.post("/issues?similar=true", new).await;
    file(
        &agent,
        "Notes",
        "Reset the counter. The password list fails to load after login.",
    )
    .await;

    let found = page(&agent, "login fails after a password reset").await;
    let keys: Vec<_> = found.items.iter().map(|found| found.key.as_str()).collect();
    assert_eq!(keys, ["ENG-1", "ENG-2"]);
    assert_eq!(found.items[1].matched_in, MatchedIn::Description);
    assert_eq!(found.pending_vectors, 1);
    let few = page(&agent, "password reset").await;
    assert_eq!(few.items.len(), 2, "words come first, read or not");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_create_lists_similar_issues_and_is_found_at_once(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let new = |title: &str, description: &str| json!({ "team": "ENG", "title": title, "description": description });
    let create = async |query: &str, body: Value| {
        let path = format!("/issues{query}");
        agent.request(Method::Post, &path, body).await.unwrap()
    };
    let first = new("Users cannot sign in after changing their password", "");
    let made = create("?similar=true", first).await;
    assert!(made.get("similar").is_none(), "there is no other: {made}");
    create("?similar=true", new("Export invoices as PDF", "")).await;
    assert_eq!(page(&agent, "ENG-1").await.pending_vectors, 0);

    let again = new("Login is broken once a password was reset", "White page.");
    let (head, passages) = (agent.head().await, count(&server, "passages").await);
    let dry = create("?similar=true&dryRun=true", again.clone()).await;
    assert_eq!(dry["key"], "ENG-3");
    assert_eq!(dry["similar"][0]["key"], "ENG-1");
    assert_eq!(dry["similar"].as_array().unwrap().len(), 2);
    assert_eq!(agent.head().await, head);
    assert_eq!(count(&server, "passages").await, passages);

    let plain = create("", again.clone()).await;
    assert!(plain.get("similar").is_none(), "{plain}");
    assert_eq!(page(&agent, "ENG-1").await.pending_vectors, 1);
    let similar = create("?similar=true&fields=key,similar", again).await;
    let keys: Vec<_> = similar["similar"].as_array().unwrap().iter().collect();
    // The model has not read ENG-3, and only it can say what is similar.
    assert_eq!(keys.len(), 2, "{similar}");
    assert_eq!(keys[0]["key"], "ENG-1");
    let list = agent.get("/issues").await;
    assert!(list["items"][0].get("similar").is_none());

    let end = "Customers in Norway pay the wrong tax.";
    let long = new(
        "Notes of the week",
        &format!("{}\n\n{end}", NIGHTS.repeat(60)),
    );
    create("?similar=true", long).await;
    let found = &search(&agent, "what the job wrote in its weekly notes").await[0];
    assert_eq!(found.key, "ENG-5", "its head is found at once");
    assert_eq!(page(&agent, "ENG-1").await.pending_vectors, 2);
    server.read_issues();
    all_read(&server).await;
    let parts = "passages where issue_id = (select id from issues where number = 5)";
    assert!(count(&server, parts).await > 2);

    let wrong = json!({ "team": "ENG", "title": "x" });
    let wrong = agent.request(Method::Post, "/issues?similar=maybe", wrong);
    assert_eq!(wrong.await.unwrap_err().violations[0].field, "similar");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_passage_follows_its_issue_and_the_title(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let [from, to] = agent.issues(["Alpha", "Bravo"]).await;
    let body = NIGHTS.repeat(60);
    let moved = comment(&agent, &from, &body).await;
    server.read_issues();
    all_read(&server).await;
    let parts = format!("passages where comment_id = '{moved}'");
    let before = count(&server, &parts).await;
    assert!(before > 1);

    let title = json!({ "title": "Alpine" });
    agent
        .patch(&format!("/issues/{from}"), title)
        .await
        .unwrap();
    all_read(&server).await;
    let read = format!("{parts} and version = 2 and embedded_version = 2");
    assert_eq!(count(&server, &read).await, before);

    let into = json!({ "into": to });
    agent.post(&format!("/issues/{from}/merge"), into).await;
    all_read(&server).await;
    let there = format!("{parts} and issue_id = (select id from issues where number = 2)");
    assert_eq!(count(&server, &there).await, before);
    let lost = "passages p where not exists (
        select from passage_vectors v where v.source_id = p.source_id and v.part = p.part)";
    assert_eq!(count(&server, lost).await, 0);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_write_that_leaves_a_comment_as_it_was_makes_no_work_for_the_search(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let [issue] = agent.issues(["Alpha"]).await;
    comment(&agent, &issue, "Seen again.").await;
    let derived = async || {
        let rows = "select w.xmin::text, p.xmin::text, p.version from comment_words w
                    join passages p using (comment_id)";
        let rows = sqlx::query_as::<_, (String, String, i32)>(rows).fetch_one(&server.owner);
        rows.await.unwrap()
    };
    let before = derived().await;
    let same = "update comments set body = body, issue_id = issue_id, trashed_at = trashed_at";
    let same = sqlx::query(same).execute(&server.owner).await.unwrap();
    assert_eq!(same.rows_affected(), 1);
    assert_eq!(derived().await, before);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_text_that_changes_while_the_model_reads_still_needs_an_embedding(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    file(&agent, "Alpha", "One.").await;
    file(&agent, "Bravo", "Two.").await;
    let topos = server
        .store
        .workspaces_needing_embeddings()
        .await
        .unwrap()
        .remove(0);
    let texts = server
        .store
        .read(&topos, async |tx| search::unembedded(tx, 9).await);
    let (texts, _) = texts.await.unwrap();
    let mut read: Vec<Meaning> = Vec::new();
    for text in texts.iter().flat_map(search::UnembeddedText::texts) {
        read.push(model().read(text.to_owned()).await.unwrap());
    }
    let edit = json!({ "title": "Charlie" });
    agent.patch("/issues/ENG-1", edit).await.unwrap();
    let keep = server.store.write(&topos, None, 200, async |tx| {
        search::keep_embeddings(tx, &texts, &read).await
    });
    keep.await.unwrap();
    assert_eq!(page(&agent, "ENG-1").await.pending_vectors, 1);
    let kept = "passages p join passage_vectors using (source_id, part)
                join issues i on i.id = p.issue_id where i.title = 'Bravo' and not p.needs_embedding";
    assert_eq!(count(&server, kept).await, 1);
    assert_eq!(count(&server, "passage_vectors").await, 1);

    server
        .store
        .invalidate_stale_model_embeddings(Model::NAME)
        .await
        .unwrap();
    assert_eq!(page(&agent, "ENG-1").await.pending_vectors, 1);
    server
        .store
        .invalidate_stale_model_embeddings("another")
        .await
        .unwrap();
    assert_eq!(page(&agent, "ENG-1").await.pending_vectors, 2);
}
