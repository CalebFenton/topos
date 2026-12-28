//! The description of an issue or a project: its edits, and the texts that they replaced.

use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::{FieldCode, Method, Problem, ProblemType};

use crate::acme::{a_month_later, two_teams};
use crate::world::{Agent, Server};

/// Saves each of `texts` as the description of what is at `path`.
async fn save_texts(agent: &Agent, path: &str, texts: &[&str]) {
    for text in texts {
        let version = agent.get(path).await["descriptionVersion"].clone();
        let new = json!({ "description": text, "descriptionVersion": version });
        let saved = agent.patch(path, new).await.unwrap();
        assert_eq!(
            saved["descriptionVersion"],
            version.as_i64().unwrap() + 1,
            "{path}: every save moves the version"
        );
        assert_eq!(agent.get(path).await["description"], *text, "{path}");
    }
}

async fn versions_kept(agent: &Agent, path: &str) -> Vec<i64> {
    let kept = agent.get(&format!("{path}/description-versions")).await;
    let kept = kept["items"].as_array().unwrap().iter();
    kept.map(|kept| kept["version"].as_i64().unwrap()).collect()
}

async fn read(agent: &Agent, issue: &str, version: i32) -> Result<Value, Problem> {
    let path = format!("/issues/{issue}/description-versions/{version}");
    agent.request(Method::Get, &path, Value::Null).await
}

async fn merge(agent: &Agent, issue: &str, into: &str) {
    let path = format!("/issues/{issue}/merge");
    agent.post(&path, json!({ "into": into })).await;
}

/// Acme with ENG-1, whose description is "one two two".
async fn described(owner: PgPool) -> (Server, Agent) {
    let (server, agent) = two_teams(owner).await;
    let new = json!({ "team": "ENG", "title": "t", "description": "one two two" });
    agent.post("/issues", new).await;
    (server, agent)
}

async fn edit(agent: &Agent, edits: &[(&str, &str)], more: Value) -> Result<Value, Problem> {
    let edits = edits.iter();
    let edits = edits.map(|(old, new)| json!({ "old": old, "new": new }));
    let mut body = json!({ "descriptionEdits": edits.collect::<Vec<_>>() });
    if let Value::Object(more) = more {
        body.as_object_mut().unwrap().extend(more);
    }
    agent.patch("/issues/ENG-1", body).await
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn each_edit_works_on_what_the_one_before_it_left(owner: PgPool) {
    let (_server, agent) = described(owner).await;
    let edits = [("one", "1"), ("1 two", "1, 2,")];
    let second = edit(&agent, &edits, Value::Null).await.unwrap();
    assert_eq!(second["description"], "1, 2, two");
    assert_eq!(second["descriptionVersion"], 2);
    let same = edit(&agent, &[("1,", "1,")], Value::Null).await.unwrap();
    assert_eq!(same, second, "an edit that changes nothing is no version");
    let whole = [("1, 2, two", "")];
    let cleared = edit(&agent, &whole, Value::Null).await.unwrap();
    assert_eq!(cleared["description"], Value::Null);
    assert_eq!(cleared["descriptionVersion"], 3);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn optimistic_conflict_of_an_edit_names_its_place_and_its_matches(owner: PgPool) {
    let (_server, agent) = described(owner).await;
    for (edits, entry, count) in [
        (&[("one", "1"), ("gone", "x")][..], 1, 0),
        (&[("two", "2")][..], 0, 2),
    ] {
        let problem = edit(&agent, edits, Value::Null).await.unwrap_err();
        assert_eq!(problem.r#type, ProblemType::EditMismatch);
        assert_eq!((problem.entry, problem.count), (Some(entry), Some(count)));
    }
    assert_eq!(
        agent.get("/issues/ENG-1").await["description"],
        "one two two"
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn optimistic_conflict_of_a_version_stops_an_edit_that_would_match(owner: PgPool) {
    let (_server, agent) = described(owner).await;
    save_texts(&agent, "/issues/ENG-1", &["one"]).await;
    let stale = json!({ "descriptionVersion": 1 });
    let stale = edit(&agent, &[("one", "1")], stale).await.unwrap_err();
    assert_eq!(stale.r#type, ProblemType::DescriptionChanged);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_edit_and_a_whole_text_do_not_go_together(owner: PgPool) {
    let (_server, agent) = described(owner).await;
    let whole = json!({ "description": "whole" });
    let both = edit(&agent, &[("one", "1")], whole).await.unwrap_err();
    assert_eq!(both.violations[0].field, "descriptionEdits");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_edit_makes_no_text_over_the_limit(owner: PgPool) {
    let (_server, agent) = described(owner).await;
    let long = "x".repeat(99_999);
    let long = edit(&agent, &[("one", &long)], Value::Null).await;
    assert_eq!(long.unwrap_err().violations[0].code, FieldCode::TooLong);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_replaced_text_is_listed_and_read(owner: PgPool) {
    let (_server, agent) = described(owner).await;
    save_texts(&agent, "/issues/ENG-1", &["second"]).await;
    let updated = agent.updated("ENG-1").await;
    save_texts(&agent, "/issues/ENG-1", &["third"]).await;
    let list = agent.get("/issues/ENG-1/description-versions").await;
    let newest = &list["items"][0];
    assert!(
        newest.get("description").is_none(),
        "a list has no long text"
    );
    assert_eq!(newest["at"].as_str(), updated.as_deref());
    assert_eq!(newest["actor"]["user"], "caleb");
    assert_eq!(
        read(&agent, "ENG-1", 1).await.unwrap()["description"],
        "one two two"
    );
    let none = read(&agent, "ENG-1", 4).await.unwrap_err();
    assert_eq!(none.candidates, ["2", "1"]);
}

/// A workspace where `writer` made ENG-1 and the project Login.
async fn with_two_texts(writer: &Agent) {
    let team = json!({ "key": "ENG", "name": "Eng" });
    writer.post("/teams", team).await;
    let new = json!({ "team": "ENG", "title": "t", "description": "first" });
    writer.post("/issues", new).await;
    let new = json!({ "name": "Login", "teams": ["ENG"], "description": "first" });
    writer.post("/projects", new).await;
}

const TEXTS: [&str; 2] = ["/issues/ENG-1", "/projects/Login"];

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn each_save_of_an_agent_is_a_version(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.workspace("agents", "ann").await;
    with_two_texts(&agent).await;
    for path in TEXTS {
        save_texts(&agent, path, &["a", "ab", "abc"]).await;
        assert_eq!(versions_kept(&agent, path).await, [3, 2, 1], "{path}");
        let first = agent.get(&format!("{path}/description-versions/1")).await;
        assert_eq!(first["description"], "first", "{path}");
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_saves_of_a_person_who_types_are_one_version(owner: PgPool) {
    let server = Server::start(owner).await;
    let person = server.in_person("acme", "caleb").await;
    with_two_texts(&person).await;
    for path in TEXTS {
        save_texts(&person, path, &["a", "ab", "abc", "abcd"]).await;
        assert_eq!(versions_kept(&person, path).await, [1], "{path}");
        // To bring back an earlier text loses nothing of the text that it replaces.
        save_texts(&person, path, &["first"]).await;
        assert_eq!(versions_kept(&person, path).await, [5, 1], "{path}");
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn after_a_pause_the_save_of_a_person_is_a_new_version(owner: PgPool) {
    let server = Server::start(owner).await;
    let person = server.in_person("acme", "caleb").await;
    with_two_texts(&person).await;
    for path in TEXTS {
        save_texts(&person, path, &["a", "ab"]).await;
    }
    sqlx::raw_sql(
        "begin; set local session_replication_role = replica;
         update description_versions set created_at = created_at - interval '11 minutes';
         commit",
    )
    .execute(&server.owner)
    .await
    .unwrap();
    for path in TEXTS {
        save_texts(&person, path, &["later", "later on"]).await;
        assert_eq!(versions_kept(&person, path).await, [3, 1], "{path}");
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_text_that_a_person_clears_is_kept(owner: PgPool) {
    let server = Server::start(owner).await;
    let person = server.in_person("acme", "caleb").await;
    with_two_texts(&person).await;
    for path in TEXTS {
        for (text, clear) in [("a", Value::Null), ("b", json!("")), ("c", json!(" \n"))] {
            save_texts(&person, path, &[text]).await;
            let version = person.get(path).await["descriptionVersion"].clone();
            let clear = json!({ "description": clear, "descriptionVersion": version });
            let cleared = person.patch(path, clear).await.unwrap();
            assert_eq!(cleared["description"], Value::Null, "{path}");
        }
        assert_eq!(versions_kept(&person, path).await, [6, 4, 2, 1], "{path}");
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_first_text_of_what_was_made_without_one_is_kept(owner: PgPool) {
    let server = Server::start(owner).await;
    let person = server.in_person("acme", "caleb").await;
    let team = json!({ "key": "ENG", "name": "Eng" });
    person.post("/teams", team).await;
    person.issues(["t"]).await;
    let new = json!({ "name": "Login", "teams": ["ENG"] });
    person.post("/projects", new).await;
    for path in TEXTS {
        save_texts(&person, path, &["first", "a", "ab", "abc"]).await;
        assert_eq!(versions_kept(&person, path).await, [2], "{path}");
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn white_space_alone_is_no_text(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    let blank = json!({ "description": " \n\u{a0}" });
    let with = |mut new: Value| {
        new["description"] = blank["description"].clone();
        new
    };
    let issue = with(json!({ "team": "ENG", "title": "t" }));
    let batch = json!({ "issues": [with(json!({ "team": "OPS", "title": "t" }))] });
    let project = with(json!({ "name": "Login", "teams": ["ENG"] }));
    agent.post("/issues", issue).await;
    agent.post("/issues/batch", batch).await;
    agent.post("/projects", project).await;
    for path in ["/issues/ENG-1", "/issues/OPS-1", "/projects/Login"] {
        let made = agent.get(path).await;
        assert_eq!(made["description"], Value::Null, "{path}");
        let head = agent.head().await;
        let same = agent.patch(path, blank.clone()).await.unwrap();
        assert_eq!(same, made, "{path}: none takes the place of none");
        assert_eq!(agent.head().await, head, "{path}");

        save_texts(&agent, path, &["a b"]).await;
        let edits = json!({ "descriptionEdits": [
            { "old": "a", "new": "" }, { "old": "b", "new": "" }
        ] });
        let cleared = agent.patch(path, edits).await.unwrap();
        assert_eq!(cleared["description"], Value::Null, "{path}");
        assert_eq!(cleared["descriptionVersion"], 3, "{path}");
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_blank_text_is_not_kept(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    let new = json!({ "team": "ENG", "title": "t", "description": " \n" });
    agent.post("/issues", new).await;
    save_texts(&agent, "/issues/ENG-1", &["a", "b"]).await;
    assert_eq!(versions_kept(&agent, "/issues/ENG-1").await, [2]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_merge_keeps_the_texts_that_an_earlier_merge_brought(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent.issues(["last", "stays", "goes"]).await;
    save_texts(&agent, "/issues/ENG-3", &["one", "two"]).await;
    save_texts(&agent, "/issues/ENG-2", &["own"]).await;
    let before = agent.get("/issues/ENG-3/description-versions").await;
    merge(&agent, "ENG-3", "ENG-2").await;
    merge(&agent, "ENG-2", "ENG-1").await;
    let list = agent.get("/issues/ENG-1/description-versions").await;
    let list = list["items"].as_array().unwrap().iter();
    let list: Vec<_> = list
        .map(|kept| {
            (
                kept["fromIssue"].as_str().unwrap(),
                kept["version"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(list, [("ENG-2", 2), ("ENG-3", 3), ("ENG-3", 2)]);
    let one = read(&agent, "eng-3", 2).await.unwrap();
    assert_eq!(one["description"], "one");
    assert_eq!(one["at"], before["items"][0]["at"], "it keeps its time");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn each_key_of_a_merged_issue_reads_the_texts_of_that_issue(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    for (team, title) in [("ENG", "stays"), ("OPS", "goes")] {
        let new = json!({ "team": team, "title": title, "description": format!("{title} one") });
        agent.post("/issues", new).await;
        save_texts(&agent, &format!("/issues/{team}-1"), &["two"]).await;
    }
    let moved = agent.patch("/issues/OPS-1", json!({ "team": "ENG" })).await;
    assert_eq!(moved.unwrap()["key"], "ENG-2");
    let [empty] = agent.issues(["empty"]).await;
    for key in ["ENG-2", &empty] {
        merge(&agent, key, "ENG-1").await;
    }
    let renamed = agent.patch("/teams/ENG", json!({ "key": "CORE" })).await;
    renamed.unwrap();
    for (keys, text, from) in [
        (
            &["CORE-2", "core-2", "ENG-2", "OPS-1"][..],
            "goes one",
            json!("CORE-2"),
        ),
        (&["CORE-1", "ENG-1"], "stays one", Value::Null),
    ] {
        for key in keys {
            let version = read(&agent, key, 1).await.unwrap();
            assert_eq!(
                (&version["description"], &version["fromIssue"]),
                (&json!(text), &from)
            );
        }
    }
    for key in ["CORE-3", "ENG-3"] {
        assert_eq!(read(&agent, key, 1).await.unwrap_err().status, 404, "{key}");
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_key_that_a_merged_issue_had_stays_its_own_after_a_move(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    for (team, text) in [("ENG", "stays"), ("OPS", "goes")] {
        let new = json!({ "team": team, "title": text, "description": text });
        agent.post("/issues", new).await;
        save_texts(&agent, &format!("/issues/{team}-1"), &["two"]).await;
    }
    merge(&agent, "OPS-1", "ENG-1").await;
    // The issue that stays had no number in OPS, only the one that went.
    let moved = agent.patch("/issues/ENG-1", json!({ "team": "OPS" })).await;
    assert_eq!(moved.unwrap()["key"], "OPS-2");
    assert_eq!(
        read(&agent, "OPS-1", 1).await.unwrap()["description"],
        "goes"
    );
    assert_eq!(
        read(&agent, "OPS-2", 1).await.unwrap()["description"],
        "stays"
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_erased_issue_takes_the_texts_and_files_that_a_merge_brought(owner: PgPool) {
    let (server, agent) = two_teams(owner).await;
    agent.issues(["stays", "goes"]).await;
    let file = agent.upload("early.log", b"hunter2").await.unwrap();
    let first = format!("hunter2 {}", file.markdown);
    save_texts(&agent, "/issues/ENG-2", &[&first, "hunter2"]).await;
    merge(&agent, "ENG-2", "ENG-1").await;
    assert_eq!(
        server.files.all().len(),
        1,
        "an earlier text names the file"
    );
    agent.delete("/issues/ENG-1").await.unwrap();
    a_month_later(&server.owner).await;
    server.store.prune().await.unwrap();
    let left: Vec<String> = sqlx::query_scalar(
        "select description from description_versions union all select changed::text from changes
         union all select name from files",
    )
    .fetch_all(&server.owner)
    .await
    .unwrap();
    let left = left.join("\n");
    assert!(
        !left.contains("hunter2") && !left.contains("early.log"),
        "{left}"
    );
}
