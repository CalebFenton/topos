//! Who is told what, and how a person marks it.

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

/// The news of a person, newest first, as the inbox has them.
async fn news(person: &Browser) -> Vec<Value> {
    let page = person.get("/notifications").await;
    page["items"].as_array().unwrap().clone()
}

/// ENG-1 that Ann made and that Ben has.
async fn followed(owner: PgPool) -> World {
    let world = World::new(owner).await;
    let new = json!({ "team": "ENG", "title": "One", "assignee": "ben" });
    world.ann.post("/issues", new).await;
    assert_eq!(waited(&world.ben).await, ["assigned ENG-1"]);
    world
}

async fn followers(world: &World, issue: &str) -> Value {
    let context = world.agent.get(&format!("/issues/{issue}/context")).await;
    context["followers"].clone()
}

async fn say(person: &Browser, issue: &str, words: &str) -> String {
    let path = format!("/issues/{issue}/comments");
    let comment = person.post(&path, json!({ "body": words })).await;
    format!("/comments/{}", comment["id"].as_str().unwrap())
}

async fn send(person: &Browser, method: Method, path: &str) -> Value {
    person.request(method, path, Value::Null).await.unwrap()
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_new_issue_of_an_agent_is_no_news(owner: PgPool) {
    let world = World::new(owner).await;
    world.agent.issues(["Login fails"]).await;
    assert_eq!(waits(&world.caleb).await, [""; 0]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn one_write_tells_a_person_once(owner: PgPool) {
    let world = World::new(owner).await;
    world.agent.issues(["Login fails"]).await;
    let all = json!({ "assignee": "me", "status": "In Review", "description": "@caleb look",
                      "descriptionVersion": 1 });
    world.agent.patch("/issues/ENG-1", all).await.unwrap();
    assert_eq!(waited(&world.caleb).await, ["mentioned ENG-1"]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn what_was_so_before_is_no_news(owner: PgPool) {
    let world = World::new(owner).await;
    world.agent.issues(["Login fails"]).await;
    let all = json!({ "assignee": "me", "status": "In Review", "description": "@caleb look",
                      "descriptionVersion": 1 });
    world.agent.patch("/issues/ENG-1", all).await.unwrap();
    waited(&world.caleb).await;
    let again = json!({ "assignee": "caleb", "status": "In Review", "title": "Login" });
    let text = json!({ "description": "@caleb look here", "descriptionVersion": 2 });
    for patch in [again, text] {
        world.agent.patch("/issues/ENG-1", patch).await.unwrap();
        assert_eq!(waited(&world.caleb).await, [""; 0]);
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_agent_tells_its_person_of_an_assignment_a_review_and_a_mention(owner: PgPool) {
    let world = World::new(owner).await;
    world.agent.issues(["One"]).await;
    for change in [
        json!({ "assignee": "me" }),
        json!({ "status": "In Review" }),
    ] {
        world.agent.patch("/issues/ENG-1", change).await.unwrap();
    }
    for words in ["Yes or no, @caleb?", "Done."] {
        let comment = json!({ "body": words });
        world.agent.post("/issues/ENG-1/comments", comment).await;
    }
    // A comment that names nobody is no news to its own person.
    let three = ["mentioned ENG-1", "review ENG-1", "assigned ENG-1"];
    assert_eq!(waited(&world.caleb).await, three);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_news_of_a_mention_shows_the_words_and_who_wrote_them(owner: PgPool) {
    let world = World::new(owner).await;
    world.agent.issues(["Two"]).await;
    let ask = json!({ "body": "Which one, @Caleb? Not `@ann` or a@ben." });
    let comment = world.agent.post("/issues/ENG-1/comments", ask).await;
    assert_eq!(comment["mentions"], json!(["caleb"]));
    let first = news(&world.caleb).await[0].take();
    assert_eq!(first["comment"], comment["id"]);
    assert_eq!(first["text"], "Which one, @Caleb? Not @ann or a@ben.");
    assert_eq!(first["title"], "Two");
    assert_eq!(first["url"], "https://topos.test/acme/issue/ENG-1");
    assert_eq!(first["actor"]["client"], "claude-code");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_person_does_not_tell_themselves(owner: PgPool) {
    let world = World::new(owner).await;
    let new = json!({ "team": "ENG", "title": "Mine", "assignee": "me", "status": "In Review",
                      "description": "@caleb" });
    world.caleb.post("/issues", new).await;
    say(&world.caleb, "ENG-1", "@caleb").await;
    assert_eq!(waited(&world.caleb).await, [""; 0]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn who_is_mentioned_follows_the_issue(owner: PgPool) {
    let world = World::new(owner).await;
    let new = json!({ "team": "ENG", "title": "Mine", "description": "For @ann" });
    world.caleb.post("/issues", new).await;
    say(&world.caleb, "ENG-1", "More").await;
    assert_eq!(
        waited(&world.ann).await,
        ["commented ENG-1", "mentioned ENG-1"]
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_person_of_the_agent_that_takes_an_issue_follows_it(owner: PgPool) {
    let world = World::new(owner).await;
    let new = json!({ "team": "ENG", "title": "Taken" });
    world.ann.post("/issues", new).await;
    let claim = "/issues/ENG-1/claim";
    let taken = world.agent.post(claim, Value::Null).await;
    assert_eq!(taken["assignee"], Value::Null, "it waits for nobody");
    assert_eq!(followers(&world, "ENG-1").await, json!(["ann", "caleb"]));
    for person in [&world.ann, &world.caleb] {
        assert_eq!(waited(person).await, [""; 0], "that work began is no news");
    }
    let review = json!({ "status": "In Review" });
    world.agent.patch("/issues/ENG-1", review).await.unwrap();
    assert_eq!(waited(&world.caleb).await, ["review ENG-1"]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn who_left_an_issue_follows_it_again_only_when_named(owner: PgPool) {
    let world = World::new(owner).await;
    let new = json!({ "team": "ENG", "title": "Left" });
    world.ann.post("/issues", new).await;
    send(&world.caleb, Method::Delete, "/issues/ENG-1/subscription").await;
    let claim = "/issues/ENG-1/claim";
    world.agent.post(claim, Value::Null).await;
    assert_eq!(followers(&world, "ENG-1").await, json!(["ann"]));
    let hand_over = json!({ "assignee": "caleb" });
    world.agent.patch("/issues/ENG-1", hand_over).await.unwrap();
    assert_eq!(waited(&world.caleb).await, ["assigned ENG-1"]);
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
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_status_that_asks_for_no_review_tells_nobody(owner: PgPool) {
    let World { server, caleb, .. } = World::new(owner).await;
    let github = GitHub::connect(&server, &caleb).await;
    let new = json!({ "team": "ENG", "title": "One" });
    caleb.post("/issues", new).await;
    let status = "/teams/ENG/statuses/In%20Review";
    change(&caleb, status, json!({ "review": false })).await;
    let mut pull = Pull::new(8, "One", "caleb/eng-1-one");
    github.tell(pull.is("open")).await;
    let one = caleb.get("/issues/ENG-1").await;
    assert_eq!(one["status"], "In Progress");
    assert_eq!(waited(&caleb).await, [""; 0]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn those_who_follow_an_issue_hear_of_its_comments(owner: PgPool) {
    let world = followed(owner).await;
    assert_eq!(followers(&world, "ENG-1").await, json!(["ann", "ben"]));
    say(&world.caleb, "ENG-1", "Hello").await;
    for person in [&world.ann, &world.ben] {
        assert_eq!(waited(person).await, ["commented ENG-1"]);
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_edited_comment_tells_only_who_is_new_in_it(owner: PgPool) {
    let world = followed(owner).await;
    let path = say(&world.caleb, "ENG-1", "Hello").await;
    for person in [&world.ann, &world.ben] {
        waited(person).await;
    }
    change(&world.caleb, &path, json!({ "body": "Hello @ben" })).await;
    assert_eq!(waited(&world.ann).await, [""; 0]);
    assert_eq!(waited(&world.ben).await, ["mentioned ENG-1"]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn who_leaves_an_issue_hears_only_what_names_them(owner: PgPool) {
    let world = followed(owner).await;
    let follow = "/issues/ENG-1/subscription";
    let left = send(&world.ann, Method::Delete, follow).await;
    assert_eq!(left, json!({ "followers": ["ben"] }));
    say(&world.caleb, "ENG-1", "For @ann").await;
    say(&world.caleb, "ENG-1", "And more").await;
    assert_eq!(waited(&world.ann).await, ["mentioned ENG-1"]);
    assert_eq!(waited(&world.ben).await, ["commented ENG-1"; 2]);
    let came = send(&world.ann, Method::Put, follow).await;
    assert_eq!(came, json!({ "followers": ["ann", "ben"] }));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_closes_once_for_those_who_follow_it(owner: PgPool) {
    let world = followed(owner).await;
    for status in ["In Progress", "Done", "Canceled"] {
        let status = json!({ "status": status });
        change(&world.caleb, "/issues/ENG-1", status).await;
    }
    assert_eq!(waited(&world.ann).await, ["closed ENG-1"]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_comment_in_the_trash_waits_for_nobody(owner: PgPool) {
    let world = followed(owner).await;
    let slip = say(&world.caleb, "ENG-1", "A slip").await;
    say(&world.caleb, "ENG-1", "It stays").await;
    send(&world.caleb, Method::Delete, &slip).await;
    assert_eq!(waits(&world.ann).await, ["commented ENG-1"]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_in_the_trash_waits_for_nobody(owner: PgPool) {
    let world = followed(owner).await;
    say(&world.caleb, "ENG-1", "Hello").await;
    send(&world.caleb, Method::Delete, "/issues/ENG-1").await;
    assert_eq!(waits(&world.ann).await, [""; 0]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_merge_brings_the_followers_and_their_news(owner: PgPool) {
    let world = followed(owner).await;
    say(&world.caleb, "ENG-1", "Hello").await;
    let new = json!({ "team": "ENG", "title": "Same" });
    world.caleb.post("/issues", new).await;
    let into = json!({ "into": "ENG-2" });
    world.caleb.post("/issues/ENG-1/merge", into).await;
    assert_eq!(waits(&world.ann).await, ["commented ENG-2"]);
    let all = json!(["ann", "ben", "caleb"]);
    assert_eq!(followers(&world, "ENG-2").await, all);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn who_was_removed_hears_nothing_of_the_time_away(owner: PgPool) {
    let world = followed(owner).await;
    send(&world.caleb, Method::Delete, "/users/ben").await;
    say(&world.caleb, "ENG-1", "@ben?").await;
    let new = json!({ "emails": ["ben@example.com"], "role": "member" });
    world.caleb.post("/invitations", new).await;
    world.ben.join("acme").await;
    assert_eq!(waits(&world.ben).await, [""; 0]);
}

/// ENG-1 that Caleb made, and ENG-2 that his agent made.
async fn made_by_both(owner: PgPool) -> World {
    let world = World::new(owner).await;
    let new = json!({ "team": "ENG", "title": "Of Caleb" });
    world.caleb.post("/issues", new).await;
    world.agent.issues(["Of the agent"]).await;
    world
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_person_hears_of_new_words_in_their_issue_and_not_of_a_field(owner: PgPool) {
    let world = made_by_both(owner).await;
    for (patch, told) in [
        (json!({ "title": "Other" }), &["changed ENG-1"][..]),
        (json!({ "description": "Words." }), &["changed ENG-1"]),
        (json!({ "priority": "high", "status": "Todo" }), &[]),
        (json!({ "status": "Done" }), &["closed ENG-1"]),
    ] {
        world
            .agent
            .patch("/issues/ENG-1", patch.clone())
            .await
            .unwrap();
        assert_eq!(waited(&world.caleb).await, told, "{patch}");
    }
    let own = json!({ "title": "Mine", "status": "Done" });
    world.agent.patch("/issues/ENG-2", own).await.unwrap();
    assert_eq!(waited(&world.caleb).await, [""; 0], "the agent made ENG-2");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_person_who_left_their_issue_still_hears_what_an_agent_does_to_it(owner: PgPool) {
    let world = made_by_both(owner).await;
    send(&world.caleb, Method::Delete, "/issues/ENG-1/subscription").await;
    let done = json!({ "status": "Done" });
    world.agent.patch("/issues/ENG-1", done).await.unwrap();
    assert_eq!(waited(&world.caleb).await, ["closed ENG-1"]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_person_hears_that_an_agent_merged_their_issue(owner: PgPool) {
    let world = made_by_both(owner).await;
    let into = json!({ "into": "ENG-2" });
    world.agent.post("/issues/ENG-1/merge", into).await;
    let told = news(&world.caleb).await[0].take();
    let text = told["text"].as_str().unwrap();
    assert!(
        text.starts_with("ENG-1 was merged into this issue."),
        "{text}"
    );
    assert_eq!(waited(&world.caleb).await, ["commented ENG-2"]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_person_hears_that_an_agent_trashed_their_file(owner: PgPool) {
    let world = made_by_both(owner).await;
    let laptop = world.caleb.token("laptop", "person").await;
    let file = laptop.upload("a.log", b"x").await.unwrap();
    say(&world.caleb, "ENG-1", &file.markdown).await;
    let file = format!("/files/{}", file.id);
    world.agent.delete(&file).await.unwrap();
    assert_eq!(waited(&world.caleb).await, ["file_trashed ENG-1"]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_person_hears_that_an_agent_trashed_their_issue(owner: PgPool) {
    let world = made_by_both(owner).await;
    say(&world.ann, "ENG-1", "Before").await;
    for issue in ["/issues/ENG-1", "/issues/ENG-2"] {
        world.agent.delete(issue).await.unwrap();
    }
    let told = news(&world.caleb).await[0].take();
    assert_eq!(told["trashed"], true);
    assert_eq!(told["url"], "https://topos.test/acme/issue/ENG-1");
    assert_eq!(
        waits(&world.caleb).await,
        ["trashed ENG-1"],
        "older news wait in the trash"
    );
    let server = &world.server;
    change(&world.caleb, "/users/me", json!({ "mail": true })).await;
    crate::mail::mail_all(&server.store, &server.mail, jiff::SignedDuration::ZERO).await;
    let mail = server.take_mail("caleb@acme.test").unwrap();
    assert!(
        mail.contains("agent of caleb, moved it to the trash."),
        "{mail}"
    );
    world.caleb.post("/issues/ENG-1/restore", Value::Null).await;
    let both = ["trashed ENG-1", "commented ENG-1"];
    assert_eq!(waited(&world.caleb).await, both, "and come back with it");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn what_a_person_trashed_themselves_leaves_their_inbox(owner: PgPool) {
    let world = made_by_both(owner).await;
    say(&world.ann, "ENG-1", "Before").await;
    send(&world.caleb, Method::Delete, "/issues/ENG-1").await;
    assert_eq!(news(&world.caleb).await, [Value::Null; 0]);
}

/// ENG-1 and ENG-2 that wait for Ann.
async fn assigned(owner: PgPool) -> World {
    let world = World::new(owner).await;
    world.agent.issues(["One", "Two"]).await;
    let ask = json!({ "issues": ["ENG-1", "ENG-2"], "set": { "assignee": "ann" } });
    world.agent.patch("/issues/batch", ask).await.unwrap();
    world
}

async fn mark(person: &Browser, mark: Value) -> Value {
    change(person, "/notifications", mark).await["unread"].take()
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn news_are_marked_up_to_a_time_or_for_an_issue(owner: PgPool) {
    let World {
        server: _server,
        caleb,
        ann,
        ..
    } = assigned(owner).await;
    let seen = news(&ann).await[0]["createdAt"].take();
    say(&caleb, "ENG-1", "Later").await;
    assert_eq!(waits(&ann).await.len(), 3);
    assert_eq!(mark(&ann, json!({ "read": true, "until": seen })).await, 1);
    assert_eq!(
        waits(&ann).await,
        ["commented ENG-1"],
        "the later one stays"
    );
    assert_eq!(
        mark(&ann, json!({ "read": true, "issues": ["ENG-1"] })).await,
        0
    );
    assert_eq!(
        mark(&ann, json!({ "read": false, "issues": ["ENG-2"] })).await,
        1
    );
    assert_eq!(waits(&ann).await, ["assigned ENG-2"]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_inbox_is_of_its_person_alone(owner: PgPool) {
    let world = assigned(owner).await;
    say(&world.caleb, "ENG-1", "Later @ben").await;
    mark(&world.ann, json!({ "read": true })).await;
    assert_eq!(waited(&world.ben).await, ["mentioned ENG-1"]);
    assert_eq!(world.agent.get("/notifications").await["items"], json!([]));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_mark_names_an_issue_that_is_there(owner: PgPool) {
    let world = assigned(owner).await;
    let nowhere = json!({ "read": true, "issues": ["ENG-9"] });
    let refused = world.ann.request(Method::Patch, "/notifications", nowhere);
    let refused = refused.await.unwrap_err();
    assert_eq!(refused.r#type, topos_api::ProblemType::ValidationFailed);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn unread_news_stay_and_read_ones_go_after_30_days(owner: PgPool) {
    let world = assigned(owner).await;
    mark(&world.ann, json!({ "read": true, "issues": ["ENG-2"] })).await;
    sqlx::query(
        "update notifications set created_at = now() - interval '90 days',
           read_at = read_at - interval '31 days'",
    )
    .execute(&world.server.owner)
    .await
    .unwrap();
    world.server.store.prune().await.unwrap();
    let left = news(&world.ann).await;
    assert_eq!(left.len(), 1);
    assert_eq!(waits(&world.ann).await, ["assigned ENG-1"]);
}
