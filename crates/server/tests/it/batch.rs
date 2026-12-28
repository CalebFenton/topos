//! `POST` and `PATCH /issues/batch`: all of it happens, or nothing does.

use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::{Call, Issues, Method, Problem, ProblemType};

use crate::acme::{field, keys, two_teams};
use crate::world::Agent;

pub fn create(issues: &Value) -> Call<Issues> {
    let mut call = Call::new(Method::Post, ["issues", "batch"]);
    call.body = Some(json!({ "issues": issues }));
    call
}

fn entry(more: Value) -> Value {
    let mut new = json!({ "team": "ENG", "title": "x" });
    let Value::Object(more) = more else {
        panic!("{more} is no object")
    };
    new.as_object_mut().unwrap().extend(more);
    new
}

/// The fields that the server refuses in a batch of new issues.
async fn wrong_fields(agent: &Agent, issues: Value) -> Vec<String> {
    let head = agent.head().await;
    let problem = agent.send(create(&issues)).await.unwrap_err();
    assert_eq!(agent.head().await, head, "a refused batch wrote something");
    let mut fields: Vec<_> = problem.violations.into_iter().map(|e| e.field).collect();
    fields.sort();
    fields
}

async fn change(agent: &Agent, issues: Value, set: Value) -> Result<Value, Problem> {
    let body = json!({ "issues": issues, "set": set });
    agent.patch("/issues/batch", body).await
}

async fn change_is_refused(agent: &Agent, issues: Value, set: Value) -> Problem {
    let head = agent.head().await;
    let problem = change(agent, issues, set).await.unwrap_err();
    assert_eq!(agent.head().await, head, "a refused batch wrote something");
    problem
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_batch_makes_its_issues_in_the_order_of_its_entries(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    let teams = ["ENG", "OPS"];
    let titles: Vec<_> = (0..50).map(|n| n.to_string()).collect();
    let entries = titles.iter().zip(teams.iter().cycle());
    let entries: Vec<_> = entries
        .map(|(title, team)| json!({ "team": team, "title": title }))
        .collect();
    let made = agent.request(Method::Post, "/issues/batch", json!({ "issues": entries }));
    let made = made.await.unwrap();
    assert_eq!(field(&made, "title"), titles);
    assert_eq!(field(&made, "key")[..3], ["ENG-1", "OPS-1", "ENG-2"]);
    assert_eq!(
        keys(&agent, "sort=rank&limit=200").await,
        field(&made, "key")
    );
    assert!(
        made["items"][0].get("description").is_none(),
        "a row of a list"
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_entries_of_a_batch_name_each_other_by_ref(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    let entries = json!([
        entry(json!({ "parent": "ref:last" })),
        entry(json!({ "ref": "waits", "blockedBy": ["ref:last"] })),
        entry(json!({ "ref": "last", "blocks": ["ref:waits"] })),
    ]);
    agent.send(create(&entries)).await.unwrap();
    assert_eq!(agent.get("/issues/ENG-1").await["parent"], "ENG-3");
    let last = agent.get("/issues/ENG-3").await;
    assert_eq!(
        (&last["blocks"], &last["subIssues"]["total"]),
        (&json!(["ENG-2"]), &json!(1))
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_entry_of_a_batch_names_what_is_there_already(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent.post("/labels", json!({ "name": "bug" })).await;
    agent.issues(["known"]).await;
    let new = json!([entry(json!({ "labels": ["bug"], "blockedBy": ["ENG-1"] }))]);
    agent.send(create(&new)).await.unwrap();
    let made = agent.get("/issues/ENG-2").await;
    assert_eq!(
        (&made["labels"], &made["blockedBy"]),
        (&json!(["bug"]), &json!(["ENG-1"]))
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn idempotency_key_covers_a_whole_batch(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    let call = create(&json!([entry(json!({})), entry(json!({}))])).key("once");
    let first = agent.client.answer(&call).await.unwrap();
    let head = agent.head().await;
    let again = agent.client.answer(&call).await.unwrap();
    assert!(again.replayed && !first.replayed);
    assert_eq!(first.value, again.value);
    assert_eq!(agent.head().await, head);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_batch_names_every_reference_that_finds_nothing(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    let bad = json!([
        entry(json!({ "status": "Dnoe" })),
        entry(json!({})),
        entry(json!({ "parent": "ENG-99", "assignee": "nobody" })),
        entry(json!({ "parent": "ref:gone" })),
    ]);
    let expected = [
        "issues[0].status",
        "issues[2].assignee",
        "issues[2].parent",
        "issues[3].parent",
    ];
    assert_eq!(wrong_fields(&agent, bad).await, expected);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_batch_names_the_entry_of_a_wrong_shape(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    for (more, field) in [
        (json!({ "colour": 1 }), "issues[1].colour"),
        (json!({ "title": " " }), "issues[1].title"),
    ] {
        let bad = json!([entry(json!({})), entry(more)]);
        assert_eq!(wrong_fields(&agent, bad).await, [field]);
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_ref_names_one_entry_of_a_batch(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    let twice = json!([entry(json!({ "ref": "a" })), entry(json!({ "ref": "a" }))]);
    assert_eq!(wrong_fields(&agent, twice).await, ["issues[1].ref"]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_ref_is_nothing_outside_of_a_batch(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    let alone = agent.request(Method::Post, "/issues", entry(json!({ "ref": "a" })));
    assert_eq!(alone.await.unwrap_err().violations[0].field, "ref");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_batch_names_every_entry_of_a_loop_of_parents(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    let looped = json!([
        entry(json!({ "ref": "a", "parent": "ref:c" })),
        entry(json!({ "ref": "b", "parent": "ref:a" })),
        entry(json!({ "ref": "c", "parent": "ref:b" })),
        entry(json!({ "parent": "ref:a" })),
    ]);
    let parents = ["issues[0].parent", "issues[1].parent", "issues[2].parent"];
    assert_eq!(wrong_fields(&agent, looped).await, parents);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_batch_has_1_to_50_entries(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    let many = vec![entry(json!({})); 51];
    for wrong in [json!([]), json!(many)] {
        assert_eq!(wrong_fields(&agent, wrong).await, ["issues"]);
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_batch_of_changes_answers_in_the_order_of_its_issues(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    let [one, two] = agent.issues(["one", "two"]).await;
    let set = json!({ "status": "done", "estimate": 3 });
    let all = change(&agent, json!([two, one]), set).await.unwrap();
    assert_eq!(field(&all, "key"), [two, one]);
    assert_eq!(field(&all, "status"), ["Done", "Done"]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_batch_of_changes_names_the_issue_that_is_wrong(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent.issues(["one", "two"]).await;
    let (done, wrong) = (json!({ "status": "Done" }), json!({ "status": "Dnoe" }));
    for (issues, set, field) in [
        (json!(["ENG-1", "ENG-9"]), &done, "issues[1]"),
        (json!(["ENG-1", "ENG-2", "eng-1"]), &done, "issues[2]"),
        (json!(["ENG-1"]), &wrong, "set.status"),
    ] {
        let problem = change_is_refused(&agent, issues, set.clone()).await;
        assert_eq!(problem.violations[0].field, field);
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn one_issue_that_cannot_change_stops_the_whole_batch(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent.issues(["one", "two"]).await;
    let both = || json!(["ENG-1", "ENG-2"]);
    let under = change_is_refused(&agent, both(), json!({ "parent": "ENG-2" })).await;
    assert_eq!(under.r#type, ProblemType::Cycle);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn optimistic_conflict_in_a_batch_names_the_issue(owner: PgPool) {
    let (_server, agent) = two_teams(owner).await;
    agent.issues(["one", "two"]).await;
    let held = json!({ "assignee": "me", "expect": { "title": "one" } });
    let held = change_is_refused(&agent, json!(["ENG-1", "ENG-2"]), held).await;
    assert_eq!(held.r#type, ProblemType::ValueChanged);
    assert_eq!(held.issue.as_deref(), Some("ENG-2"));
}
