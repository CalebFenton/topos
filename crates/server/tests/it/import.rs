use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::{FieldCode, Method, Problem, Reason};

use crate::changes::write_at_random;
use crate::world::{Agent, Server};

fn from_elsewhere() -> Value {
    json!({
        "users": [{ "email": "Ann.O@old.example", "name": "Ann Okafor" }],
        "teams": [{
            "key": "ENG", "former_keys": ["OLD"], "name": "Engineering", "last_number": 70,
            "default_status": "Later",
            "statuses": [
                { "name": "Later", "category": "backlog" },
                { "name": "Shipped", "category": "completed", "color": "#123456" }
            ]
        }],
        "labels": [{ "name": "bug" }],
        "projects": [{
            "project": { "id": "0193a7c2-5b1e-7d3a-9f44-2b6c1e8a7f30", "name": "Calmer logins",
                         "teams": ["OLD"], "status": "completed", "lead": "ann.o@old.example",
                         "description": "Why." },
            "milestones": [{ "name": "Beta" }, { "name": "Launch", "target_date": "2024-03-04" }],
            "description_version": 3,
            "author": { "user": "ann.o@old.example", "client": "linear" },
            "created_at": "2024-02-01T00:00:00Z", "updated_at": "2024-02-02T00:00:00Z"
        }],
        "issues": [
            {
                "issue": { "id": "0193a7c2-5b1e-7d3a-9f44-2b6c1e8a7f10", "team": "ENG",
                           "title": "Parent", "description": "Text.", "status": "Shipped",
                           "project": "Calmer logins", "milestone": "Launch",
                           "priority": "high", "assignee": "ann.o@old.example" },
                "number": 12, "former_keys": ["OLD-3"], "description_version": 4,
                "author": { "user": "ann.o@old.example", "client": "linear" },
                "created_at": "2024-03-01T09:30:00.123456Z", "updated_at": "2024-03-05T00:00:00Z",
                "rank": 7, "started_at": "2024-03-02T00:00:00Z", "completed_at": "2024-03-04T16:00:00Z"
            },
            {
                "issue": { "id": "0193a7c2-5b1e-7d3a-9f44-2b6c1e8a7f11", "team": "ENG",
                           "title": "Child", "parent": "OLD-3", "estimate": 3 },
                "number": 64, "rank": -5, "author": { "agent": true, "client": "a bot" },
                "created_at": "2024-04-01T00:00:00Z", "updated_at": "2024-04-01T00:00:00Z"
            }
        ],
        "relations": [
            { "issue": "ENG-64", "type": "duplicate_of", "other": "OLD-3" },
            { "issue": "ENG-12", "type": "blocks", "other": "ENG-64" }
        ],
        "links": [{
            "issue": "ENG-12", "link": { "url": "https://github.com/acme/api/pull/7", "title": "Fix" },
            "author": { "user": "ann.o@old.example", "client": "linear" },
            "created_at": "2024-03-02T01:00:00Z"
        }],
        "comments": [{
            "issue": "OLD-3", "version": 2,
            "comment": { "id": "0193a7c2-5b1e-7d3a-9f44-2b6c1e8a7f20", "body": "Seen it too." },
            "author": { "user": "ann.o@old.example", "client": "linear" },
            "created_at": "2024-03-03T00:00:00Z", "updated_at": "2024-03-03T02:00:00Z"
        }],
        "views": [{ "id": "0193a7c2-5b1e-7d3a-9f44-2b6c1e8a7f40", "name": "Shipped",
                    "filter": "team:OLD status:Shipped", "layout": "board" }]
    })
}

async fn import(agent: &Agent, body: Value) -> Result<Value, Problem> {
    agent.request(Method::Post, "/import", body).await
}

async fn exported(agent: &Agent) -> Vec<String> {
    let export = agent.client.open(&topos_api::Import::export()).await;
    let text = export.unwrap().text().await.unwrap();
    text.lines().map(str::to_owned).collect()
}

#[sqlx::test(migrator = "topos_store::MIGRATOR")]
async fn an_issue_keeps_its_key_its_times_and_its_author(owner: PgPool) {
    let server = Server::start(owner).await;
    let admin = server.in_person("acme", "caleb").await;
    let done = import(&admin, from_elsewhere()).await.unwrap();
    assert_eq!(
        done,
        json!({ "created": 11, "unchanged": 0, "left_out": [] })
    );

    let issue = admin.get("/issues/ENG-12").await;
    let is = |field: &str, value: Value| assert_eq!(issue[field], value, "{field}");
    is("id", json!("0193a7c2-5b1e-7d3a-9f44-2b6c1e8a7f10"));
    is("created_at", json!("2024-03-01T09:30:00.123456Z"));
    is("updated_at", json!("2024-03-05T00:00:00Z"));
    is("started_at", json!("2024-03-02T00:00:00Z"));
    is("completed_at", json!("2024-03-04T16:00:00Z"));
    is("assignee", json!("ann.o"));
    is("description_version", json!(4));
    is("rank", json!(7));
    let author = json!({ "user": "ann.o", "agent": false, "client": "linear" });
    is("created_by", author);
    is("sub_issues", json!({ "total": 1, "closed": 0 }));
    is("milestone", json!("Launch"));
    let project = admin.get("/projects/calmer%20logins").await;
    let is = |field: &str, value: Value| assert_eq!(project[field], value, "{field}");
    is("lead", json!("ann.o"));
    is("created_by", issue["created_by"].clone());
    is("created_at", json!("2024-02-01T00:00:00Z"));
    is("updated_at", json!("2024-02-02T00:00:00Z"));
    is("description_version", json!(3));
    is("description", json!("Why."));
    assert_eq!(project["milestones"][1]["name"], "Launch");
    let child = admin.get("/issues/ENG-64").await;
    assert_eq!(child["parent"], "ENG-12");
    assert_eq!(
        (&child["status"], &child["estimate"]),
        (&json!("Later"), &json!(3))
    );
    assert_eq!(
        (&child["duplicate_of"], &child["blocked_by"]),
        (&json!("ENG-12"), &json!(["ENG-12"]))
    );
    assert_eq!(child["updated_at"], "2024-04-01T00:00:00Z");
    let bot = json!({ "user": null, "agent": true, "client": "a bot" });
    assert_eq!(child["created_by"], bot);

    let context = admin.get("/issues/ENG-12/context").await;
    let comment = &context["comments"][0];
    assert_eq!(comment["created_by"]["user"], "ann.o");
    assert_eq!(comment["created_at"], "2024-03-03T00:00:00Z");
    assert_eq!(comment["updated_at"], "2024-03-03T02:00:00Z");
    assert_eq!(context["links"][0]["title"], "Fix");
    assert_eq!(context["links"][0]["created_at"], "2024-03-02T01:00:00Z");

    assert_eq!(admin.get("/issues/old-3").await["key"], "ENG-12");
    assert_eq!(admin.get("/issues/OLD-12").await["key"], "ENG-12");
    assert_eq!(admin.issues(["Next"]).await, ["ENG-71"]);
    let team = admin.get("/teams/ENG").await;
    let statuses = team["statuses"].as_array().unwrap();
    assert_eq!(statuses.len(), 5, "{statuses:?}");

    let ann = admin.get("/users/ann.o").await;
    assert_eq!(
        (&ann["active"], &ann["role"]),
        (&json!(false), &json!("member"))
    );
    let log = admin.get("/changes?after=0&limit=200&issue=ENG-12").await;
    assert_eq!(log["items"][0]["actor"]["user"], "caleb");
    let finished = admin.get("/issues?filter=completed:>-1d").await;
    assert_eq!(finished["items"], json!([]));
}

#[sqlx::test(migrator = "topos_store::MIGRATOR")]
async fn a_merge_keeps_who_wrote_an_imported_text_and_when(owner: PgPool) {
    let server = Server::start(owner).await;
    let admin = server.in_person("acme", "caleb").await;
    import(&admin, from_elsewhere()).await.unwrap();
    let caleb = server.sign_in("caleb@acme.test").await.open("acme");
    let ann = caleb.invite(&server, "ann.o@old.example", "member").await;
    let name = json!({ "username": "okafor" });
    let renamed = ann.request(Method::Patch, "/users/me", name).await;
    renamed.unwrap();
    let text = json!({ "description": "Edited here.", "description_version": 4 });
    admin.patch("/issues/ENG-12", text).await.unwrap();

    let path = "/issues/ENG-12/description-versions/4";
    let before = admin.get(path).await;
    let author = json!({ "user": "okafor", "agent": false, "client": "linear" });
    assert_eq!(before["actor"], author);
    assert_eq!(before["at"], "2024-03-01T09:30:00.123456Z");
    let [stays] = admin.issues(["Stays"]).await;
    let into = json!({ "into": stays });
    admin.post("/issues/ENG-12/merge", into).await;
    // The import gave it the number 3 too, of which the log says nothing.
    for path in [path, "/issues/OLD-3/description-versions/4"] {
        let mut after = admin.get(path).await;
        assert_eq!(after["from_issue"].take(), "ENG-12");
        assert_eq!(after, before);
    }
}

#[sqlx::test(migrator = "topos_store::MIGRATOR")]
async fn what_is_here_is_never_changed(owner: PgPool) {
    let server = Server::start(owner).await;
    let admin = server.in_person("acme", "caleb").await;
    import(&admin, from_elsewhere()).await.unwrap();
    let head = admin.head().await;
    let again = import(&admin, from_elsewhere()).await.unwrap();
    assert_eq!(
        again,
        json!({ "created": 0, "unchanged": 11, "left_out": [] })
    );
    assert_eq!(admin.head().await, head);

    let edit = json!({ "title": "Edited here" });
    let edited = admin.patch("/issues/ENG-12", edit).await.unwrap();
    let mut other = from_elsewhere();
    other["issues"][1]["issue"]["id"] = json!("0193a7c2-5b1e-7d3a-9f44-2b6c1e8a7f12");
    let head = admin.head().await;
    let done = import(&admin, other).await.unwrap();
    assert_eq!(
        done["left_out"],
        json!([
            "ENG-12: it is here and differs",
            "ENG-64: it is here and differs"
        ])
    );
    assert_eq!(admin.head().await, head);
    assert_eq!(admin.get("/issues/ENG-12").await, edited);

    let renamed = json!({ "name": "Calm" });
    admin
        .patch("/projects/Calmer%20logins", renamed)
        .await
        .unwrap();
    let mut other = json!({ "projects": from_elsewhere()["projects"] });
    other["projects"][0]["milestones"][0]["name"] = json!("Alpha");
    let done = import(&admin, other).await.unwrap();
    let left = json!(["project \"Calmer logins\": it is here and differs"]);
    assert_eq!(done["left_out"], left);
    let project = admin.get("/projects/calm").await;
    let names = project["milestones"].as_array().unwrap().iter();
    let names: Vec<_> = names.map(|milestone| milestone["name"].as_str()).collect();
    assert_eq!(names, [Some("Beta"), Some("Launch"), Some("Alpha")]);
    let back = json!({ "name": "Calmer logins" });
    admin.patch("/projects/calm", back).await.unwrap();

    let views = json!({
        "views": [
            { "name": "SHIPPED", "filter": "team:GONE" },
            { "name": "Of a team that is gone", "filter": "team:GONE" }
        ]
    });
    let done = import(&admin, views).await.unwrap();
    let left = json!(["view \"SHIPPED\": it is here and differs"]);
    assert_eq!((&done["created"], &done["left_out"]), (&json!(1), &left));
    let relations = json!({ "relations": [
        { "issue": "ENG-64", "type": "blocks", "other": "ENG-12" },
        { "issue": "ENG-64", "type": "duplicate_of", "other": "ENG-64" },
        { "issue": "ENG-12", "type": "blocks", "other": "ENG-64" }
    ] });
    let head = admin.head().await;
    let done = import(&admin, relations).await.unwrap();
    assert_eq!(
        (&done["created"], &done["unchanged"]),
        (&json!(0), &json!(1))
    );
    let left = done["left_out"].as_array().unwrap();
    assert!(
        left[0]
            .as_str()
            .unwrap()
            .starts_with("ENG-64 blocks ENG-12: That would lead back"),
        "{left:?}"
    );
    assert!(
        left[1]
            .as_str()
            .unwrap()
            .starts_with("ENG-64 duplicate_of ENG-64: "),
        "{left:?}"
    );
    let mut other = from_elsewhere();
    other["comments"][0]["comment"]["body"] = json!("Another text.");
    other["links"][0]["link"]["title"] = json!("Another title");
    let done = import(&admin, other).await.unwrap();
    // Includes the earlier project edit even though its name was restored.
    assert_eq!(done["left_out"].as_array().unwrap().len(), 3, "{done}");
    assert_eq!(admin.head().await, head);

    let clash = json!({ "teams": [{ "key": "ENG", "name": "x", "statuses": [
        { "name": "shipped", "category": "canceled" }] }] });
    let problem = import(&admin, clash).await.unwrap_err();
    assert_eq!(problem.reason, Some(Reason::NameTaken));
    let taken = json!({ "teams": [{ "key": "NEW", "former_keys": ["OLD"], "name": "x" }] });
    let problem = import(&admin, taken).await.unwrap_err();
    assert_eq!(problem.reason, Some(Reason::NameTaken));
    let mut taken = from_elsewhere();
    taken["issues"].as_array_mut().unwrap().remove(1);
    let new = &mut taken["issues"][0];
    new["issue"]["id"] = json!("0193a7c2-5b1e-7d3a-9f44-2b6c1e8a7f13");
    new["number"] = json!(80);
    let problem = import(&admin, taken).await.unwrap_err();
    assert_eq!(problem.existing.as_deref(), Some("ENG-3"));
    assert_eq!(admin.head().await, head);
}

#[sqlx::test(migrator = "topos_store::MIGRATOR")]
async fn only_an_admin_in_person_passes(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.workspace("agents", "caleb").await;
    let admin = server.in_person("members", "caleb").await;
    let caleb = server.sign_in("caleb@members.test").await.open("members");
    let ann = caleb.invite(&server, "ann@members.test", "member").await;
    let sent = ann.request(Method::Post, "/import", from_elsewhere()).await;
    assert_eq!(sent.unwrap_err().status, 403);
    let member = ann.token("by hand", "person").await;
    let own_agent = caleb.token("claude-code", "agent").await;
    assert_eq!(
        import(&own_agent, from_elsewhere())
            .await
            .unwrap_err()
            .status,
        403
    );
    for caller in [agent, member] {
        let head = caller.head().await;
        let problem = import(&caller, from_elsewhere()).await.unwrap_err();
        assert_eq!(problem.status, 403);
        assert_eq!(caller.head().await, head);
        caller
            .post("/teams", json!({ "key": "ENG", "name": "Eng" }))
            .await;
        for (field, value) in [
            ("key", json!("ENG-900")),
            ("number", json!(900)),
            ("created_at", json!("2020-01-01T00:00:00Z")),
            ("completed_at", json!("2020-01-01T00:00:00Z")),
            ("created_by", json!({ "user": "ann" })),
            ("author", json!({ "user": "ann" })),
        ] {
            let mut forged = json!({ "team": "ENG", "title": "Forged" });
            forged[field] = value;
            let problem = caller.request(Method::Post, "/issues", forged).await;
            assert_eq!(problem.unwrap_err().errors[0].field, field);
        }
    }

    let labels = json!({ "labels": [{ "name": "by session" }] });
    caleb.post("/import", labels).await;
    import(&admin, json!({ "users": from_elsewhere()["users"] }))
        .await
        .unwrap();
    let before = admin.get("/users/ann.o").await;
    let there = caleb.invite(&server, "ann.o@old.example", "member").await;
    let after = there.get("/users/me").await;
    assert_eq!(
        (&before["id"], &before["active"]),
        (&after["id"], &json!(false))
    );
    assert_eq!(
        (&after["username"], &after["active"]),
        (&json!("ann.o"), &json!(true))
    );
}

#[sqlx::test(migrator = "topos_store::MIGRATOR")]
async fn an_import_that_cannot_be_true_is_refused_whole(owner: PgPool) {
    let server = Server::start(owner).await;
    let admin = server.in_person("acme", "caleb").await;
    let head = admin.head().await;
    let time = json!("2024-04-01T00:00:00Z");
    let unknown = FieldCode::UnknownReference;
    for (place, value, code) in [
        ("0/completed_at", Value::Null, FieldCode::Required),
        ("1/started_at", time, FieldCode::InvalidValue),
        ("0/issue/parent", json!("ENG-64"), unknown),
        ("1/issue/parent", json!("ENG-64"), unknown),
        ("1/number", json!(12), FieldCode::InvalidValue),
        ("1/number", json!(0), FieldCode::InvalidValue),
        ("0/author/user", json!("nobody"), unknown),
        ("0/former_keys", json!(["GONE-1"]), unknown),
        ("0/issue/blocks", json!(["ENG-64"]), FieldCode::InvalidValue),
    ] {
        let mut body = from_elsewhere();
        let (above, name) = place.rsplit_once('/').unwrap();
        body["issues"][1]["issue"]["parent"] = json!("ENG-12");
        let object = body["issues"].pointer_mut(&format!("/{above}")).unwrap();
        if value.is_null() {
            object.as_object_mut().unwrap().remove(name);
        } else {
            object[name] = value;
        }
        let problem = import(&admin, body).await.unwrap_err();
        assert_eq!(problem.errors.len(), 1, "{place}: {problem}");
        let error = &problem.errors[0];
        let (issue, field) = place.split_once('/').unwrap();
        let field = format!("issues[{issue}].{}", field.replace('/', "."));
        assert!(error.field.starts_with(&field), "{place}: {}", error.field);
        assert_eq!(error.code, code, "{place}");
    }
    let mut body = from_elsewhere();
    body["issues"][0]["issue"]
        .as_object_mut()
        .unwrap()
        .remove("id");
    let problem = import(&admin, body).await.unwrap_err();
    assert_eq!(problem.errors[0].field, "issues[0].issue.id");
    let mut body = from_elsewhere();
    body["relations"][1]["other"] = json!("ENG-65");
    body["links"][0]["issue"] = json!("ENG-65");
    body["comments"][0]["author"]["user"] = json!("nobody");
    for (list, field) in [
        ("relations", "relations[1].other"),
        ("links", "links[0].issue"),
        ("comments", "comments[0].author.user"),
    ] {
        let problem = import(&admin, body.clone()).await.unwrap_err();
        assert_eq!(
            (problem.errors[0].field.as_str(), problem.errors.len()),
            (field, 1)
        );
        body[list] = json!([]);
    }
    assert_eq!(admin.head().await, head);
}

async fn import_lines(agent: &Agent, lines: &[String]) {
    let parsed = lines.iter().map(|line| serde_json::from_str(line).unwrap());
    // Import relations after all referenced issues exist.
    let (last, mut left): (Vec<Value>, Vec<_>) =
        parsed.partition(|line: &Value| line.get("relations").is_some());
    while !left.is_empty() {
        let before = left.len();
        let mut again = Vec::new();
        for line in left {
            if let Err(problem) = import(agent, line.clone()).await {
                let code = problem.errors[0].code;
                assert_eq!(code, FieldCode::UnknownReference, "{problem}");
                again.push(line);
            }
        }
        assert!(again.len() < before, "{again:?}");
        left = again;
    }
    for line in last {
        import(agent, line).await.unwrap();
    }
}

#[sqlx::test(migrator = "topos_store::MIGRATOR")]
async fn an_export_makes_an_equal_workspace(owner: PgPool) {
    let server = Server::start(owner).await;
    let from = server.in_person("from", "caleb").await;
    for key in ["ENG", "OPS"] {
        from.post("/teams", json!({ "key": key, "name": key }))
            .await;
    }
    write_at_random(&from, 7, 600).await;
    // The writers may have restored each issue that they trashed.
    let some = from.get("/issues?limit=1").await["items"][0].take();
    let some = format!("/issues/{}", some["key"].as_str().unwrap());
    from.delete(&some).await.unwrap();
    let other = from_elsewhere().to_string().replace("ENG", "FAR");
    let other = serde_json::from_str(&other).unwrap();
    import(&from, other).await.unwrap();
    let key = json!({ "key": "NEW" });
    from.patch("/teams/ENG", key).await.unwrap();
    let lines = exported(&from).await;
    for part in [
        "trashed_at",
        "estimate",
        "former_keys",
        "comments",
        "links",
        "milestones",
        "cycles",
        "views",
    ] {
        assert!(lines.iter().any(|line| line.contains(part)), "{part}");
    }

    let to = server.in_person("empty", "ann").await;
    import_lines(&to, &lines).await;
    let again = exported(&to).await;
    let missing: Vec<_> = lines.iter().filter(|line| !again.contains(line)).collect();
    assert!(missing.is_empty(), "{missing:#?}\n{again:#?}");
    // +1 for the destination workspace's initial admin.
    assert_eq!(again.len(), lines.len() + 1);
    assert_eq!(to.get("/issues/OLD-3").await["key"], "FAR-12");

    let head = to.head().await;
    import_lines(&to, &lines).await;
    assert_eq!(to.head().await, head);
}
