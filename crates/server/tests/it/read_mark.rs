//! `PUT` and `DELETE /issues/{issue}/read-mark`: a person says which words they have read.

use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::{Method, Problem, ProblemType};

use crate::acme::keys;
use crate::inbox::{World, waited};
use crate::world::Browser;

const MARK: &str = "/issues/ENG-1/read-mark";

/// ENG-1 that an agent wrote, with the title "One" and one description.
async fn written(owner: PgPool) -> World {
    let world = World::new(owner).await;
    let new = json!({ "team": "ENG", "title": "One", "description": "First" });
    world.agent.post("/issues", new).await;
    world
}

async fn mark(person: &Browser, version: i32, title: &str) -> Result<Value, Problem> {
    let read = json!({ "version": version, "title": title });
    person.request(Method::Put, MARK, read).await
}

async fn is_read(world: &World) -> bool {
    let [read, unread] = [
        keys(&world.agent, "filter=read:yes").await,
        keys(&world.agent, "filter=read:no").await,
    ];
    assert_eq!(read.len() + unread.len(), 1);
    read.len() == 1
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_read_mark_says_who_and_moves_no_time(owner: PgPool) {
    let world = written(owner).await;
    let before = world.agent.get("/issues/ENG-1").await;
    assert_eq!(before["read"], Value::Null);
    let marked = mark(&world.caleb, 1, "One").await.unwrap();
    assert_eq!(marked["read"]["user"], "caleb");
    assert_eq!(marked["read"]["current"], true);
    assert_eq!(marked["updatedAt"], before["updatedAt"]);
    assert!(is_read(&world).await);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_same_read_mark_again_is_no_change(owner: PgPool) {
    let world = written(owner).await;
    let first = mark(&world.caleb, 1, "One").await.unwrap();
    let head = world.agent.head().await;
    let again = mark(&world.caleb, 1, "One").await.unwrap();
    assert_eq!(again["read"], first["read"]);
    assert_eq!(world.agent.head().await, head);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn only_a_person_in_the_browser_reads(owner: PgPool) {
    let world = written(owner).await;
    let read = json!({ "version": 1, "title": "One" });
    let token = world.caleb.token("laptop", "person").await;
    for token in [&token, &world.agent] {
        let refused = token.put(MARK, read.clone()).await.unwrap_err();
        assert_eq!(refused.status, 403);
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn new_words_end_a_read_mark_and_a_field_does_not(owner: PgPool) {
    let world = written(owner).await;
    for words in [
        json!({ "title": "Other" }),
        json!({ "description": "Second", "descriptionVersion": 1 }),
    ] {
        let now = world.agent.get("/issues/ENG-1").await;
        let read = json!({ "version": now["descriptionVersion"], "title": now["title"] });
        let marked = world.caleb.request(Method::Put, MARK, read);
        marked.await.unwrap();
        let field = json!({ "priority": "high" });
        world.agent.patch("/issues/ENG-1", field).await.unwrap();
        assert!(is_read(&world).await, "a field is no text");
        world
            .agent
            .patch("/issues/ENG-1", words.clone())
            .await
            .unwrap();
        assert!(!is_read(&world).await, "{words}");
        let context = world.agent.get("/issues/ENG-1/context").await;
        assert_eq!(context["read"]["version"], now["descriptionVersion"]);
        assert_eq!(context["read"]["current"], false);
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn who_read_an_issue_hears_once_that_its_words_changed(owner: PgPool) {
    let world = written(owner).await;
    mark(&world.caleb, 1, "One").await.unwrap();
    for title in ["Other", "Another"] {
        let words = json!({ "title": title });
        world.agent.patch("/issues/ENG-1", words).await.unwrap();
    }
    assert_eq!(waited(&world.caleb).await, ["changed ENG-1"]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn who_changes_what_they_read_hears_nothing(owner: PgPool) {
    let world = written(owner).await;
    mark(&world.ann, 1, "One").await.unwrap();
    let words = json!({ "title": "Mine" });
    let mine = world.ann.request(Method::Patch, "/issues/ENG-1", words);
    mine.await.unwrap();
    assert!(!is_read(&world).await);
    assert_eq!(waited(&world.ann).await, [""; 0]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn optimistic_conflict_stops_a_read_mark_of_old_words(owner: PgPool) {
    let world = written(owner).await;
    let words = json!({ "title": "Two", "description": "Second", "descriptionVersion": 1 });
    world.agent.patch("/issues/ENG-1", words).await.unwrap();
    for (version, title) in [(2, "One"), (1, "Two")] {
        let old = mark(&world.ann, version, title).await.unwrap_err();
        assert_eq!(old.r#type, ProblemType::DescriptionChanged);
        assert_eq!(old.current.unwrap()["title"], "Two");
    }
    mark(&world.ann, 2, "Two").await.unwrap();
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn only_who_read_an_issue_takes_the_mark_back(owner: PgPool) {
    let world = written(owner).await;
    mark(&world.ann, 1, "One").await.unwrap();
    let unmark = async |person: &Browser| person.request(Method::Delete, MARK, Value::Null).await;
    assert_eq!(unmark(&world.caleb).await.unwrap_err().status, 403);
    assert_eq!(unmark(&world.ann).await.unwrap()["read"], Value::Null);
    assert!(!is_read(&world).await);
}
