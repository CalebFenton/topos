//! Comments: who may change one, who signs an edit, and the texts that edits replaced.

use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::{Method, ProblemType};

use crate::acme::field;
use crate::inbox::{World, waited};

const COMMENTS: &str = "/issues/ENG-1/comments";

/// ENG-1 with a comment that Caleb wrote in the browser.
async fn commented(owner: PgPool, words: &str) -> (World, Value, String) {
    let world = World::new(owner).await;
    let new = json!({ "team": "ENG", "title": "One" });
    world.caleb.post("/issues", new).await;
    let mine = world.caleb.post(COMMENTS, json!({ "body": words })).await;
    let path = format!("/comments/{}", mine["id"].as_str().unwrap());
    (world, mine, path)
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_comment_keeps_its_text_as_it_was_sent(owner: PgPool) {
    let text = "Tried `x`.\n\n  It *failed*.\n";
    let (world, mine, path) = commented(owner, text).await;
    assert_eq!(mine["body"], text);
    assert_eq!(world.agent.get(&path).await["body"], text);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_comment_moves_the_time_of_its_issue(owner: PgPool) {
    let (world, _, path) = commented(owner, "One").await;
    let mut before = world.agent.updated("ENG-1").await;
    for (method, path, body) in [
        (Method::Post, COMMENTS, json!({ "body": "Two" })),
        (Method::Patch, &path, json!({ "body": "Other" })),
        (Method::Delete, &path, Value::Null),
    ] {
        world.agent.request(method, path, body).await.unwrap();
        let after = world.agent.updated("ENG-1").await;
        assert!(after > before, "{method:?} {path}");
        before = after;
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn only_its_author_and_their_agent_change_a_comment(owner: PgPool) {
    let (world, _, _) = commented(owner, "Of Caleb").await;
    let hers = world.ann.post(COMMENTS, json!({ "body": "Of Ann" })).await;
    let path = format!("/comments/{}", hers["id"].as_str().unwrap());
    let caleb = world.caleb.token("script", "person").await;
    for other in [&world.agent, &caleb] {
        let refused = other.patch(&path, json!({ "body": "No." })).await;
        assert_eq!(refused.unwrap_err().r#type, ProblemType::Forbidden);
    }
    let program = world.ann.token("agent", "agent").await;
    let edit = json!({ "body": "It failed twice.", "expect": { "version": 1 } });
    let edited = program.patch(&path, edit).await.unwrap();
    assert_eq!(
        (&edited["version"], &edited["createdAt"]),
        (&json!(2), &hers["createdAt"])
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_admin_trashes_the_comment_of_another_person_and_an_agent_does_not(owner: PgPool) {
    let (world, _, _) = commented(owner, "Of Caleb").await;
    let hers = world.ann.post(COMMENTS, json!({ "body": "Of Ann" })).await;
    let path = format!("/comments/{}", hers["id"].as_str().unwrap());
    let refused = async |method, path: &str| {
        let refused = world.agent.request(method, path, Value::Null).await;
        assert_eq!(
            refused.unwrap_err().r#type,
            ProblemType::Forbidden,
            "{path}"
        );
    };
    refused(Method::Delete, &path).await;
    let trash = world.caleb.request(Method::Delete, &path, Value::Null);
    trash.await.unwrap();
    refused(Method::Delete, &path).await;
    refused(Method::Post, &format!("{path}/restore")).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_log_has_the_versions_of_a_comment_and_not_its_words(owner: PgPool) {
    let (world, _, path) = commented(owner, "It failed").await;
    let head = world.agent.head().await;
    let edit = json!({ "body": "It failed twice" });
    world.agent.patch(&path, edit).await.unwrap();
    let log = world.agent.changes_after(head).await;
    let version = json!({ "version": { "from": 1, "to": 2 } });
    assert_eq!(log["items"][0]["changed"], version);
    let all = world.agent.get("/changes?after=0&limit=200").await;
    assert!(!all.to_string().contains("failed"), "the log has the text");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_agent_signs_its_edit_of_a_comment_of_its_person(owner: PgPool) {
    let (world, mine, path) = commented(owner, "My words").await;
    assert_eq!(mine["editedBy"], Value::Null);
    let head = world.agent.head().await;
    let edit = json!({ "body": "Its words" });
    let edited = world.agent.patch(&path, edit).await.unwrap();
    let person = json!({ "user": "caleb", "agent": false, "client": "web" });
    let program = json!({ "user": "caleb", "agent": true, "client": "claude-code" });
    assert_eq!(
        (&edited["createdBy"], &edited["editedBy"]),
        (&person, &program)
    );
    assert_eq!(world.agent.get(COMMENTS).await["items"], json!([edited]));
    let log = world.agent.changes_after(head).await;
    let row = &log["items"][0];
    assert_eq!((&row["op"], &row["actor"]), (&json!("update"), &program));
    assert_eq!(row["at"], edited["updatedAt"]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_person_hears_of_an_edit_by_their_agent_and_not_of_their_own(owner: PgPool) {
    let (world, mine, path) = commented(owner, "My words").await;
    let edit = json!({ "body": "Its words" });
    world.agent.patch(&path, edit).await.unwrap();
    let told = world.caleb.get("/notifications").await["items"][0].take();
    assert_eq!(
        (&told["comment"], &told["text"]),
        (&mine["id"], &json!("Its words"))
    );
    assert_eq!(waited(&world.caleb).await, ["changed ENG-1"]);
    let back = json!({ "body": "My words" });
    world
        .caleb
        .request(Method::Patch, &path, back)
        .await
        .unwrap();
    assert_eq!(waited(&world.caleb).await, [""; 0]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_replaced_comment_is_listed_with_its_author_and_read(owner: PgPool) {
    let (world, mine, path) = commented(owner, "My words").await;
    let edit = json!({ "body": "Its words" });
    world.agent.patch(&path, edit).await.unwrap();
    let versions = format!("{path}/versions");
    let kept = json!({ "version": 1, "actor": mine["createdBy"], "at": mine["createdAt"] });
    assert_eq!(world.agent.get(&versions).await["items"], json!([kept]));
    let old = world.agent.get(&format!("{versions}/1")).await;
    assert_eq!(old["body"], "My words");
    let present = format!("{versions}/2");
    let none = world
        .agent
        .request(Method::Get, &present, Value::Null)
        .await;
    assert_eq!(
        none.unwrap_err().candidates,
        ["1"],
        "the present text is none"
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_comment_in_the_trash_is_read_by_its_id_alone(owner: PgPool) {
    let (world, _, path) = commented(owner, "A tachometer").await;
    let agent = &world.agent;
    agent.delete(&path).await.unwrap();
    let trashed = agent.get(&path).await;
    assert_eq!(trashed["body"], "A tachometer");
    assert!(trashed["trashedAt"].is_string());
    let context = agent.get("/issues/ENG-1/context").await;
    assert_eq!(context["comments"], json!([]));
    for list in [COMMENTS, "/search?query=tachometer"] {
        assert_eq!(agent.get(list).await["items"], json!([]), "{list}");
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn to_trash_a_comment_twice_changes_nothing(owner: PgPool) {
    let (world, _, path) = commented(owner, "One").await;
    world.agent.delete(&path).await.unwrap();
    let (head, trashed) = (world.agent.head().await, world.agent.get(&path).await);
    world.agent.delete(&path).await.unwrap();
    assert_eq!(world.agent.get(&path).await, trashed, "the 30 days go on");
    assert_eq!(world.agent.head().await, head);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_person_hears_that_their_agent_trashed_a_comment(owner: PgPool) {
    let (world, _, path) = commented(owner, "A tachometer").await;
    world.agent.delete(&path).await.unwrap();
    let told = world.caleb.get("/notifications").await["items"][0].take();
    assert_eq!(told["text"], "A tachometer");
    assert_eq!(waited(&world.caleb).await, ["trashed ENG-1"]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_comment_in_the_trash_takes_no_edit_and_says_how_to_restore_it(owner: PgPool) {
    let (world, _, path) = commented(owner, "One").await;
    world.agent.delete(&path).await.unwrap();
    let refused = world.agent.patch(&path, json!({ "body": "x" })).await;
    let refused = refused.unwrap_err();
    assert_eq!(refused.r#type, ProblemType::InTrash);
    assert!(
        refused.detail.contains(&format!("{path}/restore")),
        "{refused}"
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_comment_comes_back_as_it_was(owner: PgPool) {
    let (world, mine, path) = commented(owner, "A tachometer").await;
    let (agent, head) = (&world.agent, world.agent.head().await);
    agent.delete(&path).await.unwrap();
    for _ in 0..2 {
        let restore = format!("{path}/restore");
        assert_eq!(agent.post(&restore, Value::Null).await, mine);
    }
    assert_eq!(agent.get(COMMENTS).await["items"], json!([mine]));
    let found = agent.get("/search?query=tachometer").await;
    assert_eq!(field(&found, "key"), ["ENG-1"]);
    let log = agent.changes_after(head).await;
    assert_eq!(
        field(&log, "op"),
        ["trash", "restore"],
        "the second one is no change"
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_comment_does_not_come_back_before_its_issue(owner: PgPool) {
    let (world, _, path) = commented(owner, "One").await;
    world.agent.delete(&path).await.unwrap();
    world.agent.delete("/issues/ENG-1").await.unwrap();
    let restore = format!("{path}/restore");
    let refused = world
        .agent
        .request(Method::Post, &restore, Value::Null)
        .await;
    assert_eq!(refused.unwrap_err().existing.as_deref(), Some("ENG-1"));
}
