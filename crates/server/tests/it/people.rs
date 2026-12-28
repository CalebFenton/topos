use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::{Call, FieldCode, Method, ProblemType};

use crate::world::{self, Agent, Browser, Server};

async fn acme(server: &Server) -> (Agent, Browser) {
    let agent = server.acme().await;
    let caleb = server.sign_in("caleb@acme.test").await.open("acme");
    (agent, caleb)
}

async fn ask(server: &Server, email: &str) -> Result<Value, topos_api::Problem> {
    let nobody = Browser::new(&server.url, "");
    let body = json!({ "email": email });
    nobody.request(Method::Post, "/sign-in-codes", body).await
}

async fn try_code(server: &Server, id: &Value, code: &str) -> u16 {
    let nobody = Browser::new(&server.url, "");
    let body = json!({ "id": id, "code": code });
    let answer = nobody.send(Method::Post, "/sessions", &body).await;
    answer.status().as_u16()
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_invited_person_joins_and_makes_a_token(owner: PgPool) {
    let server = Server::start(owner).await;
    let (agent, caleb) = acme(&server).await;
    let before = agent.head().await;

    let eve = ask(&server, "eve@example.com").await.unwrap();
    let new = json!({ "emails": ["Ann.Okafor@Example.com"], "role": "member" });
    let made = caleb.post("/invitations", new).await;
    assert_eq!(made["items"][0]["emailSent"], true);
    assert_eq!(made["items"][0]["invitedBy"], "caleb");
    let mail = server.mail_to("ann.okafor@example.com").await;
    assert!(mail.contains("https://topos.test"), "{mail}");

    let ann = server.sign_in("ann.okafor@example.com").await;
    assert_eq!(server.take_mail("eve@example.com"), None);
    let fields = |answer: &Value| {
        answer
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(fields(&eve), ["id", "expiresAt"]);

    let account = ann.get("/account").await;
    assert_eq!(account["workspaces"], json!([]));
    assert_eq!(account["invitations"][0]["slug"], "acme");
    assert!(
        ann.open("acme")
            .request(Method::Get, "/users", Value::Null)
            .await
            .is_err()
    );
    let ann = ann.join("acme").await;
    let me = ann.get("/me").await;
    assert_eq!(me["user"], "ann.okafor");
    assert_eq!(me["token"], Value::Null);
    let account = ann.get("/account").await;
    assert_eq!(account["workspaces"][0]["role"], "member");
    assert_eq!(account["invitations"], json!([]));
    let changes = agent.get(&format!("/changes?after={before}")).await;
    assert_eq!(changes["items"].as_array().unwrap().len(), 1);
    assert_eq!(changes["items"][0]["handle"], "ann.okafor");
    assert_eq!(changes["items"][0]["actor"]["client"], "web");

    let hers = ann.token("codex@laptop", "agent").await;
    let me = hers.get("/me").await;
    assert_eq!(
        (&me["user"], &me["token"]["kind"]),
        (&json!("ann.okafor"), &json!("agent"))
    );
    let issue = hers.post(
        "/issues",
        json!({ "team": "ENG", "title": "Mine", "assignee": "me" }),
    );
    let actor = json!({ "user": "ann.okafor", "agent": true, "client": "codex@laptop" });
    assert_eq!(issue.await["createdBy"], actor);

    let listed = ann.get("/tokens").await.to_string();
    assert!(listed.contains("codex@laptop") && !listed.contains(&hers.token));
    let kept: Vec<String> =
        sqlx::query_scalar("select convert_from(body, 'UTF8') from idempotency_keys")
            .fetch_all(&server.owner)
            .await
            .unwrap();
    assert!(!kept.is_empty() && !kept.join("").contains("topos_"));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_code_dies_after_five_tries(owner: PgPool) {
    let server = Arc::new(Server::start(owner).await);
    server.acme().await;
    let right = |mail: String| mail.split_whitespace().next().unwrap().to_owned();

    for at_once in [false, true] {
        let id = ask(&server, "caleb@acme.test").await.unwrap()["id"].clone();
        let code = right(server.mail_to("caleb@acme.test").await);
        let wrong = if code == "00000000" {
            "11111111"
        } else {
            "00000000"
        };
        let tries: Vec<_> = (0..if at_once { 20 } else { 6 })
            .map(|_| {
                let (server, id) = (server.clone(), id.clone());
                tokio::spawn(async move { try_code(&server, &id, wrong).await })
            })
            .collect();
        for tried in tries {
            assert_eq!(tried.await.unwrap(), 422);
        }
        let kept = "select attempts from sign_in_codes order by created_at desc limit 1";
        let compared: i32 = sqlx::query_scalar(kept)
            .fetch_one(&server.owner)
            .await
            .unwrap();
        assert_eq!(compared, 5);
        assert_eq!(try_code(&server, &id, &code).await, 422);
    }

    let id = ask(&server, "caleb@acme.test").await.unwrap()["id"].clone();
    let code = right(server.mail_to("caleb@acme.test").await);
    for _ in 0..4 {
        let short = json!({ "id": id, "code": "0000000" });
        let nobody = Browser::new(&server.url, "");
        let refused = nobody.request(Method::Post, "/sessions", short).await;
        let refused = refused.unwrap_err();
        assert_eq!(refused.violations[0].field, "code");
        assert_eq!(refused.violations[0].message, "Enter the 8-digit code.");
    }
    assert_eq!(try_code(&server, &id, &code).await, 200);
    assert_eq!(try_code(&server, &id, &code).await, 422);

    let id = ask(&server, "caleb@acme.test").await.unwrap()["id"].clone();
    let code = right(server.mail_to("caleb@acme.test").await);
    let old = "update sign_in_codes set created_at = now() - interval '601 seconds'";
    sqlx::query(old).execute(&server.owner).await.unwrap();
    assert_eq!(try_code(&server, &id, &code).await, 422);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn codes_and_strangers_are_limited(owner: PgPool) {
    let server = Server::start(owner.clone()).await;
    server.acme().await;
    for email in ["caleb@acme.test", "eve@example.com"] {
        for _ in 0..4 {
            ask(&server, email).await.unwrap();
        }
        let problem = ask(&server, email).await.unwrap_err();
        assert_eq!(problem.r#type, ProblemType::RateLimited);
        assert!(problem.retry_after.unwrap() > 500);
    }

    let limits = topos_server::Limits {
        sign_ins: 1.try_into().unwrap(),
        ..topos_server::Limits::default()
    };
    let server = Server::with_limits(owner, limits).await;
    let from = async |address: &str| {
        let url = format!("{}/api/v1/sessions", server.url);
        let request = reqwest::Client::new()
            .post(url)
            .header("X-Real-IP", address);
        request
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    };
    assert_eq!(from("192.0.2.1").await, 422);
    assert_eq!(from("192.0.2.1").await, 429);
    assert_eq!(from("192.0.2.2").await, 422);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_removed_member_is_out_at_once(owner: PgPool) {
    let server = Server::start(owner).await;
    let (agent, caleb) = acme(&server).await;
    let ann = caleb.invite(&server, "ann@example.com", "admin").await;
    let hers = ann.token("laptop", "agent").await;
    hers.post(
        "/issues",
        json!({ "team": "ENG", "title": "Hers", "assignee": "me" }),
    )
    .await;
    let head = agent.head().await;
    let stream = format!("/sync/stream?after={head}");
    let mut streams = [
        ann.send(Method::Get, &stream, &Value::Null).await,
        hers.client
            .open(&topos_api::SyncEvent::stream(head))
            .await
            .unwrap(),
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

    let gone = caleb
        .request(Method::Delete, "/users/ann", Value::Null)
        .await;
    assert_eq!(gone.unwrap()["active"], false);
    for mut stream in streams {
        // Stream emits keepalives every 15s while open, so EOF proves server termination.
        while stream.chunk().await.unwrap().is_some() {}
    }
    assert_eq!(
        waiting.await.unwrap().unwrap_err().r#type,
        ProblemType::Forbidden
    );
    let refused = ann.request(Method::Get, "/issues", Value::Null).await;
    assert_eq!(refused.unwrap_err().r#type, ProblemType::Forbidden);
    let refused = hers.request(Method::Get, "/issues", Value::Null).await;
    assert_eq!(refused.unwrap_err().r#type, ProblemType::Unauthenticated);
    assert_eq!(ann.get("/account").await["workspaces"], json!([]));
    let issue = agent.get("/issues/ENG-1").await;
    assert_eq!(
        (&issue["assignee"], &issue["createdBy"]["user"]),
        (&json!("ann"), &json!("ann"))
    );
    let assign = agent
        .patch("/issues/ENG-1", json!({ "assignee": "ann", "title": "x" }))
        .await;
    assert_eq!(assign.unwrap_err().violations[0].field, "assignee");

    let new = json!({ "emails": ["ann@example.com"], "role": "member" });
    caleb.post("/invitations", new).await;
    let back = ann.join("acme").await.get("/me").await;
    assert_eq!(
        (&back["user"], &back["role"]),
        (&json!("ann"), &json!("member"))
    );
    let old = hers.request(Method::Get, "/issues", Value::Null).await;
    assert!(old.is_err(), "a token from before works again");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_workspace_always_has_an_admin(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    let last = |answer: Result<Value, topos_api::Problem>| {
        assert_eq!(answer.unwrap_err().r#type, ProblemType::LastAdmin);
    };
    last(
        caleb
            .request(Method::Delete, "/users/me", Value::Null)
            .await,
    );
    last(
        caleb
            .request(Method::Patch, "/users/me", json!({ "role": "member" }))
            .await,
    );

    let ann = caleb.invite(&server, "ann@example.com", "admin").await;
    let demote = |by: Browser, user: &'static str| async move {
        let member = json!({ "role": "member" });
        by.request(Method::Patch, &format!("/users/{user}"), member)
            .await
    };
    let (one, other) = tokio::join!(demote(caleb.clone(), "ann"), demote(ann, "caleb"));
    assert!(one.is_ok() != other.is_ok(), "{one:?} {other:?}");
    let users = caleb.get("/users").await;
    let admins = users["items"].as_array().unwrap().iter();
    assert_eq!(admins.filter(|user| user["role"] == "admin").count(), 1);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_member_manages_only_themselves(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    let ann = caleb.invite(&server, "ann@example.com", "member").await;
    let hers = ann.token("script", "person").await;
    let invite = json!({ "emails": ["eve@example.com"], "role": "admin" });
    caleb.post("/invitations", invite.clone()).await;
    let cases = [
        (Method::Post, "/invitations", invite),
        (Method::Delete, "/invitations/eve@example.com", Value::Null),
        (Method::Patch, "/users/caleb", json!({ "role": "member" })),
        (Method::Patch, "/users/caleb", json!({ "name": "Someone" })),
        (Method::Patch, "/users/me", json!({ "role": "admin" })),
        (Method::Delete, "/users/caleb", Value::Null),
        (Method::Patch, "/workspace", json!({ "name": "Hers" })),
    ];
    for (method, path, body) in cases {
        for refused in [
            ann.request(method, path, body.clone()).await,
            hers.request(method, path, body.clone()).await,
        ] {
            assert_eq!(
                refused.unwrap_err().r#type,
                ProblemType::Forbidden,
                "{path}"
            );
        }
    }
    let rename = json!({ "username": "anna" });
    let refused = caleb
        .request(Method::Patch, "/users/ann", rename.clone())
        .await;
    assert_eq!(refused.unwrap_err().r#type, ProblemType::Forbidden);

    let renamed = hers.request(Method::Patch, "/users/me", rename).await;
    assert_eq!(renamed.unwrap()["username"], "anna");
    assert_eq!(caleb.get("/users/ann").await["username"], "anna");
    let taken = json!({ "username": "ann" });
    let taken = caleb
        .request(Method::Patch, "/users/me", taken)
        .await
        .unwrap_err();
    assert_eq!(taken.r#type, ProblemType::NameTaken);
    let other = caleb.invite(&server, "ann@example.org", "member").await;
    assert_eq!(other.get("/me").await["user"], "ann2");
    assert!(
        ann.request(Method::Delete, "/users/me", Value::Null)
            .await
            .is_ok()
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_token_does_what_its_kind_says(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    let person = caleb.token("script", "person").await;
    let agent = caleb.token("agent", "agent").await;
    let reader = caleb.token("reader", "read_only").await;

    let new = json!({ "name": "another", "kind": "person" });
    for token in [&person, &agent, &reader] {
        let refused = token.request(Method::Post, "/tokens", new.clone()).await;
        assert_eq!(refused.unwrap_err().r#type, ProblemType::Forbidden);
    }
    let taken = json!({ "name": "SCRIPT", "kind": "agent" });
    let taken = caleb
        .request(Method::Post, "/tokens", taken)
        .await
        .unwrap_err();
    assert_eq!(
        (taken.r#type, taken.existing.as_deref()),
        (ProblemType::NameTaken, Some("script"))
    );

    assert_eq!(reader.get("/me").await["token"]["kind"], "read_only");
    assert_eq!(reader.get("/issues").await["items"], json!([]));

    assert_eq!(
        agent.delete("/tokens/script").await.unwrap_err().r#type,
        ProblemType::Forbidden
    );
    agent.delete("/tokens/me").await.unwrap();
    let gone = agent.request(Method::Get, "/me", Value::Null).await;
    assert_eq!(gone.unwrap_err().r#type, ProblemType::Unauthenticated);
    person.delete("/tokens/reader").await.unwrap();

    let ann = caleb.invite(&server, "ann@example.com", "admin").await;
    let absent = ann
        .request(Method::Delete, "/tokens/script", Value::Null)
        .await;
    assert_eq!(absent.unwrap_err().r#type, ProblemType::NotFound);

    let late = json!({ "name": "late", "kind": "agent", "expiresAt": "2020-01-01T00:00:00Z" });
    let late = caleb
        .request(Method::Post, "/tokens", late)
        .await
        .unwrap_err();
    assert_eq!(
        (late.violations[0].field.as_str(), late.violations[0].code),
        ("expiresAt", FieldCode::InvalidValue)
    );
    let soon = jiff::Timestamp::now() + Duration::from_hours(1);
    let soon = json!({ "name": "soon", "kind": "agent", "expiresAt": soon });
    let made = caleb.post("/tokens", soon).await;
    let secret = made["secret"].as_str().unwrap().to_owned();
    let client = topos_api::Client::new(&server.url, Some(secret));
    let me = Call::<Value>::get(["me"]);
    assert!(client.send(&me).await.is_ok());
    let old = "update tokens set expires_at = now() where name = 'soon'";
    sqlx::query(old).execute(&server.owner).await.unwrap();
    assert!(client.send(&me).await.is_err());
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_admin_who_is_demoted_while_a_write_waits_does_not_get_it(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    // The write has passed as an admin's when it comes to the lock.
    let mut lock = server.owner.begin().await.unwrap();
    sqlx::raw_sql(
        "set local session_replication_role = replica;
         select from workspaces for update;
         update members set role = 'member'",
    )
    .execute(&mut *lock)
    .await
    .unwrap();
    let rename = tokio::spawn({
        let caleb = caleb.clone();
        let name = json!({ "name": "Renamed" });
        async move { caleb.request(Method::Patch, "/workspace", name).await }
    });
    let waiting = "select exists (select from pg_stat_activity
                   where datname = current_database() and wait_event_type = 'Lock')";
    let mut tries = world::TRIES;
    while !sqlx::query_scalar::<_, bool>(waiting)
        .fetch_one(&server.owner)
        .await
        .unwrap()
    {
        assert!(!rename.is_finished() && tries > 0, "it never waited");
        tries -= 1;
        tokio::time::sleep(world::LOOK).await;
    }
    lock.commit().await.unwrap();
    assert_eq!(
        rename.await.unwrap().unwrap_err().r#type,
        ProblemType::Forbidden,
        "the role from before the lock counted"
    );
    assert_eq!(caleb.get("/workspace").await["name"], "acme");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_cookie_writes_only_from_the_page_of_topos(owner: PgPool) {
    let server = Server::start(owner).await;
    let (agent, caleb) = acme(&server).await;
    agent.post("/labels", json!({ "name": "bug" })).await;
    let head = agent.head().await;
    let http = reqwest::Client::new();
    let label = json!({ "name": "forged" });
    let writes = [
        (reqwest::Method::POST, "/labels", &label),
        (reqwest::Method::PATCH, "/labels/bug", &label),
        (reqwest::Method::PATCH, "/workspace", &label),
        (reqwest::Method::DELETE, "/labels/bug", &Value::Null),
        (reqwest::Method::POST, "/files?name=x", &Value::Null),
        (reqwest::Method::DELETE, "/sessions/current", &Value::Null),
    ];
    // `none` is a typed address or a bookmark: it may read (`file.rs`) and not write.
    for site in [Some("none"), Some("same-site"), Some("cross-site"), None] {
        for (method, path, body) in &writes {
            let url = format!("{}/api/v1{path}", server.url);
            let mut forged = http
                .request(method.clone(), url)
                .header("cookie", &caleb.cookie)
                .header("topos-workspace", "acme");
            if let Some(site) = site {
                forged = forged.header("sec-fetch-site", site);
            }
            if !body.is_null() {
                forged = forged.json(body);
            }
            let answer = forged.send().await.unwrap();
            assert_eq!(answer.status(), 403, "{method} {path} from {site:?}");
        }
    }
    assert_eq!(agent.head().await, head);
    assert_eq!(caleb.get("/me").await["user"], "caleb");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn one_sign_in_opens_every_workspace_of_a_person(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    server.workspace("initech", "peter").await;
    let peter = server.sign_in("peter@initech.test").await.open("initech");
    let new = json!({ "emails": ["caleb@acme.test"], "role": "member" });
    peter.post("/invitations", new).await;
    server.mail_to("caleb@acme.test").await;
    let accept = json!({ "workspaceSlug": "initech", "name": "P" });
    let refused = peter
        .request(Method::Post, "/account/memberships", accept)
        .await;
    assert_eq!(refused.unwrap_err().violations[0].field, "workspaceSlug");

    let there = caleb.join("initech").await;
    for (tab, name) in [(&caleb, "in acme"), (&there, "in initech")] {
        tab.post("/labels", json!({ "name": name })).await;
        let labels = tab.get("/labels").await;
        assert_eq!(labels["items"].as_array().unwrap().len(), 1);
        assert_eq!(labels["items"][0]["name"], name);
    }

    let laptop = server.sign_in("caleb@acme.test").await;
    let everywhere = "/sessions/current?everywhere=true";
    laptop
        .request(Method::Delete, everywhere, Value::Null)
        .await
        .unwrap();
    let refused = caleb.request(Method::Get, "/me", Value::Null).await;
    assert_eq!(refused.unwrap_err().r#type, ProblemType::Unauthenticated);
    peter.get("/me").await;
    let old = "update sessions set last_used_at = now() - interval '31 days'";
    sqlx::query(old).execute(&server.owner).await.unwrap();
    let refused = peter.request(Method::Get, "/me", Value::Null).await;
    assert_eq!(refused.unwrap_err().r#type, ProblemType::Unauthenticated);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_invitation_ends_when_it_is_withdrawn_declined_or_old(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    let new = json!({ "emails": ["ann@example.com", "ann@example.com"], "role": "member" });
    let memberships = "/account/memberships";
    let accept = json!({ "workspaceSlug": "acme", "name": "Ann" });
    let not_invited = |problem: topos_api::Problem| {
        let wrong = &problem.violations[0];
        assert_eq!(wrong.field, "workspaceSlug");
        assert_eq!(wrong.code, FieldCode::UnknownReference);
    };
    assert_eq!(
        caleb.post("/invitations", new.clone()).await["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    server.mail_to("ann@example.com").await;
    let ann = server.sign_in("ann@example.com").await;

    let withdraw = "/invitations/Ann@example.com";
    caleb
        .request(Method::Delete, withdraw, Value::Null)
        .await
        .unwrap();
    let refused = ann.request(Method::Post, memberships, accept.clone()).await;
    not_invited(refused.unwrap_err());

    for role in ["member", "admin"] {
        let new = json!({ "emails": ["ann@example.com"], "role": role });
        caleb.post("/invitations", new).await;
        server.mail_to("ann@example.com").await;
    }
    assert_eq!(ann.get("/account").await["invitations"][0]["role"], "admin");
    let decline = "/account/invitations/acme";
    ann.request(Method::Delete, decline, Value::Null)
        .await
        .unwrap();
    assert_eq!(caleb.get("/invitations").await["items"], json!([]));

    caleb.post("/invitations", new).await;
    let old = "update invitations set expires_at = now()";
    sqlx::query(old).execute(&server.owner).await.unwrap();
    let refused = ann.request(Method::Post, memberships, accept).await;
    not_invited(refused.unwrap_err());
    assert_eq!(caleb.get("/invitations").await["items"], json!([]));

    let member = json!({ "emails": ["x@example.com", "caleb@acme.test"], "role": "member" });
    let refused = caleb.request(Method::Post, "/invitations", member).await;
    assert_eq!(refused.unwrap_err().violations[0].field, "emails[1]");
    assert_eq!(caleb.get("/invitations").await["items"], json!([]));
}
