//! Invitations, members and admins.

use std::time::Duration;

use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::{FieldCode, Method, Problem, ProblemType};

use crate::acme::field;
use crate::world::{self, Agent, Browser, Server};

const ANN: &str = "ann@example.com";

/// Acme by the agent and in the browser of Caleb, its admin.
pub async fn acme(server: &Server) -> (Agent, Browser) {
    let agent = server.acme().await;
    let caleb = server.sign_in("caleb@acme.test").await.open("acme");
    (agent, caleb)
}

async fn invite(caleb: &Browser, email: &str, role: &str) -> Value {
    let new = json!({ "emails": [email], "role": role });
    caleb.post("/invitations", new).await
}

async fn accept(person: &Browser) -> Result<Value, Problem> {
    let accept = json!({ "workspaceSlug": "acme", "name": "Ann" });
    person
        .request(Method::Post, "/account/memberships", accept)
        .await
}

fn is_not_invited(answer: Result<Value, Problem>) {
    let wrong = &answer.unwrap_err().violations[0];
    assert_eq!(wrong.field, "workspaceSlug");
    assert_eq!(wrong.code, FieldCode::UnknownReference);
}

async fn delete(person: &Browser, path: &str) -> Result<Value, Problem> {
    person.request(Method::Delete, path, Value::Null).await
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_invited_person_gets_a_mail_and_joins(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    let made = invite(&caleb, "Ann.Okafor@Example.com", "member").await;
    assert_eq!(made["items"][0]["emailSent"], true);
    assert_eq!(made["items"][0]["invitedBy"], "caleb");
    let mail = server.mail_to("ann.okafor@example.com").await;
    assert!(mail.contains("https://topos.test"), "{mail}");

    let ann = server.sign_in("ann.okafor@example.com").await;
    let account = ann.get("/account").await;
    assert_eq!(account["workspaces"], json!([]));
    assert_eq!(account["invitations"][0]["slug"], "acme");
    let early = ann.open("acme");
    let early = early.request(Method::Get, "/users", Value::Null).await;
    assert_eq!(early.unwrap_err().r#type, ProblemType::Forbidden);
    let ann = ann.join("acme").await;
    let me = ann.get("/me").await;
    assert_eq!(
        (&me["user"], &me["token"]),
        (&json!("ann.okafor"), &Value::Null)
    );
    let account = ann.get("/account").await;
    assert_eq!(account["workspaces"][0]["role"], "member");
    assert_eq!(account["invitations"], json!([]));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_person_who_joins_makes_that_change(owner: PgPool) {
    let server = Server::start(owner).await;
    let (agent, caleb) = acme(&server).await;
    let head = agent.head().await;
    caleb.invite(&server, ANN, "member").await;
    let log = agent.changes_after(head).await;
    assert_eq!(field(&log, "handle"), ["ann"], "an invitation is no change");
    let actor = json!({ "user": "ann", "agent": false, "client": "web" });
    assert_eq!(log["items"][0]["actor"], actor);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn only_the_invited_person_accepts(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    server.workspace("initech", "peter").await;
    let peter = server.sign_in("peter@initech.test").await;
    invite(&caleb, ANN, "member").await;
    is_not_invited(accept(&peter).await);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_withdrawn_or_declined_invitation_lets_nobody_in(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    invite(&caleb, ANN, "member").await;
    server.mail_to(ANN).await;
    let ann = server.sign_in(ANN).await;
    let withdraw = (&caleb, "/invitations/Ann@example.com");
    let decline = (&ann, "/account/invitations/acme");
    for (person, path) in [withdraw, decline] {
        invite(&caleb, ANN, "member").await;
        delete(person, path).await.unwrap();
        is_not_invited(accept(&ann).await);
        assert_eq!(caleb.get("/invitations").await["items"], json!([]));
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn invitation_expiry_lets_nobody_in(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    invite(&caleb, ANN, "member").await;
    server.mail_to(ANN).await;
    let ann = server.sign_in(ANN).await;
    let old = "update invitations set expires_at = now()";
    sqlx::query(old).execute(&server.owner).await.unwrap();
    is_not_invited(accept(&ann).await);
    assert_eq!(caleb.get("/invitations").await["items"], json!([]));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_last_invitation_of_an_address_counts(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    for role in ["member", "admin"] {
        invite(&caleb, ANN, role).await;
    }
    let twice = json!({ "emails": ["ben@example.com", "ben@example.com"], "role": "member" });
    caleb.post("/invitations", twice).await;
    let open = caleb.get("/invitations").await;
    let mut open: Vec<_> = field(&open, "email")
        .into_iter()
        .zip(field(&open, "role"))
        .collect();
    open.sort();
    let of = |email: &str, role: &str| (email.to_owned(), role.to_owned());
    assert_eq!(open, [of(ANN, "admin"), of("ben@example.com", "member")]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_member_is_not_invited_again(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    let member = json!({ "emails": ["x@example.com", "caleb@acme.test"], "role": "member" });
    let refused = caleb.request(Method::Post, "/invitations", member).await;
    assert_eq!(refused.unwrap_err().violations[0].field, "emails[1]");
    assert_eq!(
        caleb.get("/invitations").await["items"],
        json!([]),
        "all or nothing"
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn what_a_removed_member_waits_for_ends_at_once(owner: PgPool) {
    let server = Server::start(owner).await;
    let (agent, caleb) = acme(&server).await;
    let ann = caleb.invite(&server, ANN, "admin").await;
    let hers = ann.token("laptop", "agent").await;
    let head = agent.head().await;
    let stream = format!("/sync/stream?after={head}");
    let call = topos_api::SyncEvent::stream(head);
    let mut streams = [
        ann.send(Method::Get, &stream, &Value::Null).await,
        hers.client.open(&call).await.unwrap(),
    ];
    for stream in &mut streams {
        assert_eq!(stream.status(), 200);
        assert!(stream.chunk().await.unwrap().is_some());
    }
    let waiting = tokio::spawn({
        let ann = ann.clone();
        let path = format!("/changes?after={head}&wait=30");
        async move { ann.request(Method::Get, &path, Value::Null).await }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let gone = delete(&caleb, "/users/ann").await.unwrap();
    assert_eq!(gone["active"], false);
    for mut stream in streams {
        // An open stream says something every 15 s, so an end is the end of the server's side.
        while stream.chunk().await.unwrap().is_some() {}
    }
    let waited = waiting.await.unwrap().unwrap_err();
    assert_eq!(waited.r#type, ProblemType::Forbidden);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_removed_member_and_their_tokens_are_refused(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    let ann = caleb.invite(&server, ANN, "admin").await;
    let hers = ann.token("laptop", "agent").await;
    delete(&caleb, "/users/ann").await.unwrap();
    let refused = ann.request(Method::Get, "/issues", Value::Null).await;
    assert_eq!(refused.unwrap_err().r#type, ProblemType::Forbidden);
    let refused = hers.request(Method::Get, "/issues", Value::Null).await;
    assert_eq!(refused.unwrap_err().r#type, ProblemType::Unauthenticated);
    assert_eq!(ann.get("/account").await["workspaces"], json!([]));

    invite(&caleb, ANN, "member").await;
    let back = ann.join("acme").await.get("/me").await;
    assert_eq!(
        (&back["user"], &back["role"]),
        (&json!("ann"), &json!("member"))
    );
    let old = hers.request(Method::Get, "/issues", Value::Null).await;
    assert!(old.is_err(), "a token from before works again");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_removed_member_stays_on_their_issues_and_gets_no_new_one(owner: PgPool) {
    let server = Server::start(owner).await;
    let (agent, caleb) = acme(&server).await;
    let ann = caleb.invite(&server, ANN, "member").await;
    let new = json!({ "team": "ENG", "title": "Hers", "assignee": "me" });
    ann.post("/issues", new).await;
    agent.issues(["Another"]).await;
    delete(&caleb, "/users/ann").await.unwrap();
    let issue = agent.get("/issues/ENG-1").await;
    assert_eq!(issue["assignee"], "ann");
    assert_eq!(issue["createdBy"]["user"], "ann");
    let assign = agent.patch("/issues/ENG-2", json!({ "assignee": "ann" }));
    assert_eq!(assign.await.unwrap_err().violations[0].field, "assignee");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_last_admin_stays_one(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    let member = json!({ "role": "member" });
    for (method, body) in [(Method::Delete, Value::Null), (Method::Patch, member)] {
        let refused = caleb.request(method, "/users/me", body).await;
        assert_eq!(refused.unwrap_err().r#type, ProblemType::LastAdmin);
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn two_admins_who_demote_each_other_at_once_leave_one(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    let ann = caleb.invite(&server, ANN, "admin").await;
    let member = || json!({ "role": "member" });
    let (one, other) = tokio::join!(
        caleb.request(Method::Patch, "/users/ann", member()),
        ann.request(Method::Patch, "/users/caleb", member())
    );
    assert!(one.is_ok() != other.is_ok(), "{one:?} {other:?}");
    let roles = field(&caleb.get("/users").await, "role");
    assert_eq!(roles.iter().filter(|role| *role == "admin").count(), 1);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_member_changes_nothing_of_the_workspace(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    let ann = caleb.invite(&server, ANN, "member").await;
    let hers = ann.token("script", "person").await;
    invite(&caleb, "eve@example.com", "admin").await;
    let eve = json!({ "emails": ["eve@example.com"], "role": "admin" });
    for (method, path, body) in [
        (Method::Post, "/invitations", eve),
        (Method::Delete, "/invitations/eve@example.com", Value::Null),
        (Method::Patch, "/users/caleb", json!({ "role": "member" })),
        (Method::Patch, "/users/caleb", json!({ "name": "Someone" })),
        (Method::Patch, "/users/me", json!({ "role": "admin" })),
        (Method::Delete, "/users/caleb", Value::Null),
        (Method::Patch, "/workspace", json!({ "name": "Hers" })),
    ] {
        for refused in [
            ann.request(method, path, body.clone()).await,
            hers.request(method, path, body.clone()).await,
        ] {
            let refused = refused.unwrap_err();
            assert_eq!(refused.r#type, ProblemType::Forbidden, "{method:?} {path}");
        }
    }
    delete(&ann, "/users/me").await.unwrap();
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_username_is_changed_by_its_user_alone(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    let ann = caleb.invite(&server, ANN, "member").await;
    let anna = json!({ "username": "anna" });
    let refused = caleb.request(Method::Patch, "/users/ann", anna.clone());
    assert_eq!(refused.await.unwrap_err().r#type, ProblemType::Forbidden);
    let renamed = ann.request(Method::Patch, "/users/me", anna).await;
    assert_eq!(renamed.unwrap()["username"], "anna");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_username_from_before_stays_with_its_user(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    let ann = caleb.invite(&server, ANN, "member").await;
    let anna = json!({ "username": "anna" });
    ann.request(Method::Patch, "/users/me", anna).await.unwrap();
    assert_eq!(caleb.get("/users/ann").await["username"], "anna");
    let taken = json!({ "username": "ann" });
    let taken = caleb.request(Method::Patch, "/users/me", taken).await;
    assert_eq!(taken.unwrap_err().r#type, ProblemType::NameTaken);
    let other = caleb.invite(&server, "ann@example.org", "member").await;
    assert_eq!(other.get("/me").await["user"], "ann2");
}

/// The answer to a write that has passed as a member's, and comes to the lock of the workspace
/// while `change` to the members waits there for its commit.
async fn written_after(
    server: &Server,
    change: &'static str,
    write: impl Future<Output = Result<Value, Problem>> + Send + 'static,
) -> Result<Value, Problem> {
    let mut lock = server.owner.begin().await.unwrap();
    sqlx::raw_sql(
        "set local session_replication_role = replica;
         select from workspaces for update",
    )
    .execute(&mut *lock)
    .await
    .unwrap();
    sqlx::query(change).execute(&mut *lock).await.unwrap();
    let write = tokio::spawn(write);
    let waiting = "select exists (select from pg_stat_activity
                   where datname = current_database() and wait_event_type = 'Lock')";
    let mut tries = world::TRIES;
    while !sqlx::query_scalar::<_, bool>(waiting)
        .fetch_one(&server.owner)
        .await
        .unwrap()
    {
        assert!(!write.is_finished() && tries > 0, "it never waited");
        tries -= 1;
        tokio::time::sleep(world::LOOK).await;
    }
    lock.commit().await.unwrap();
    write.await.unwrap()
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_admin_who_is_demoted_while_a_write_waits_does_not_get_it(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    let rename = {
        let caleb = caleb.clone();
        let name = json!({ "name": "Renamed" });
        async move { caleb.request(Method::Patch, "/workspace", name).await }
    };
    let renamed = written_after(&server, "update members set role = 'member'", rename).await;
    assert_eq!(
        renamed.unwrap_err().r#type,
        ProblemType::Forbidden,
        "the role from before the lock counted"
    );
    assert_eq!(caleb.get("/workspace").await["name"], "acme");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_member_who_is_removed_while_a_write_waits_does_not_get_it(owner: PgPool) {
    let server = Server::start(owner).await;
    let (agent, caleb) = acme(&server).await;
    agent.issues(["One"]).await;
    let ann = caleb.invite(&server, ANN, "member").await;
    let head = agent.head().await;
    for (path, new) in [
        ("/issues", json!({ "team": "ENG", "title": "Hers" })),
        ("/issues/ENG-1/comments", json!({ "body": "Hers" })),
        ("/labels", json!({ "name": "hers" })),
    ] {
        let write = {
            let ann = ann.clone();
            async move { ann.request(Method::Post, path, new).await }
        };
        let removed = "update members set removed_at = now() where username = 'ann'";
        let written = written_after(&server, removed, write).await;
        assert_eq!(
            written.unwrap_err().r#type,
            ProblemType::Forbidden,
            "{path}"
        );
        sqlx::raw_sql(
            "begin; set local session_replication_role = replica;
             update members set removed_at = null; commit",
        )
        .execute(&server.owner)
        .await
        .unwrap();
    }
    assert_eq!(agent.head().await, head);
}
