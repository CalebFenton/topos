use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::{Method, Reason};

use crate::world::Server;

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_old_key_keeps_working_and_is_never_given_away(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let [key] = agent.issues(["Moved house"]).await;
    agent
        .patch("/teams/ENG", json!({ "key": "core" }))
        .await
        .unwrap();
    for old_or_new in [key.as_str(), "core-1"] {
        let issue = agent.get(&format!("/issues/{old_or_new}")).await;
        assert_eq!(issue["key"], "CORE-1");
        assert_eq!(issue["url"], "https://topos.test/acme/issue/CORE-1");
    }
    let taken = json!({ "key": "Eng", "name": "Another" });
    let problem = agent
        .request(Method::Post, "/teams", taken)
        .await
        .unwrap_err();
    assert_eq!(
        (problem.reason, problem.existing),
        (Some(Reason::NameTaken), Some("ENG".to_owned()))
    );
    let back = agent
        .patch("/teams/CORE", json!({ "key": "ENG" }))
        .await
        .unwrap();
    assert_eq!(back["key"], "ENG");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_status_goes_only_when_its_issues_have_a_place(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let [one, two] = agent.issues(["one", "two"]).await;
    for key in [&one, &two] {
        let status = json!({ "status": "In Review" });
        agent
            .patch(&format!("/issues/{key}"), status)
            .await
            .unwrap();
    }
    let delete = |status: &str| {
        let path = format!("/teams/ENG/statuses/{status}");
        let agent = &agent;
        async move { agent.delete(&path).await }
    };
    let refused = delete("In%20Review").await.unwrap_err();
    assert_eq!(refused.reason, Some(Reason::StatusInUse));
    assert_eq!(refused.more["count"], 2);
    assert_eq!(
        delete("Backlog").await.unwrap_err().reason,
        Some(Reason::DefaultStatus)
    );
    assert_eq!(
        delete("Todo").await.unwrap_err().reason,
        Some(Reason::LastInCategory)
    );
    assert_eq!(
        delete("In%20Review?move_to=In%20Review")
            .await
            .unwrap_err()
            .reason,
        Some(Reason::StatusInUse)
    );

    let before = agent.get(&format!("/issues/{one}")).await;
    let head = agent.head().await;
    delete("In%20Review?move_to=Done").await.unwrap();
    let after = agent.get(&format!("/issues/{one}")).await;
    assert_eq!(
        (&after["status"], &after["category"]),
        (&json!("Done"), &json!("completed"))
    );
    assert_eq!(after["started_at"], before["started_at"]);
    assert!(after["completed_at"].is_string());
    assert_eq!(after["updated_at"], before["updated_at"]);
    let log = agent
        .get(&format!("/changes?after={head}&fields=op,object,handle"))
        .await;
    let expected = json!([
        { "op": "update", "object": "issue", "handle": one },
        { "op": "update", "object": "issue", "handle": two },
        { "op": "delete", "object": "status", "handle": "In Review" },
        { "op": "update", "object": "status", "handle": "Done" },
        { "op": "update", "object": "status", "handle": "Canceled" },
    ]);
    assert_eq!(log["items"], expected);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn names_are_unique_without_case(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let label = agent.post("/labels", json!({ "name": "Bug a/b?c" })).await;
    let post = |path: &'static str, body: Value| agent.request(Method::Post, path, body);
    let problem = post("/labels", json!({ "name": "bug A/B?C" }))
        .await
        .unwrap_err();
    assert_eq!(problem.existing.as_deref(), Some("Bug a/b?c"));
    let todo = json!({ "name": "todo", "category": "started" });
    let problem = post("/teams/ENG/statuses", todo).await.unwrap_err();
    assert_eq!(problem.existing.as_deref(), Some("Todo"));
    let reserved = post("/labels", json!({ "name": "None" }))
        .await
        .unwrap_err();
    assert_eq!(reserved.errors[0].field, "name");
    let again = json!({ "name": "other", "id": label["id"] });
    assert_eq!(
        post("/labels", again).await.unwrap_err().reason,
        Some(Reason::IdTaken)
    );

    let renamed = agent
        .patch("/labels/bug%20a%2Fb%3Fc", json!({ "name": "BUG a/b?c" }))
        .await;
    assert_eq!(renamed.unwrap()["name"], "BUG a/b?c");
}
