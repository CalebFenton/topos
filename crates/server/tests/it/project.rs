use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::{Method, ProblemType};

use crate::world::{Agent, Server};

async fn login(server: &Server) -> Agent {
    let agent = server.acme().await;
    let ops = json!({ "key": "OPS", "name": "Ops" });
    agent.post("/teams", ops).await;
    let project = json!({ "name": "Login", "teams": ["eng"], "description": "one" });
    agent.post("/projects", project).await;
    for name in ["Alpha", "Beta", "Launch"] {
        let path = "/projects/login/milestones";
        agent.post(path, json!({ "name": name })).await;
    }
    agent
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_replaced_text_can_be_read(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = login(&server).await;
    let path = "/projects/Login";
    let write = |text: Value, version: i32| {
        let body = json!({ "description": text, "descriptionVersion": version });
        agent.patch(path, body)
    };
    let unseen = agent.patch(path, json!({ "description": "two" })).await;
    assert_eq!(
        unseen.unwrap_err().violations[0].field,
        "descriptionVersion"
    );
    let two = write(json!("two"), 1).await.unwrap();
    assert_eq!(
        (&two["description"], &two["descriptionVersion"]),
        (&json!("two"), &json!(2))
    );
    let stale = write(json!("three"), 1).await.unwrap_err();
    assert_eq!(stale.r#type, ProblemType::DescriptionChanged);
    assert_eq!(stale.current.unwrap()["description"], "two");
    write(json!("two"), 1).await.unwrap();
    write(Value::Null, 2).await.unwrap();

    let versions = agent.get("/projects/Login/description-versions").await;
    let items = versions["items"].as_array().unwrap();
    let numbers: Vec<_> = items.iter().map(|item| item["version"].clone()).collect();
    assert_eq!(numbers, [2, 1]);
    assert!(items[0].get("description").is_none());
    assert_eq!(items[0]["actor"]["user"], "caleb");
    let part = json!({ "descriptionEdits": [{ "old": "ou", "new": "i" }] });
    let part = agent.patch(path, part).await.unwrap_err();
    assert_eq!(part.r#type, ProblemType::EditMismatch);
    let first = agent.get("/projects/Login/description-versions/1").await;
    assert_eq!(first["description"], "one");
    for unknown in ["3", "0", "x", "99999999999"] {
        let path = format!("/projects/Login/description-versions/{unknown}");
        let get = agent.request(Method::Get, &path, Value::Null);
        assert_eq!(get.await.unwrap_err().status, 404, "{unknown}");
    }
    let log = agent.get("/changes?after=0&limit=200").await.to_string();
    assert!(!log.contains("two"), "the log copies the text: {log}");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_brings_its_team_and_keeps_its_project(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = login(&server).await;
    let head = agent.head().await;
    let new = json!({ "team": "OPS", "title": "Rotate", "project": "login", "milestone": "beta" });
    let issue = agent.post("/issues", new).await;
    assert_eq!(
        (&issue["project"], &issue["milestone"]),
        (&json!("Login"), &json!("Beta"))
    );
    let log = agent
        .get(&format!("/changes?after={head}&fields=object,op,changed"))
        .await;
    let teams = json!({ "teams": { "from": ["ENG"], "to": ["ENG", "OPS"] } });
    assert_eq!(
        log["items"][0],
        json!({ "op": "update", "object": "project", "changed": teams })
    );
    assert_eq!(log["items"].as_array().unwrap().len(), 2);

    let child = json!({ "team": "ENG", "title": "Child", "parent": "OPS-1" });
    let child = agent.post("/issues", child).await;
    assert_eq!(
        (&child["project"], &child["milestone"]),
        (&json!("Login"), &Value::Null)
    );
    let alone = json!({ "team": "ENG", "title": "x", "parent": "OPS-1", "project": null });
    assert_eq!(agent.post("/issues", alone).await["project"], Value::Null);

    let less = agent.patch("/projects/Login", json!({ "teams": ["ENG"] }));
    let refused = less.await.unwrap_err();
    assert_eq!(refused.r#type, ProblemType::ProjectInUse);
    assert_eq!(refused.count, Some(1));
    let refused = agent.delete("/projects/Login").await.unwrap_err();
    assert_eq!(refused.r#type, ProblemType::ProjectInUse);
    assert_eq!(refused.count, Some(2));

    let project = agent.get("/projects/Login").await;
    let mut progress =
        json!({ "backlog": 2, "unstarted": 0, "started": 0, "completed": 0, "canceled": 0 });
    assert_eq!(project["progress"], progress);
    agent
        .patch("/issues/OPS-1", json!({ "status": "Done" }))
        .await
        .unwrap();
    progress["backlog"] = json!(1);
    progress["completed"] = json!(1);
    let page = agent.get("/projects").await;
    assert_eq!(page["items"][0]["progress"], progress);
    assert!(page["items"][0].get("description").is_none());
    for issue in ["OPS-1", "ENG-1"] {
        let path = format!("/issues/{issue}");
        agent
            .patch(&path, json!({ "project": null }))
            .await
            .unwrap();
    }
    agent.delete("/projects/Login").await.unwrap();
    assert_eq!(agent.get("/projects").await["items"], json!([]));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_milestone_is_one_of_the_issues_project(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = login(&server).await;
    let other = json!({ "name": "Search", "teams": ["ENG"] });
    agent.post("/projects", other).await;
    let later = json!({ "name": "Later" });
    agent.post("/projects/Search/milestones", later).await;
    let [key] = agent.issues(["Plan"]).await;
    let path = format!("/issues/{key}");
    let edit = |body: Value| agent.patch(&path, body);

    let alone = edit(json!({ "milestone": "Beta" })).await.unwrap_err();
    assert_eq!(alone.violations[0].field, "milestone");
    assert!(alone.violations[0].message.contains("`project`"));
    let foreign = json!({ "project": "Login", "milestone": "Later" });
    let problem = edit(foreign).await.unwrap_err();
    assert_eq!(problem.violations[0].candidates.len(), 3);
    edit(json!({ "project": "Login", "milestone": "Beta" }))
        .await
        .unwrap();
    let same = edit(json!({ "project": "LOGIN" })).await.unwrap();
    assert_eq!(same["milestone"], "Beta");
    let moved = edit(json!({ "project": "Search" })).await.unwrap();
    assert_eq!(moved["milestone"], Value::Null);
    let back = json!({ "project": "Login", "milestone": "Beta" });
    edit(back).await.unwrap();

    let first = json!({ "position": 0, "expect": { "position": 2 } });
    let launch = "/projects/Login/milestones/Launch";
    agent.patch(launch, first).await.unwrap();
    let head = agent.head().await;
    agent
        .delete("/projects/Login/milestones/Beta")
        .await
        .unwrap();
    let issue = agent.get(&path).await;
    assert_eq!(
        (&issue["project"], &issue["milestone"]),
        (&json!("Login"), &Value::Null)
    );
    let project = agent.get("/projects/Login").await;
    let milestones = project["milestones"].as_array().unwrap();
    let order: Vec<_> = milestones
        .iter()
        .map(|one| (one["name"].as_str().unwrap(), one["position"].as_i64()))
        .collect();
    assert_eq!(order, [("Launch", Some(0)), ("Alpha", Some(1))]);
    assert_eq!(agent.head().await, head + 2);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_project_that_cannot_be_is_refused(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = login(&server).await;
    let patch = |body: Value| agent.patch("/projects/Login", body);
    let dates = json!({ "startDate": "2027-02-01", "targetDate": "2027-03-01" });
    patch(dates).await.unwrap();
    for wrong in [
        json!({ "startDate": "2027-04-01" }),
        json!({ "targetDate": "2027-01-01" }),
    ] {
        let problem = patch(wrong).await.unwrap_err();
        assert_eq!(problem.violations[0].field, "targetDate");
    }
    let problem = patch(json!({ "teams": [] })).await.unwrap_err();
    assert_eq!(problem.violations[0].field, "teams");
    let wrong = json!({ "teams": ["ENG", "DEV"], "lead": "bob" });
    let problem = patch(wrong).await.unwrap_err();
    let fields: Vec<_> = problem
        .violations
        .iter()
        .map(|e| e.field.as_str())
        .collect();
    assert_eq!(fields, ["teams[1]", "lead"]);
    let again = json!({ "name": "LOGIN", "teams": ["ENG"] });
    let problem = agent.request(Method::Post, "/projects", again).await;
    assert_eq!(problem.unwrap_err().existing.as_deref(), Some("Login"));
    let mine = json!({ "lead": "me", "expect": { "lead": null } });
    assert_eq!(patch(mine.clone()).await.unwrap()["lead"], "caleb");
    let lost = patch(mine).await.unwrap_err();
    assert_eq!(lost.r#type, ProblemType::ValueChanged);

    let head = agent.head().await;
    let same = json!({ "teams": ["eng", "ENG"], "lead": "CALEB", "status": "backlog" });
    let before = agent.get("/projects/Login").await;
    assert_eq!(patch(same).await.unwrap(), before);
    assert_eq!(agent.head().await, head);
}

/// Nothing in the database wants a project to have a team, and one without must not keep the
/// workspace from being read.
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_project_without_a_team_is_read_and_gets_one(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = login(&server).await;
    sqlx::raw_sql(
        "begin; set local session_replication_role = replica;
         delete from project_teams;
         update workspaces set names_seq = names_seq + 1, seq = seq + 1; commit",
    )
    .execute(&server.owner)
    .await
    .unwrap();
    let project = agent.get("/projects/Login").await;
    assert_eq!(project["teams"], json!([]));
    assert_eq!(project["milestones"].as_array().unwrap().len(), 3);
    let teams = json!({ "teams": ["OPS"] });
    let project = agent.patch("/projects/Login", teams).await.unwrap();
    assert_eq!(project["teams"], json!(["OPS"]));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn issues_in_the_trash_do_not_hold_a_project(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = login(&server).await;
    let batch = json!({ "issues": [
        { "team": "ENG", "title": "child", "parent": "ref:up" },
        { "team": "OPS", "title": "up", "ref": "up", "project": "login", "milestone": "beta" },
    ] });
    let made = agent.post("/issues/batch", batch).await;
    assert_eq!(made["items"][0]["project"], "Login");
    let teams = || async { agent.get("/projects/Login").await["teams"].clone() };
    assert_eq!(teams().await, json!(["ENG", "OPS"]));

    agent.delete("/issues/OPS-1").await.unwrap();
    assert_eq!(agent.get("/projects/Login").await["progress"]["backlog"], 1);
    let less = agent.patch("/projects/Login", json!({ "teams": ["ENG"] }));
    less.await.unwrap();
    let back = agent.request(Method::Post, "/issues/OPS-1/restore", Value::Null);
    let back = back.await.unwrap();
    assert_eq!(
        (&back["project"], &back["milestone"]),
        (&Value::Null, &Value::Null)
    );

    let moved = agent.patch("/issues/ENG-1", json!({ "team": "OPS" }));
    assert_eq!(moved.await.unwrap()["project"], "Login");
    assert_eq!(teams().await, json!(["ENG", "OPS"]));

    agent.delete("/issues/OPS-2").await.unwrap();
    agent.delete("/projects/Login").await.unwrap();
    assert_eq!(agent.get("/issues/OPS-2").await["project"], Value::Null);
}
