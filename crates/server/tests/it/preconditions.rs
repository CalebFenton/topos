//! `expect` and `descriptionVersion`: a write from an old state does not go over a newer one.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::ProblemType;

use crate::world::{Agent, Server};

/// The paths of the document whose `PATCH` takes `expect`.
fn paths_with_expect() -> BTreeSet<String> {
    let document = topos_server::document();
    let paths = document["paths"].as_object().unwrap().iter();
    let takes = |item: &Value| {
        let schema = &item["patch"]["requestBody"]["content"]["application/json"]["schema"];
        let schema = schema["$ref"].as_str().map(|name| &name[1..]);
        schema
            .is_some_and(|name| !document.pointer(name).unwrap()["properties"]["expect"].is_null())
    };
    let paths = paths.filter(|(_, item)| takes(item));
    paths.map(|(path, _)| path.replace("/api/v1", "")).collect()
}

/// An admin's own token, and one object of every kind that a person changes.
async fn one_of_each(server: &Server) -> Agent {
    let person = server.in_person("acme", "caleb").await;
    for (path, new) in [
        ("/teams", json!({ "key": "ENG", "name": "Old" })),
        ("/labels", json!({ "name": "Old" })),
        ("/views", json!({ "name": "Old" })),
        ("/projects", json!({ "name": "Old", "teams": ["ENG"] })),
        ("/projects/Old/milestones", json!({ "name": "Old" })),
        (
            "/teams/ENG/statuses",
            json!({ "name": "Old", "category": "started" }),
        ),
        ("/issues", json!({ "team": "ENG", "title": "Old" })),
        ("/issues/ENG-1/comments", json!({ "body": "Old" })),
    ] {
        person.post(path, new).await;
    }
    person
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn optimistic_conflict_stops_a_stale_change_of_every_object(owner: PgPool) {
    let server = Server::start(owner).await;
    let person = one_of_each(&server).await;
    let comments = person.get("/issues/ENG-1/comments").await;
    let comment = comments["items"][0]["id"].as_str().unwrap();
    let project = person.get("/projects/Old").await;
    let project = project["id"].as_str().unwrap();
    let mut tried = BTreeSet::new();
    for (path, at, field) in [
        (
            "/comments/{comment}",
            format!("/comments/{comment}"),
            "body",
        ),
        ("/issues/{issue}", "/issues/ENG-1".to_owned(), "title"),
        ("/labels/{label}", "/labels/Old".to_owned(), "name"),
        (
            "/projects/{project}",
            format!("/projects/{project}"),
            "name",
        ),
        (
            "/projects/{project}/milestones/{milestone}",
            format!("/projects/{project}/milestones/Old"),
            "name",
        ),
        ("/teams/{team}", "/teams/ENG".to_owned(), "name"),
        (
            "/teams/{team}/statuses/{status}",
            "/teams/ENG/statuses/Old".to_owned(),
            "name",
        ),
        ("/users/{user}", "/users/me".to_owned(), "name"),
        ("/views/{view}", "/views/Old".to_owned(), "name"),
        ("/workspace", "/workspace".to_owned(), "name"),
    ] {
        let before = person.get(&at).await;
        let changed = person.patch(&at, json!({ field: "New" })).await;
        changed.unwrap_or_else(|problem| panic!("{path}: {problem}"));
        // A new name is a new handle, and the id stays.
        let at = match (at.strip_suffix("Old"), before["id"].as_str()) {
            (Some(list), Some(id)) => format!("{list}{id}"),
            _ => at,
        };
        let head = person.head().await;
        let change = |seen: &Value| json!({ field: "Newer", "expect": { field: seen } });
        let stale = person.patch(&at, change(&before[field])).await;
        let stale = stale.unwrap_err();
        assert_eq!(stale.r#type, ProblemType::ValueChanged, "{path}");
        let current = stale.current.map(Value::Object);
        assert_eq!(current, Some(json!({ field: "New" })), "{path}");
        assert_eq!(person.head().await, head, "{path}: it wrote something");
        let seen = person.patch(&at, change(&json!("New"))).await;
        assert_eq!(seen.unwrap()[field], "Newer", "{path}");
        tried.insert(path.to_owned());
    }
    assert_eq!(
        tried,
        paths_with_expect(),
        "each PATCH with `expect` is tried"
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn optimistic_conflict_lets_one_of_many_writers_win(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = Arc::new(server.acme().await);
    agent.issues(["Take me"]).await;
    let sent = (0..10).map(|_| {
        let agent = agent.clone();
        let take = json!({ "assignee": "me", "expect": { "assignee": null } });
        tokio::spawn(async move { agent.patch("/issues/ENG-1", take).await })
    });
    let mut won = 0;
    for answer in sent.collect::<Vec<_>>() {
        match answer.await.unwrap() {
            Ok(_) => won += 1,
            Err(problem) => {
                assert_eq!(problem.r#type, ProblemType::ValueChanged);
                assert_eq!(problem.current.unwrap()["assignee"], "caleb");
            }
        }
    }
    assert_eq!(won, 1);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn expect_names_a_field_that_is_there(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["One"]).await;
    let misspelled = json!({ "assignee": "me", "expect": { "owner": null } });
    let problem = agent.patch("/issues/ENG-1", misspelled).await.unwrap_err();
    assert_eq!(problem.violations[0].field, "expect.owner");
}

/// ENG-1, whose description is "two" in version 3.
async fn described(owner: PgPool) -> (Server, Agent) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["Text"]).await;
    for (version, text) in [(1, "one"), (2, "two")] {
        let text = json!({ "description": text, "descriptionVersion": version });
        agent.patch("/issues/ENG-1", text).await.unwrap();
    }
    (server, agent)
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_description_that_is_there_is_replaced_only_with_its_version(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["Text"]).await;
    let edit = async |body: Value| agent.patch("/issues/ENG-1", body).await;
    // Nothing is lost when there is no text yet.
    edit(json!({ "description": "one" })).await.unwrap();
    let blind = edit(json!({ "description": "two" })).await.unwrap_err();
    assert_eq!(blind.violations[0].field, "descriptionVersion");
    let two = json!({ "description": "two", "descriptionVersion": 2 });
    assert_eq!(edit(two.clone()).await.unwrap()["descriptionVersion"], 3);
    let again = edit(two).await.unwrap();
    assert_eq!(again["descriptionVersion"], 3, "the text is there already");
    let cleared = json!({ "description": null, "descriptionVersion": 3 });
    assert_eq!(edit(cleared).await.unwrap()["description"], Value::Null);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn optimistic_conflict_of_a_description_changes_no_other_field(owner: PgPool) {
    let (_server, agent) = described(owner).await;
    for stale in [
        json!({ "description": "three", "descriptionVersion": 2, "title": "New" }),
        json!({ "descriptionVersion": 2, "title": "New" }),
    ] {
        let problem = agent.patch("/issues/ENG-1", stale).await.unwrap_err();
        assert_eq!(problem.r#type, ProblemType::DescriptionChanged);
        let current = json!({ "description": "two", "descriptionVersion": 3 });
        assert_eq!(problem.current.map(Value::Object), Some(current));
    }
    let now = agent.get("/issues/ENG-1").await;
    assert_eq!(
        (&now["title"], &now["description"]),
        (&json!("Text"), &json!("two"))
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_log_has_the_version_of_a_description_and_not_its_words(owner: PgPool) {
    let (_server, agent) = described(owner).await;
    let log = agent.get("/changes?after=0&limit=200&issue=ENG-1").await;
    let last = &log["items"].as_array().unwrap().last().unwrap()["changed"];
    assert_eq!(last["descriptionVersion"], json!({ "from": 2, "to": 3 }));
    assert!(!log.to_string().contains("two"), "{log}");
}
