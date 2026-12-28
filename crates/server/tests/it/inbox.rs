use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::Method;

use crate::github::{GitHub, Pull};
use crate::world::{Agent, Browser, Server};

pub struct World {
    pub server: Server,
    pub caleb: Browser,
    pub ann: Browser,
    pub ben: Browser,
    pub agent: Agent,
}

impl World {
    pub async fn new(owner: PgPool) -> Self {
        let server = Server::start(owner).await;
        server.acme().await;
        let caleb = server.sign_in("caleb@acme.test").await.open("acme");
        let ann = caleb.invite(&server, "ann@example.com", "member").await;
        let ben = caleb.invite(&server, "ben@example.com", "member").await;
        let agent = caleb.token("claude-code", "agent").await;
        Self {
            server,
            caleb,
            ann,
            ben,
            agent,
        }
    }
}

async fn waits(person: &Browser) -> Vec<String> {
    let page = person.get("/notifications").await;
    let told = page["items"].as_array().unwrap().iter();
    let line = |told: &Value| {
        let text = |field: &str| told[field].as_str().unwrap();
        format!("{} {}", text("reason"), text("issue"))
    };
    told.filter(|told| told["readAt"].is_null())
        .map(line)
        .collect()
}

pub async fn waited(person: &Browser) -> Vec<String> {
    let lines = waits(person).await;
    let left = change(person, "/notifications", json!({ "read": true }));
    assert_eq!(left.await, json!({ "unread": 0 }));
    lines
}

pub async fn change(person: &Browser, path: &str, body: Value) -> Value {
    person.request(Method::Patch, path, body).await.unwrap()
}

pub async fn mark_what_is_read(person: &Browser, number: u32) {
    let send =
        |method, path: String, body| async move { person.request(method, &path, body).await };
    for issue in 1..6 {
        let issue = format!("/issues/ENG-{issue}");
        let Ok(now) = send(Method::Get, issue.clone(), Value::Null).await else {
            continue;
        };
        let mark = json!({ "version": now["descriptionVersion"], "title": now["title"] });
        let _ = send(Method::Put, format!("{issue}/read-mark"), mark).await;
        if number.is_multiple_of(2) {
            let _ = send(Method::Delete, format!("{issue}/read-mark"), Value::Null).await;
        }
        let _ = send(Method::Put, format!("{issue}/subscription"), Value::Null).await;
        let read = json!({ "read": !number.is_multiple_of(3) });
        let read = send(Method::Patch, "/notifications".to_owned(), read).await;
        read.unwrap();
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_inbox_gives_only_what_is_unread_or_read_when_asked(owner: PgPool) {
    let World {
        server: _server,
        caleb,
        agent,
        ..
    } = World::new(owner).await;
    agent.issues(["One", "Two"]).await;
    for issue in ["ENG-1", "ENG-2"] {
        let assign = json!({ "assignee": "me" });
        let path = format!("/issues/{issue}");
        agent.patch(&path, assign).await.unwrap();
    }
    let read = json!({ "read": true, "issues": ["ENG-1"] });
    change(&caleb, "/notifications", read).await;
    for (query, expected) in [
        ("", &["ENG-2", "ENG-1"][..]),
        ("?unread=true", &["ENG-2"]),
        ("?unread=false", &["ENG-1"]),
    ] {
        let page = caleb.get(&format!("/notifications{query}")).await;
        let items = page["items"].as_array().unwrap().iter();
        let issues: Vec<_> = items.map(|told| told["issue"].as_str().unwrap()).collect();
        assert_eq!(issues, expected, "{query}");
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_agent_tells_its_own_person_once_and_a_person_not_themselves(owner: PgPool) {
    let World {
        server: _server,
        caleb,
        ann,
        agent,
        ..
    } = World::new(owner).await;
    agent.issues(["Login fails", "Two"]).await;
    assert_eq!(waits(&caleb).await, [""; 0], "it is not about him");

    let all = json!({ "assignee": "me", "status": "In Review", "description": "@caleb look",
                      "descriptionVersion": 1 });
    agent.patch("/issues/ENG-1", all).await.unwrap();
    assert_eq!(waited(&caleb).await, ["mentioned ENG-1"]);
    let again = json!({ "assignee": "caleb", "status": "In Review", "title": "Login" });
    agent.patch("/issues/ENG-1", again).await.unwrap();
    let text = json!({ "description": "@caleb look here", "descriptionVersion": 2 });
    agent.patch("/issues/ENG-1", text).await.unwrap();
    assert_eq!(waited(&caleb).await, [""; 0]);

    let assign = json!({ "assignee": "me" });
    agent.patch("/issues/ENG-2", assign).await.unwrap();
    let review = json!({ "status": "In Review" });
    agent.patch("/issues/ENG-2", review).await.unwrap();
    let ask = json!({ "body": "Which one, @Caleb? Not `@ann` or a@ben." });
    let comment = agent.post("/issues/ENG-2/comments", ask).await;
    assert_eq!(comment["mentions"], json!(["caleb"]));
    let told = caleb.get("/notifications").await;
    let first = &told["items"][0];
    assert_eq!(first["comment"], comment["id"]);
    assert_eq!(first["text"], "Which one, @Caleb? Not @ann or a@ben.");
    assert_eq!(first["title"], "Two");
    assert_eq!(first["url"], "https://topos.test/acme/issue/ENG-2");
    assert_eq!(first["actor"]["client"], "claude-code");
    let three = ["mentioned ENG-2", "review ENG-2", "assigned ENG-2"];
    assert_eq!(waited(&caleb).await, three);
    agent
        .post("/issues/ENG-2/comments", json!({ "body": "Done." }))
        .await;
    assert_eq!(waited(&caleb).await, [""; 0]);

    let new = json!({ "team": "ENG", "title": "Mine", "assignee": "me", "status": "In Review",
                      "description": "@caleb and @ann" });
    caleb.post("/issues", new).await;
    caleb
        .post("/issues/ENG-3/comments", json!({ "body": "@caleb" }))
        .await;
    assert_eq!(waited(&caleb).await, [""; 0]);
    let theirs = ["commented ENG-3", "mentioned ENG-3"];
    assert_eq!(waited(&ann).await, theirs, "a mention makes her follow");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_agent_takes_an_issue_and_its_person_hears_of_the_review(owner: PgPool) {
    let World {
        server,
        caleb,
        ann,
        agent,
        ..
    } = World::new(owner).await;
    let github = GitHub::connect(&server, &caleb).await;
    for title in ["Taken", "Left"] {
        ann.post("/issues", json!({ "team": "ENG", "title": title }))
            .await;
    }
    let take = json!({ "status": "In Progress", "expect": { "status": "Backlog" } });
    let taken = agent.patch("/issues/ENG-1", take.clone()).await.unwrap();
    assert_eq!(taken["assignee"], Value::Null);
    let late = agent
        .patch("/issues/ENG-1", take.clone())
        .await
        .unwrap_err();
    assert_eq!(late.r#type, topos_api::ProblemType::ValueChanged);
    assert_eq!(waited(&caleb).await, [""; 0]);
    assert_eq!(waited(&ann).await, [""; 0]);
    let mine = agent.get("/issues?filter=assignee:me").await;
    assert_eq!(mine["items"], json!([]), "it waits for nobody");
    let followers = async |issue: &str| {
        let context = agent.get(&format!("/issues/{issue}/context")).await;
        context["followers"].clone()
    };
    assert_eq!(followers("ENG-1").await, json!(["ann", "caleb"]));
    github.tell(&Pull::new(7, "ENG-1: Do it", "do-it")).await;
    assert_eq!(waited(&caleb).await, ["review ENG-1"]);

    let leave = caleb.request(Method::Delete, "/issues/ENG-2/subscription", Value::Null);
    leave.await.unwrap();
    agent.patch("/issues/ENG-2", take).await.unwrap();
    assert_eq!(followers("ENG-2").await, json!(["ann"]));
    let hand_over = json!({ "assignee": "caleb" });
    agent.patch("/issues/ENG-2", hand_over).await.unwrap();
    assert_eq!(waited(&caleb).await, ["assigned ENG-2"]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_pull_request_tells_those_who_follow_its_issue(owner: PgPool) {
    let World {
        server, caleb, ann, ..
    } = World::new(owner).await;
    let github = GitHub::connect(&server, &caleb).await;
    let new = json!({ "team": "ENG", "title": "Login", "assignee": "caleb" });
    ann.post("/issues", new).await;
    assert_eq!(waited(&caleb).await, ["assigned ENG-1"]);
    let mut pull = Pull::new(7, "Keep the token", "caleb/eng-1-keep-the-token");
    github.tell(pull.is("draft")).await;
    github.tell(pull.is("open")).await;
    for person in [&ann, &caleb] {
        let told = person.get("/notifications").await["items"][0].take();
        assert_eq!(told["actor"]["client"], "GitHub Codertocat/Hello-World#7");
        assert_eq!(waited(person).await, ["review ENG-1"]);
    }
    github.tell(pull.is("merged")).await;
    for person in [&ann, &caleb] {
        assert_eq!(waited(person).await, ["closed ENG-1"]);
    }

    let new = json!({ "team": "ENG", "title": "Two" });
    caleb.post("/issues", new).await;
    let status = "/teams/ENG/statuses/In%20Review";
    change(&caleb, status, json!({ "review": false })).await;
    let mut pull = Pull::new(8, "Two", "caleb/eng-2-two");
    github.tell(pull.is("open")).await;
    let two = caleb.get("/issues/ENG-2").await;
    assert_eq!(two["status"], "In Progress");
    assert_eq!(waited(&caleb).await, [""; 0]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn those_who_follow_an_issue_hear_of_its_comments_and_its_end(owner: PgPool) {
    let World {
        server: _server,
        caleb,
        ann,
        ben,
        ..
    } = World::new(owner).await;
    let new = json!({ "team": "ENG", "title": "One", "assignee": "ben" });
    ann.post("/issues", new).await;
    assert_eq!(waited(&ben).await, ["assigned ENG-1"]);
    let followers = async || caleb.get("/issues/ENG-1/context").await["followers"].take();
    assert_eq!(followers().await, json!(["ann", "ben"]));

    let comment =
        |text: &'static str| caleb.post("/issues/ENG-1/comments", json!({ "body": text }));
    let made = comment("Hello").await;
    for person in [&ann, &ben] {
        assert_eq!(waited(person).await, ["commented ENG-1"]);
    }
    let path = format!("/comments/{}", made["id"].as_str().unwrap());
    change(&caleb, &path, json!({ "body": "Hello @ben" })).await;
    assert_eq!(waited(&ann).await, [""; 0]);
    assert_eq!(waited(&ben).await, ["mentioned ENG-1"]);
    let follow = "/issues/ENG-1/subscription";
    let left = ann.request(Method::Delete, follow, Value::Null).await;
    assert_eq!(left.unwrap(), json!({ "followers": ["ben"] }));
    comment("For @ann").await;
    comment("And more").await;
    assert_eq!(waited(&ann).await, ["mentioned ENG-1"]);
    assert_eq!(waited(&ben).await, ["commented ENG-1"; 2]);
    ben.request(Method::Delete, follow, Value::Null)
        .await
        .unwrap();
    let came = ann.request(Method::Put, follow, Value::Null).await;
    assert_eq!(came.unwrap(), json!({ "followers": ["ann"] }));

    let status =
        |status: &'static str| change(&caleb, "/issues/ENG-1", json!({ "status": status }));
    status("In Progress").await;
    status("Done").await;
    status("Canceled").await;
    assert_eq!(waited(&ann).await, ["closed ENG-1"], "it closed once");
    assert_eq!(waited(&ben).await, [""; 0]);

    let gone = comment("A slip").await;
    comment("It stays").await;
    let path = format!("/comments/{}", gone["id"].as_str().unwrap());
    caleb
        .request(Method::Delete, &path, Value::Null)
        .await
        .unwrap();
    assert_eq!(waits(&ann).await, ["commented ENG-1"]);
    caleb
        .post("/issues", json!({ "team": "ENG", "title": "Same" }))
        .await;
    caleb
        .post("/issues/ENG-1/merge", json!({ "into": "ENG-2" }))
        .await;
    assert_eq!(waits(&ann).await, ["commented ENG-2"]);
    let all = caleb.get("/issues/ENG-2/context").await;
    assert_eq!(all["followers"], json!(["ann", "caleb"]));
    let trash = "/issues/ENG-2";
    caleb
        .request(Method::Delete, trash, Value::Null)
        .await
        .unwrap();
    assert_eq!(waits(&ann).await, [""; 0], "the trash waits for nobody");

    caleb
        .post(
            "/issues",
            json!({ "team": "ENG", "title": "Late", "assignee": "ben" }),
        )
        .await;
    assert_eq!(waited(&ben).await, ["assigned ENG-3"]);
    caleb
        .request(Method::Delete, "/users/ben", Value::Null)
        .await
        .unwrap();
    caleb
        .post("/issues/ENG-3/comments", json!({ "body": "@ben?" }))
        .await;
    let new = json!({ "emails": ["ben@example.com"], "role": "member" });
    caleb.post("/invitations", new).await;
    ben.join("acme").await;
    assert_eq!(waits(&ben).await, [""; 0]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_person_hears_what_an_agent_does_to_what_they_made(owner: PgPool) {
    let World {
        server,
        caleb,
        ann,
        agent,
        ..
    } = World::new(owner).await;
    for title in ["Closed", "Rewritten", "Merged", "Trashed", "Left"] {
        let new = json!({ "team": "ENG", "title": title });
        caleb.post("/issues", new).await;
    }
    agent.issues(["Of the agent"]).await;
    // To leave an issue ends the news of others, and not of what an agent does to it.
    let leave = caleb.request(Method::Delete, "/issues/ENG-1/subscription", Value::Null);
    leave.await.unwrap();
    let patch = async |issue: &str, patch: Value| {
        agent
            .patch(&format!("/issues/{issue}"), patch)
            .await
            .unwrap();
        waited(&caleb).await
    };
    assert_eq!(
        patch("ENG-1", json!({ "status": "Done" })).await,
        ["closed ENG-1"]
    );
    assert_eq!(
        patch("ENG-2", json!({ "title": "Other" })).await,
        ["changed ENG-2"]
    );
    let text = json!({ "description": "Words." });
    assert_eq!(patch("ENG-2", text).await, ["changed ENG-2"]);
    let field = json!({ "priority": "high", "status": "Todo" });
    assert_eq!(patch("ENG-2", field).await, [""; 0], "a field is no text");
    assert_eq!(
        patch("ENG-6", json!({ "title": "Mine", "status": "Done" })).await,
        [""; 0]
    );

    let into = json!({ "into": "ENG-6" });
    agent.post("/issues/ENG-3/merge", into).await;
    let told = caleb.get("/notifications").await["items"][0].take();
    let text = told["text"].as_str().unwrap();
    assert!(
        text.starts_with("ENG-3 was merged into this issue."),
        "{text}"
    );
    assert_eq!(waited(&caleb).await, ["commented ENG-6"]);

    let file = caleb.token("laptop", "person").await;
    let file = file.upload("a.log", b"x").await.unwrap();
    let named = json!({ "body": file.markdown });
    caleb.post("/issues/ENG-5/comments", named).await;
    agent.delete(&format!("/files/{}", file.id)).await.unwrap();
    assert_eq!(waited(&caleb).await, ["file_trashed ENG-5"]);

    ann.post("/issues/ENG-4/comments", json!({ "body": "Before" }))
        .await;
    assert_eq!(waits(&caleb).await, ["commented ENG-4"]);
    agent.delete("/issues/ENG-4").await.unwrap();
    agent.delete("/issues/ENG-6").await.unwrap();
    let told = caleb.get("/notifications").await["items"][0].take();
    assert_eq!(
        (&told["issue"], &told["trashed"]),
        (&json!("ENG-4"), &json!(true))
    );
    assert_eq!(told["url"], "https://topos.test/acme/issue/ENG-4");
    assert_eq!(
        waits(&caleb).await,
        ["trashed ENG-4"],
        "older news wait in the trash"
    );
    crate::mail::mail_all(&server.store, &server.mail, jiff::SignedDuration::ZERO).await;
    let mail = server.take_mail("caleb@acme.test").unwrap();
    assert!(
        mail.contains("agent of caleb, moved it to the trash."),
        "{mail}"
    );
    caleb.post("/issues/ENG-4/restore", Value::Null).await;
    let both = ["trashed ENG-4", "commented ENG-4"];
    assert_eq!(waited(&caleb).await, both, "and come back with it");
    let trash = caleb.request(Method::Delete, "/issues/ENG-4", Value::Null);
    trash.await.unwrap();
    let all = caleb.get("/notifications").await;
    assert!(!all.to_string().contains("ENG-4"), "he trashed it himself");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_inbox_is_marked_by_its_person_alone(owner: PgPool) {
    let World {
        server,
        caleb,
        ann,
        ben,
        agent,
    } = World::new(owner).await;
    agent.issues(["One", "Two"]).await;
    let ask = json!({ "issues": ["ENG-1", "ENG-2"], "set": { "assignee": "ann" } });
    agent.patch("/issues/batch", ask).await.unwrap();
    let seen = ann.get("/notifications").await["items"][0]["createdAt"].take();
    caleb
        .post("/issues/ENG-1/comments", json!({ "body": "Later @ben" }))
        .await;
    assert_eq!(waits(&ann).await.len(), 3);
    let mark = async |mark: Value| change(&ann, "/notifications", mark).await["unread"].take();
    assert_eq!(mark(json!({ "read": true, "until": seen })).await, 1);
    assert_eq!(mark(json!({ "read": true, "issues": ["ENG-1"] })).await, 0);
    assert_eq!(mark(json!({ "read": false, "issues": ["ENG-2"] })).await, 1);
    assert_eq!(waits(&ann).await, ["assigned ENG-2"]);
    assert_eq!(waited(&ben).await, ["mentioned ENG-1"], "ann marks her own");
    assert_eq!(waits(&ann).await, ["assigned ENG-2"], "and ben his");
    let nowhere = json!({ "read": true, "issues": ["ENG-9"] });
    let refused = ann.request(Method::Patch, "/notifications", nowhere);
    assert_eq!(
        refused.await.unwrap_err().r#type,
        topos_api::ProblemType::ValidationFailed
    );

    assert_eq!(agent.get("/notifications").await["items"], json!([]));
    assert_eq!(mark(json!({ "read": true, "issues": ["ENG-2"] })).await, 0);
    assert_eq!(mark(json!({ "read": false, "issues": ["ENG-1"] })).await, 2);
    sqlx::query(
        "update notifications set created_at = now() - interval '90 days',
           read_at = read_at - interval '31 days'",
    )
    .execute(&server.owner)
    .await
    .unwrap();
    server.store.prune().await.unwrap();
    let left = ann.get("/notifications").await;
    assert_eq!(left["items"].as_array().unwrap().len(), 2);
    assert_eq!(waits(&ann).await.len(), 2);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_person_marks_the_text_that_they_read(owner: PgPool) {
    let World {
        server: _server,
        caleb,
        ann,
        agent,
        ..
    } = World::new(owner).await;
    let new = json!({ "team": "ENG", "title": "One", "description": "First" });
    agent.post("/issues", new).await;
    let before = agent.get("/issues/ENG-1").await;
    assert_eq!(before["read"], Value::Null);
    let mark = async |person: &Browser, version: i32, title: &str| {
        let read = json!({ "version": version, "title": title });
        person
            .request(Method::Put, "/issues/ENG-1/read-mark", read)
            .await
    };
    let read = mark(&caleb, 1, "One").await.unwrap();
    assert_eq!(read["read"]["user"], "caleb");
    assert_eq!(read["read"]["current"], true);
    assert_eq!(read["updatedAt"], before["updatedAt"]);
    let head = agent.head().await;
    assert_eq!(mark(&caleb, 1, "One").await.unwrap()["read"], read["read"]);
    assert_eq!(agent.head().await, head, "the same mark again is no change");
    let token = caleb.token("laptop", "person").await;
    let refused = token.put(
        "/issues/ENG-1/read-mark",
        json!({ "version": 1, "title": "One" }),
    );
    assert_eq!(refused.await.unwrap_err().status, 403);

    let count = async |filter: &str| {
        let path = format!("/issues?filter={filter}");
        agent.get(&path).await["items"].as_array().unwrap().len()
    };
    assert_eq!((count("read:yes").await, count("read:no").await), (1, 0));
    for (change, version) in [
        (json!({ "title": "Other" }), 1),
        (
            json!({ "description": "Second", "descriptionVersion": 1 }),
            2,
        ),
    ] {
        mark(&caleb, 1, "One").await.ok();
        let field = json!({ "priority": "high" });
        agent.patch("/issues/ENG-1", field).await.unwrap();
        assert_eq!(count("read:yes").await, 1, "a field is no text");
        agent.patch("/issues/ENG-1", change.clone()).await.unwrap();
        assert_eq!((count("read:yes").await, count("read:no").await), (0, 1));
        let again = json!({ "title": "Another" });
        agent.patch("/issues/ENG-1", again).await.unwrap();
        assert_eq!(waited(&caleb).await, ["changed ENG-1"], "{change}");
        let context = agent.get("/issues/ENG-1/context").await;
        assert_eq!(
            (&context["read"]["version"], &context["read"]["current"]),
            (&json!(1), &json!(false))
        );
        for (old, title) in [(version, "Other"), (version - 1, "Another")] {
            let old = mark(&ann, old, title).await.unwrap_err();
            assert_eq!(old.r#type, topos_api::ProblemType::DescriptionChanged);
            assert_eq!(old.current.unwrap()["title"], "Another");
        }
        let back = json!({ "title": "One" });
        agent.patch("/issues/ENG-1", back).await.unwrap();
    }
    mark(&ann, 2, "One").await.unwrap();
    let unmark = |person: &Browser| {
        let person = person.clone();
        async move {
            person
                .request(Method::Delete, "/issues/ENG-1/read-mark", Value::Null)
                .await
        }
    };
    assert_eq!(unmark(&caleb).await.unwrap_err().status, 403);
    assert_eq!(unmark(&ann).await.unwrap()["read"], Value::Null);

    agent.issues(["Only a title"]).await;
    assert_eq!(count("read:no").await, 2);
    let read = json!({ "version": 1, "title": "Only a title" });
    let marked = ann.request(Method::Put, "/issues/ENG-2/read-mark", read);
    marked.await.unwrap();
    assert_eq!(count("read:no").await, 1);
    change(&ann, "/issues/ENG-2", json!({ "title": "Mine" })).await;
    assert_eq!(count("read:no").await, 2);
    assert_eq!(waited(&ann).await, [""; 0]);
}
