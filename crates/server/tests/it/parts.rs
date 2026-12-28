use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::{Method, ProblemType};

use crate::inbox::{World, waited};
use crate::world::{Agent, Server};

async fn relate(agent: &Agent, path: &str) -> Result<Value, topos_api::Problem> {
    let [issue, how, other] = path.split(' ').collect::<Vec<_>>()[..] else {
        panic!("{path}: not `issue how other`");
    };
    let path = format!("/issues/{issue}/relations/{how}/{other}");
    agent.put(&path, Value::Null).await
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_relation_shows_on_both_issues(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["a", "b", "c"]).await;
    let [before, other] = [
        agent.get("/issues/ENG-1").await,
        agent.get("/issues/ENG-2").await,
    ];
    let head = agent.head().await;
    let one = relate(&agent, "ENG-1 blocked_by eng-2").await.unwrap();
    assert_eq!(one["blockedBy"], json!(["ENG-2"]));
    let two = agent.get("/issues/ENG-2").await;
    assert_eq!(two["blocks"], json!(["ENG-1"]));
    assert!(one["updatedAt"].as_str() > before["updatedAt"].as_str());
    assert!(two["updatedAt"].as_str() > other["updatedAt"].as_str());
    for (issue, field, to) in [
        ("ENG-1", "blockedBy", "ENG-2"),
        ("ENG-2", "blocks", "ENG-1"),
    ] {
        let log = agent
            .get(&format!("/changes?after={head}&issue={issue}"))
            .await;
        let expected = json!([{ field: { "from": [], "to": [to] } }]);
        assert_eq!(json!([log["items"][0]["changed"]]), expected);
        assert_eq!(log["items"].as_array().unwrap().len(), 1);
    }

    let head = agent.head().await;
    assert_eq!(relate(&agent, "ENG-2 blocks ENG-1").await.unwrap(), two);
    relate(&agent, "ENG-3 related ENG-1").await.unwrap();
    relate(&agent, "ENG-1 related ENG-3").await.unwrap();
    assert_eq!(agent.head().await, head + 2);
    let gone = agent.delete("/issues/ENG-1/relations/related/ENG-3").await;
    assert_eq!(gone.unwrap()["related"], json!([]));
    assert_eq!(agent.get("/issues/ENG-3").await["related"], json!([]));

    let problem = relate(&agent, "ENG-1 hates ENG-2").await.unwrap_err();
    assert_eq!((problem.status, problem.candidates.len()), (404, 5));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn no_chain_of_relations_returns_to_its_start(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["a", "b", "c", "d"]).await;
    for how in ["blocks", "duplicate_of"] {
        relate(&agent, &format!("ENG-1 {how} ENG-2")).await.unwrap();
        relate(&agent, &format!("ENG-2 {how} ENG-3")).await.unwrap();
        let back = format!("ENG-3 {how} ENG-1");
        let problem = relate(&agent, &back).await.unwrap_err();
        assert_eq!(problem.r#type, ProblemType::Cycle);
        assert_eq!(problem.path, ["ENG-3", "ENG-1", "ENG-2", "ENG-3"]);
    }
    for how in ["blocks", "duplicated_by", "related"] {
        let itself = format!("ENG-4 {how} ENG-4");
        let problem = relate(&agent, &itself).await.unwrap_err();
        assert_eq!(problem.r#type, ProblemType::Cycle, "{how}");
        assert_eq!(problem.path, ["ENG-4", "ENG-4"]);
    }
    let new = json!({ "team": "ENG", "title": "e", "blocks": ["ENG-1"], "blockedBy": ["ENG-3"] });
    let refused = agent.request(topos_api::Method::Post, "/issues", new).await;
    assert_eq!(refused.unwrap_err().r#type, ProblemType::Cycle);
    let new = json!({ "team": "ENG", "title": "e", "blocks": ["ENG-1", "ENG-4"] });
    assert_eq!(agent.post("/issues", new).await["key"], "ENG-5");
    let four = agent.get("/issues/ENG-4").await;
    assert_eq!(four["blockedBy"], json!(["ENG-5"]));

    agent.issues(["x", "y"]).await;
    let (one, two) = tokio::join!(
        relate(&agent, "ENG-6 blocks ENG-7"),
        relate(&agent, "ENG-7 blocks ENG-6")
    );
    assert_eq!(u8::from(one.is_ok()) + u8::from(two.is_ok()), 1);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_duplicate_is_closed_in_the_same_write(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["a", "b", "c"]).await;
    let head = agent.head().await;
    let one = relate(&agent, "ENG-1 duplicate_of ENG-2").await.unwrap();
    assert_eq!(
        (&one["duplicateOf"], &one["status"]),
        (&json!("ENG-2"), &json!("Canceled"))
    );
    assert!(one["canceledAt"].is_string());
    assert_eq!(agent.head().await, head + 2);
    let problem = relate(&agent, "ENG-3 duplicated_by ENG-1")
        .await
        .unwrap_err();
    assert_eq!(problem.r#type, ProblemType::AlreadyDuplicate);
    assert_eq!(problem.existing.as_deref(), Some("ENG-2"));

    let done = json!({ "status": "Done" });
    agent.patch("/issues/ENG-3", done).await.unwrap();
    relate(&agent, "ENG-2 duplicated_by ENG-3").await.unwrap();
    let three = agent.get("/issues/ENG-3").await;
    assert_eq!(three["status"], "Done");
    let path = "/issues/ENG-1/relations/duplicate_of/ENG-2";
    let one = agent.delete(path).await.unwrap();
    assert_eq!(
        (&one["duplicateOf"], &one["status"]),
        (&Value::Null, &json!("Canceled"))
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_label_leaves_every_issue_when_it_goes(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    for name in ["Zeta", "alpha"] {
        agent.post("/labels", json!({ "name": name })).await;
    }
    let new = json!({ "team": "ENG", "title": "a", "labels": ["zeta", "alpha", "Zeta"] });
    let one = agent.post("/issues", new).await;
    assert_eq!(one["labels"], json!(["alpha", "Zeta"]));
    let wrong = json!({ "addLabels": ["alpha", "alphas"] });
    let problem = agent.patch("/issues/ENG-1", wrong).await.unwrap_err();
    assert_eq!(problem.violations[0].field, "addLabels[1]");
    assert_eq!(problem.violations[0].candidates[0], "alpha");

    let head = agent.head().await;
    agent.delete("/labels/zeta").await.unwrap();
    let log = agent
        .get(&format!("/changes?after={head}&issue=ENG-1"))
        .await;
    let change = json!({ "labels": { "from": ["alpha", "Zeta"], "to": ["alpha"] } });
    assert_eq!(log["items"][0]["changed"], change);
    let same = json!({ "labels": ["ALPHA"], "removeLabels": [] });
    let now = agent.patch("/issues/ENG-1", same).await.unwrap();
    assert_eq!(now["updatedAt"], one["updatedAt"]);
    assert_eq!(agent.head().await, head + 2);
}

/// Path of the link of an issue that has this URL.
pub async fn link_to(agent: &Agent, issue: &str, url: &str) -> Option<String> {
    let path = format!("/issues/{issue}/links");
    let links = agent.request(Method::Get, &path, Value::Null).await.ok()?;
    let mut links = links["items"].as_array().unwrap().iter();
    let link = links.find(|link| link["url"] == url)?;
    Some(format!("/links/{}", link["id"].as_str().unwrap()))
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_has_one_link_for_each_url(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["a"]).await;
    let links = "/issues/ENG-1/links";
    let created = agent.updated("ENG-1").await;
    let put = |url: &str, title: Option<Value>| {
        let mut link = json!({ "url": url });
        if let Some(title) = title {
            link["title"] = title;
        }
        agent.request(Method::Post, links, link)
    };
    let first = put("HTTPS://GitHub.com:443/acme/api/../api/pull/7", None);
    let first = first.await.unwrap();
    assert_eq!(first["url"], "https://github.com/acme/api/pull/7");
    let url = "https://github.com/acme/api/pull/7";
    let titled = put(url, Some(json!("Fix it"))).await.unwrap();
    assert_eq!(
        (&titled["id"], &titled["title"]),
        (&first["id"], &json!("Fix it"))
    );
    assert_eq!(put(url, None).await.unwrap()["title"], "Fix it");
    let bare = put(url, Some(Value::Null)).await.unwrap();
    assert_eq!(bare["title"], Value::Null);
    assert!(agent.updated("ENG-1").await > created);

    for wrong in [
        "javascript:alert(1)",
        "data:text/html,x",
        "file:///etc/passwd",
        "github.com/acme",
        "https://",
        &format!("https://example.com/{}", "é".repeat(400)),
    ] {
        let problem = put(wrong, None).await.unwrap_err();
        assert_eq!(problem.violations[0].field, "url", "{wrong}");
    }
    let link = format!("/links/{}", first["id"].as_str().unwrap());
    assert_eq!(agent.get(&link).await, bare);
    agent.delete(&link).await.unwrap();
    let gone = agent.delete(&link).await.unwrap_err();
    assert_eq!(gone.r#type, ProblemType::NotFound);
    assert_eq!(agent.get(links).await["items"], json!([]));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_comment_belongs_to_its_author(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let caleb = server.sign_in("caleb@acme.test").await.open("acme");
    let ann = caleb.invite(&server, "ann@example.com", "member").await;
    let anns_agent = ann.token("agent", "agent").await;
    let ann = ann.token("script", "person").await;
    let caleb = caleb.token("script", "person").await;
    agent.issues(["a"]).await;
    let comments = "/issues/ENG-1/comments";
    let text = "Tried `x`.\n\n  It *failed*.\n";
    let created = ann.updated("ENG-1").await;
    let comment = ann.post(comments, json!({ "body": text })).await;
    assert_eq!(comment["body"], text);
    let path = format!("/comments/{}", comment["id"].as_str().unwrap());
    let commented = ann.updated("ENG-1").await;
    assert!(commented > created, "a comment moves the time of its issue");

    let edited = json!({ "body": "It failed twice.", "expect": { "version": 1 } });
    let edited = anns_agent.patch(&path, edited).await.unwrap();
    assert_eq!(
        (&edited["version"], &edited["createdAt"]),
        (&json!(2), &comment["createdAt"])
    );
    assert!(ann.updated("ENG-1").await > commented);
    for other in [&agent, &caleb] {
        let problem = other.patch(&path, json!({ "body": "No." })).await;
        assert_eq!(problem.unwrap_err().r#type, ProblemType::Forbidden);
    }
    assert!(edited["updatedAt"].as_str() > comment["updatedAt"].as_str());
    assert_eq!(agent.get(&path).await["body"], "It failed twice.");

    let problem = agent.delete(&path).await.unwrap_err();
    assert_eq!(problem.r#type, ProblemType::Forbidden);
    caleb.delete(&path).await.unwrap();
    let restore = format!("{path}/restore");
    for (method, path) in [(Method::Delete, &path), (Method::Post, &restore)] {
        let refused = agent.request(method, path, Value::Null).await;
        assert_eq!(refused.unwrap_err().r#type, ProblemType::Forbidden);
    }
    let log = agent.get("/changes?after=0&limit=200&issue=ENG-1").await;
    let ops: Vec<_> = log["items"].as_array().unwrap().iter().skip(1).collect();
    assert_eq!(ops.len(), 3);
    assert_eq!(
        ops[1]["changed"],
        json!({ "version": { "from": 1, "to": 2 } })
    );
    assert!(!log.to_string().contains("failed"), "the log has the text");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_agent_signs_its_edit_of_a_comment_and_the_old_text_stays(owner: PgPool) {
    let World {
        server: _server,
        caleb,
        agent,
        ..
    } = World::new(owner).await;
    let new = json!({ "team": "ENG", "title": "One" });
    caleb.post("/issues", new).await;
    let comments = "/issues/ENG-1/comments";
    let mine = caleb.post(comments, json!({ "body": "My words" })).await;
    assert_eq!(mine["editedBy"], Value::Null);
    let path = format!("/comments/{}", mine["id"].as_str().unwrap());
    let head = agent.head().await;
    let edited = agent
        .patch(&path, json!({ "body": "Its words" }))
        .await
        .unwrap();
    let person = json!({ "user": "caleb", "agent": false, "client": "web" });
    let program = json!({ "user": "caleb", "agent": true, "client": "claude-code" });
    assert_eq!(edited["createdBy"], person);
    assert_eq!(edited["editedBy"], program);
    assert_eq!(agent.get(&path).await, edited);
    assert_eq!(agent.get(comments).await["items"], json!([edited]));
    let log = agent.changes_after(head).await;
    let [row] = &log["items"].as_array().unwrap()[..] else {
        panic!("{log}");
    };
    assert_eq!((&row["op"], &row["actor"]), (&json!("update"), &program));
    assert_eq!(row["at"], edited["updatedAt"]);
    let told = caleb.get("/notifications").await["items"][0].take();
    assert_eq!(
        (&told["comment"], &told["text"]),
        (&mine["id"], &json!("Its words"))
    );
    assert_eq!(waited(&caleb).await, ["changed ENG-1"]);

    let versions = format!("{path}/versions");
    let kept = json!({ "version": 1, "actor": person, "at": mine["createdAt"] });
    assert_eq!(agent.get(&versions).await["items"], json!([kept]));
    let old = agent.get(&format!("{versions}/1")).await;
    assert_eq!(old["body"], "My words");
    let present = format!("{versions}/2");
    let none = agent.request(Method::Get, &present, Value::Null).await;
    assert_eq!(none.unwrap_err().candidates, ["1"]);

    let back = caleb.request(Method::Patch, &path, json!({ "body": old["body"] }));
    let back = back.await.unwrap();
    assert_eq!(
        (&back["body"], &back["editedBy"]),
        (&json!("My words"), &person)
    );
    let list = agent.get(&versions).await;
    assert_eq!(list["items"][0]["actor"], program);
    assert_eq!(waited(&caleb).await, [""; 0], "his own edit is no news");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_deleted_comment_is_read_and_put_back(owner: PgPool) {
    let World {
        server: _server,
        caleb,
        agent,
        ..
    } = World::new(owner).await;
    let new = json!({ "team": "ENG", "title": "One" });
    caleb.post("/issues", new).await;
    let comments = "/issues/ENG-1/comments";
    let mine = caleb
        .post(comments, json!({ "body": "A tachometer" }))
        .await;
    let path = format!("/comments/{}", mine["id"].as_str().unwrap());
    let (head, before) = (agent.head().await, agent.updated("ENG-1").await);
    let found = async || {
        let found = agent.get("/search?query=tachometer").await;
        found["items"].as_array().unwrap().len()
    };
    assert_eq!(found().await, 1);

    agent.delete(&path).await.unwrap();
    assert!(agent.updated("ENG-1").await > before);
    let trashed = agent.get(&path).await;
    assert_eq!(trashed["body"], "A tachometer");
    assert!(trashed["trashedAt"].is_string());
    let end = agent.head().await;
    agent.delete(&path).await.unwrap();
    assert_eq!(agent.get(&path).await, trashed, "the 30 days go on");
    assert_eq!(agent.head().await, end);
    let context = agent.get("/issues/ENG-1/context").await;
    assert_eq!(context["comments"], json!([]));
    assert_eq!(agent.get(comments).await["items"], json!([]));
    assert_eq!(found().await, 0);
    let told = caleb.get("/notifications").await["items"][0].take();
    assert_eq!(told["text"], "A tachometer");
    assert_eq!(waited(&caleb).await, ["trashed ENG-1"]);
    let refused = agent
        .patch(&path, json!({ "body": "x" }))
        .await
        .unwrap_err();
    assert_eq!(refused.r#type, ProblemType::InTrash);
    assert!(
        refused.detail.contains(&format!("{path}/restore")),
        "{refused}"
    );

    let restore = format!("{path}/restore");
    let trash = |method, path: &'static str| caleb.request(method, path, Value::Null);
    trash(Method::Delete, "/issues/ENG-1").await.unwrap();
    let refused = agent.request(Method::Post, &restore, Value::Null).await;
    assert_eq!(refused.unwrap_err().existing.as_deref(), Some("ENG-1"));
    trash(Method::Post, "/issues/ENG-1/restore").await.unwrap();
    for _ in 0..2 {
        assert_eq!(agent.post(&restore, Value::Null).await, mine);
    }
    assert_eq!(agent.get(comments).await["items"], json!([mine]));
    assert_eq!(found().await, 1);
    let log = agent.changes_after(head).await;
    let rows = log["items"].as_array().unwrap().iter();
    let ops: Vec<_> = rows
        .filter(|row| row["object"] == "comment")
        .map(|row| (row["op"].as_str().unwrap(), &row["actor"]["client"]))
        .collect();
    let agent = &json!("claude-code");
    assert_eq!(ops, [("trash", agent), ("restore", agent)]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn one_call_reads_the_issue_and_what_is_around_it(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["Parent", "Blocker", "Asked"]).await;
    let edit = json!({ "parent": "ENG-1", "description": "Text" });
    agent.patch("/issues/ENG-3", edit).await.unwrap();
    let child = json!({ "team": "ENG", "title": "Child", "parent": "ENG-3", "blocks": ["ENG-3"] });
    agent.post("/issues", child).await;
    relate(&agent, "ENG-2 blocks ENG-3").await.unwrap();
    let link = json!({ "url": "https://github.com/acme/api/pull/7" });
    agent.post("/issues/ENG-3/links", link).await;
    for n in 0..203 {
        let body = json!({ "body": format!("{n}") });
        agent.post("/issues/ENG-3/comments", body).await;
    }

    let context = agent.get("/issues/ENG-3/context").await;
    let issue = agent.get("/issues/ENG-3").await;
    for (field, value) in issue.as_object().unwrap() {
        assert_eq!(&context[field], value, "{field}");
    }
    let around = context["issues"].as_array().unwrap().iter();
    let around: Vec<_> = around
        .map(|near| ["type", "key", "title", "status"].map(|f| near[f].as_str().unwrap()))
        .collect();
    assert_eq!(
        around,
        [
            ["parent", "ENG-1", "Parent", "Backlog"],
            ["blocked_by", "ENG-2", "Blocker", "Backlog"],
            ["blocked_by", "ENG-4", "Child", "Backlog"],
            ["sub_issue", "ENG-4", "Child", "Backlog"],
        ]
    );
    assert_eq!(context["links"].as_array().unwrap().len(), 1);
    let bodies = |comments: &Value| -> Vec<_> {
        let comments = comments.as_array().unwrap().iter();
        comments
            .map(|c| c["body"].as_str().unwrap().to_owned())
            .collect()
    };
    let mut all = bodies(&context["comments"]);
    let cursor = context["nextCursor"].as_str().unwrap();
    let rest = agent
        .get(&format!("/issues/ENG-3/comments?cursor={cursor}"))
        .await;
    all.extend(bodies(&rest["items"]));
    assert_eq!(rest["nextCursor"], Value::Null);
    let expected: Vec<_> = (0..203).map(|n| n.to_string()).collect();
    assert_eq!(all, expected);
    let few = agent.get("/issues/ENG-3/context?fields=key,links").await;
    assert_eq!(few.as_object().unwrap().len(), 2);
}
