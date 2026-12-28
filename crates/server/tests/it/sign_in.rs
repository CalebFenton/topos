//! Codes by mail, sessions, and what a cookie may do.

use std::sync::Arc;

use serde_json::{Value, json};
use sqlx::PgPool;
use topos_api::{Method, Problem, ProblemType};

use crate::people::acme;
use crate::world::{Browser, Server};

const EMAIL: &str = "caleb@acme.test";

pub async fn ask(server: &Server, email: &str) -> Result<Value, Problem> {
    let nobody = Browser::new(&server.url, "");
    let body = json!({ "email": email });
    nobody.request(Method::Post, "/sign-in-codes", body).await
}

/// Acme, and the id and the text of a code that was mailed to Caleb.
async fn with_code(owner: PgPool) -> (Arc<Server>, Value, String) {
    let server = Arc::new(Server::start(owner).await);
    server.acme().await;
    let id = ask(&server, EMAIL).await.unwrap()["id"].clone();
    let mail = server.mail_to(EMAIL).await;
    let code = mail.split_whitespace().next().unwrap().to_owned();
    (server, id, code)
}

async fn try_code(server: &Server, id: &Value, code: &str) -> u16 {
    let nobody = Browser::new(&server.url, "");
    let body = json!({ "id": id, "code": code });
    let answer = nobody.send(Method::Post, "/sessions", &body).await;
    answer.status().as_u16()
}

fn another(code: &str) -> &'static str {
    if code == "00000000" {
        "11111111"
    } else {
        "00000000"
    }
}

async fn is_signed_out(person: &Browser) {
    let refused = person.request(Method::Get, "/me", Value::Null).await;
    assert_eq!(refused.unwrap_err().r#type, ProblemType::Unauthenticated);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_sign_in_code_works_once(owner: PgPool) {
    let (server, id, code) = with_code(owner).await;
    assert_eq!(try_code(&server, &id, &code).await, 200);
    assert_eq!(try_code(&server, &id, &code).await, 422);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_sign_in_code_dies_after_five_wrong_tries(owner: PgPool) {
    let (server, id, code) = with_code(owner).await;
    for _ in 0..5 {
        assert_eq!(try_code(&server, &id, another(&code)).await, 422);
    }
    assert_eq!(try_code(&server, &id, &code).await, 422);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn twenty_tries_at_once_compare_a_sign_in_code_five_times(owner: PgPool) {
    let (server, id, code) = with_code(owner).await;
    let tries: Vec<_> = (0..20)
        .map(|_| {
            let (server, id, wrong) = (server.clone(), id.clone(), another(&code));
            tokio::spawn(async move { try_code(&server, &id, wrong).await })
        })
        .collect();
    for tried in tries {
        assert_eq!(tried.await.unwrap(), 422);
    }
    let compared = "select attempts from sign_in_codes order by created_at desc limit 1";
    let compared = sqlx::query_scalar::<_, i32>(compared).fetch_one(&server.owner);
    assert_eq!(compared.await.unwrap(), 5);
    assert_eq!(try_code(&server, &id, &code).await, 422);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_text_that_is_no_code_costs_no_try(owner: PgPool) {
    let (server, id, code) = with_code(owner).await;
    let nobody = Browser::new(&server.url, "");
    for _ in 0..5 {
        let short = json!({ "id": id, "code": "0000000" });
        let refused = nobody.request(Method::Post, "/sessions", short).await;
        let refused = refused.unwrap_err();
        assert_eq!(refused.violations[0].field, "code");
        assert_eq!(refused.violations[0].message, "Enter the 8-digit code.");
    }
    assert_eq!(try_code(&server, &id, &code).await, 200);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn sign_in_code_expiry_is_ten_minutes(owner: PgPool) {
    let (server, id, code) = with_code(owner).await;
    let old = "update sign_in_codes set created_at = now() - interval '601 seconds'";
    sqlx::query(old).execute(&server.owner).await.unwrap();
    assert_eq!(try_code(&server, &id, &code).await, 422);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_address_that_nobody_knows_gets_the_same_answer_and_no_mail(owner: PgPool) {
    let server = Server::start(owner).await;
    server.acme().await;
    let names = |answer: Value| -> Vec<_> { answer.as_object().unwrap().keys().cloned().collect() };
    let stranger = ask(&server, "eve@example.com").await.unwrap();
    let known = ask(&server, EMAIL).await.unwrap();
    assert_eq!(names(stranger), names(known));
    // Mail goes out in order, so hers would be here.
    server.mail_to(EMAIL).await;
    assert_eq!(server.take_mail("eve@example.com"), None);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_address_gets_four_codes_at_a_time_whether_known_or_not(owner: PgPool) {
    let server = Server::start(owner).await;
    server.acme().await;
    for email in [EMAIL, "eve@example.com"] {
        for _ in 0..4 {
            ask(&server, email).await.unwrap();
        }
        let problem = ask(&server, email).await.unwrap_err();
        assert_eq!(problem.r#type, ProblemType::RateLimited);
        assert!(problem.retry_after.unwrap() > 500);
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn sign_in_tries_are_limited_for_each_ip_address(owner: PgPool) {
    let limits = topos_server::Limits {
        sign_ins: 1.try_into().unwrap(),
        ..topos_server::Limits::default()
    };
    let server = Server::with_limits(owner, limits).await;
    for (address, status) in [("192.0.2.1", 422), ("192.0.2.1", 429), ("192.0.2.2", 422)] {
        let tried = reqwest::Client::new()
            .post(format!("{}/api/v1/sessions", server.url))
            .header("X-Real-IP", address)
            .json(&json!({}))
            .send();
        assert_eq!(tried.await.unwrap().status(), status, "{address}");
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn one_session_opens_every_workspace_of_a_person(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    server.workspace("initech", "peter").await;
    let peter = server.sign_in("peter@initech.test").await.open("initech");
    let new = json!({ "emails": [EMAIL], "role": "member" });
    peter.post("/invitations", new).await;
    let there = caleb.join("initech").await;
    for (tab, name) in [(&caleb, "in acme"), (&there, "in initech")] {
        tab.post("/labels", json!({ "name": name })).await;
        let labels = tab.get("/labels").await;
        assert_eq!(labels["items"].as_array().unwrap().len(), 1);
        assert_eq!(labels["items"][0]["name"], name);
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_person_signs_out_here_or_everywhere(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, desk) = acme(&server).await;
    let caleb = async || server.sign_in(EMAIL).await.open("acme");
    let (laptop, phone) = (caleb().await, caleb().await);
    server.workspace("initech", "peter").await;
    let peter = server.sign_in("peter@initech.test").await.open("initech");
    let end = "/sessions/current";
    phone
        .request(Method::Delete, end, Value::Null)
        .await
        .unwrap();
    is_signed_out(&phone).await;
    desk.get("/me").await;
    let everywhere = "/sessions/current?everywhere=true";
    let ended = laptop.request(Method::Delete, everywhere, Value::Null);
    ended.await.unwrap();
    is_signed_out(&laptop).await;
    is_signed_out(&desk).await;
    peter.get("/me").await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn session_expiry_is_30_days_after_its_last_use(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    let unused_for = async |days: i32| {
        let old = "update sessions set last_used_at = now() - make_interval(days => $1)";
        let old = sqlx::query(old).bind(days).execute(&server.owner);
        old.await.unwrap();
    };
    unused_for(29).await;
    caleb.get("/me").await;
    unused_for(31).await;
    is_signed_out(&caleb).await;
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
