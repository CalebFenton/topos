use std::time::Duration;

use jiff::SignedDuration;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio_util::sync::CancellationToken;
use topos_api::{Method, ProblemType};
use topos_server::store::Store;
use topos_server::{Limits, Mail, mail_unread};

use crate::inbox::{World, change, waited};
use crate::world::mails::Mood;
use crate::world::{Browser, ROOM, Server};

pub async fn mail_all(store: &Store, mail: &Mail, delay: SignedDuration) {
    let goes_on = CancellationToken::new();
    mail_unread(store, mail, delay, &goes_on).await.unwrap();
}

async fn mails(world: &World, email: &str) -> Option<String> {
    let World { server, .. } = world;
    mail_all(&server.store, &server.mail, SignedDuration::ZERO).await;
    server.take_mail(email)
}

async fn ten_minutes_later(server: &Server) {
    let tried = "update notifications set mail_tried_at = mail_tried_at - interval '11 minutes'";
    sqlx::query(tried).execute(&server.owner).await.unwrap();
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn mail_goes_out_once_for_what_stays_unread(owner: PgPool) {
    let world = World::new(owner).await;
    let World {
        server,
        caleb,
        ann,
        agent,
        ..
    } = &world;
    let (ann_mail, caleb_mail) = ("ann@example.com", "caleb@acme.test");
    agent.issues(["Login fails", "Two"]).await;
    let ask = json!({ "body": "Which one?\n\n@caleb @ann" });
    agent.post("/issues/ENG-1/comments", ask).await;
    let assign = json!({ "issues": ["ENG-1", "ENG-2"], "set": { "assignee": "ann" } });
    agent.patch("/issues/batch", assign).await.unwrap();
    assert_eq!(ann.get("/users/me").await["mail"], false);
    assert_eq!(caleb.get("/users/me").await["mail"], false);
    assert_eq!(mails(&world, ann_mail).await, None, "opt-in by default");
    assert_eq!(server.take_mail(caleb_mail), None);
    change(ann, "/users/me", json!({ "mail": true })).await;
    change(caleb, "/users/me", json!({ "mail": true })).await;
    let hour = SignedDuration::from_hours(1);
    mail_all(&server.store, &server.mail, hour).await;
    assert_eq!(server.take_mail(ann_mail), None);
    let mail = mails(&world, ann_mail).await.unwrap();
    for part in [
        "ENG-1 Login fails",
        "https://topos.test/acme/issue/ENG-1",
        "claude-code, an agent of caleb, mentioned you",
        "> Which one?",
        "claude-code, an agent of caleb, assigned it to you",
        "ENG-2 Two",
        "https://topos.test/acme/settings/people",
    ] {
        assert!(mail.contains(part), "{part} is not in {mail}");
    }
    assert!(server.take_mail(caleb_mail).unwrap().contains("ENG-1"));
    assert_eq!(mails(&world, ann_mail).await, None, "one mail, once");
    assert_eq!(server.take_mail(caleb_mail), None);

    let comment =
        |body: &'static str| caleb.post("/issues/ENG-2/comments", json!({ "body": body }));
    comment("Read at once").await;
    assert_eq!(waited(ann).await.len(), 4);
    assert_eq!(mails(&world, ann_mail).await, None);
    change(ann, "/notifications", json!({ "read": false })).await;
    assert_eq!(mails(&world, ann_mail).await, None);
    let off = json!({ "mail": false });
    assert_eq!(change(ann, "/users/me", off.clone()).await["mail"], false);
    let other = caleb.request(Method::Patch, "/users/ann", json!({ "mail": true }));
    assert_eq!(
        other.await.unwrap_err().r#type,
        topos_api::ProblemType::Forbidden
    );
    comment("Not by mail").await;
    assert_eq!(mails(&world, ann_mail).await, None);
    change(ann, "/users/me", json!({ "mail": true })).await;
    let mail = mails(&world, ann_mail).await.unwrap();
    assert!(mail.contains("Not by mail") && !mail.contains("Read at once"));
    comment("Too late").await;
    caleb
        .request(Method::Delete, "/users/ann", Value::Null)
        .await
        .unwrap();
    comment("Nobody is there, @ann").await;
    assert_eq!(mails(&world, ann_mail).await, None);
    let new = json!({ "emails": [ann_mail], "role": "member" });
    caleb.post("/invitations", new).await;
    server.mail_to(ann_mail).await;
    ann.join("acme").await;
    let told = ann.get("/notifications").await;
    assert!(!told.to_string().contains("Nobody is there"), "{told}");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_mail_server_that_says_nothing_holds_up_nobody(owner: PgPool) {
    let statement_timeout = Duration::from_millis(500);
    let server = Server::open(owner, Limits::default(), ROOM, statement_timeout).await;
    let agent = server.acme().await;
    sqlx::raw_sql(
        "begin; set local session_replication_role = replica;
         update members set email_notifications = true; commit",
    )
    .execute(&server.owner)
    .await
    .unwrap();
    agent.issues(["Which one?"]).await;
    let ask = json!({ "body": "@caleb, which one?" });
    agent.post("/issues/ENG-1/comments", ask).await;
    let caleb = "caleb@acme.test";
    let soon = async |work: &mut (dyn Future<Output = ()> + Unpin + Send)| {
        let limit = Duration::from_secs(20);
        let done = tokio::time::timeout(limit, work).await;
        done.expect("it waits for the mail server");
    };
    for mood in [Mood::Silent, Mood::Slow] {
        server.mails.is(mood);
        soon(&mut Box::pin(async {
            mail_all(&server.store, &server.mail, SignedDuration::ZERO).await;
        }))
        .await;
        // `Mood::Slow` accepts DATA before stalling, so the mail was delivered despite timeout.
        assert_eq!(server.take_mail(caleb).is_some(), mood == Mood::Slow);
        ten_minutes_later(&server).await;
    }
    server.mails.is(Mood::Silent);
    let nobody = Browser::new(&server.url, "");
    soon(&mut Box::pin(async {
        let asked = nobody.request(Method::Post, "/sign-in-codes", json!({ "email": caleb }));
        assert_eq!(asked.await.unwrap_err().r#type, ProblemType::Unavailable);
    }))
    .await;

    server.mails.is(Mood::Answers);
    mail_all(&server.store, &server.mail, SignedDuration::ZERO).await;
    assert!(server.mail_to(caleb).await.contains("which one?"));
    server.sign_in(caleb).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_inbox_that_overflows_is_one_mail(owner: PgPool) {
    let world = World::new(owner).await;
    let World {
        server,
        caleb,
        agent,
        ..
    } = &world;
    change(caleb, "/users/me", json!({ "mail": true })).await;
    agent.issues(["Asked too often"]).await;
    let ask = json!({ "body": "@caleb, which one?" });
    agent.post("/issues/ENG-1/comments", ask).await;
    let more = "insert into notifications (workspace_id, id, user_id, issue_id, comment_id, reason,
                  created_by_user_id, created_by_is_agent, created_by_client, created_at)
                select workspace_id, uuidv7(), user_id, issue_id, comment_id, reason,
                  created_by_user_id, created_by_is_agent, created_by_client, created_at
                from notifications, generate_series(1, 600)";
    sqlx::query(more).execute(&server.owner).await.unwrap();
    let caleb = "caleb@acme.test";
    let mail = mails(&world, caleb).await.unwrap();
    assert!(mail.contains("ENG-1 Asked too often"));
    ten_minutes_later(server).await;
    assert_eq!(mails(&world, caleb).await, None);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_workspace_that_cannot_be_written_holds_up_no_other(owner: PgPool) {
    let server = Server::start(owner).await;
    for (slug, name) in [("acme", "caleb"), ("zebra-space", "zebra")] {
        let agent = server.workspace(slug, name).await;
        let team = json!({ "key": "ENG", "name": "Eng" });
        agent.post("/teams", team).await;
        agent.issues(["Which one?"]).await;
        let ask = json!({ "body": format!("@{name}, which one?") });
        agent.post("/issues/ENG-1/comments", ask).await;
    }
    sqlx::raw_sql(
        "begin; set local session_replication_role = replica;
         update members set email_notifications = true; commit",
    )
    .execute(&server.owner)
    .await
    .unwrap();
    let login = server.owner.connect_options();
    let login = login
        .as_ref()
        .clone()
        .username("topos_app")
        .password("topos");
    let store = Store::new(login, 16, "https://topos.test", Duration::from_secs(5));
    let mut held = server.owner.begin().await.unwrap();
    sqlx::query("select from workspaces where slug = 'acme' for update")
        .execute(&mut *held)
        .await
        .unwrap();
    mail_all(&store, &server.mail, SignedDuration::ZERO).await;
    store.close().await;
    assert_eq!(server.take_mail("caleb@acme.test"), None);
    assert!(server.take_mail("zebra@zebra-space.test").is_some());
}
