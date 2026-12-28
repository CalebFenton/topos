use std::time::{Duration, SystemTime};

use reqwest::header::HeaderMap;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use topos_api::{File, FileId, Method, Problem, ProblemType, SyncEvent};
use topos_server::{Limits, StorageLimits};

use crate::acme::a_month_later;
use crate::world::{self, Agent, Browser, Server};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nand what follows";

fn content(server: &Server, file: FileId) -> reqwest::RequestBuilder {
    let url = format!("{}/api/v1/files/{file}/content", server.url);
    reqwest::Client::new().get(url)
}

async fn read(server: &Server, agent: &Agent, file: FileId) -> (u16, HeaderMap, Vec<u8>) {
    let answer = content(server, file).bearer_auth(&agent.token).send().await;
    let answer = answer.unwrap();
    let (status, headers) = (answer.status().as_u16(), answer.headers().clone());
    (status, headers, answer.bytes().await.unwrap().to_vec())
}

async fn status(server: &Server, agent: &Agent, file: &File) -> u16 {
    read(server, agent, file.id).await.0
}

async fn comment(agent: &Agent, issue: &str, file: &File) -> String {
    let body = json!({ "body": format!("See {}", file.markdown) });
    let made = agent.post(&format!("/issues/{issue}/comments"), body).await;
    made["id"].as_str().unwrap().to_owned()
}

async fn files(agent: &Agent, issue: &str) -> Vec<String> {
    let context = agent.get(&format!("/issues/{issue}/context")).await;
    let files = context["files"].as_array().unwrap().iter();
    files
        .map(|file| file["name"].as_str().unwrap().to_owned())
        .collect()
}

/// Backdate file mtimes past `YOUNG` before pruning and sweeping.
async fn clean_up(server: &Server) {
    let then = SystemTime::now() - Duration::from_hours(2);
    for path in server.files.all() {
        let file = std::fs::File::options().append(true).open(path).unwrap();
        file.set_modified(then).unwrap();
    }
    server.store.prune().await.unwrap();
    server.disk.sweep(&server.store).await.unwrap();
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn nothing_that_a_file_says_of_itself_makes_it_run(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let html = b"<!doctype html><script>alert(document.cookie)</script>";
    let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>";
    let both = b"\x89PNG\r\n\x1a\n<script>alert(1)</script>";
    let cases: [(&str, &[u8], &str, &str); 6] = [
        ("shot.png", PNG, "image/png", "inline"),
        ("page.html", html, "text/plain; charset=utf-8", "inline"),
        ("lies.png", html, "text/plain; charset=utf-8", "inline"),
        ("drawing.svg", svg, "text/plain; charset=utf-8", "inline"),
        ("both.html", both, "image/png", "inline"),
        (
            "a \"b\";\u{e9}.zip",
            b"PK\x03\x04\0\0",
            "application/octet-stream",
            "attachment",
        ),
    ];
    for (name, bytes, content_type, how) in cases {
        let file = agent.upload(name, bytes).await.unwrap();
        assert_eq!(file.name, name);
        assert_eq!(usize::try_from(file.size).unwrap(), bytes.len());
        let (status, headers, body) = read(&server, &agent, file.id).await;
        assert_eq!((status, body.as_slice()), (200, bytes), "{name}");
        assert_eq!(headers["content-type"], content_type, "{name}");
        assert_eq!(headers["x-content-type-options"], "nosniff");
        let policy = headers["content-security-policy"].to_str().unwrap();
        assert!(policy.starts_with("default-src 'none'") && policy.ends_with("sandbox"));
        let saved = headers["content-disposition"].to_str().unwrap();
        assert!(saved.starts_with(&format!("{how}; ")), "{name}: {saved}");
        assert!(!saved.contains('"'), "{saved}");
        assert_eq!(headers["cache-control"], "private, no-cache");
        let again = content(&server, file.id)
            .bearer_auth(&agent.token)
            .header("if-modified-since", &headers["last-modified"]);
        assert_eq!(again.send().await.unwrap().status(), 304);
    }
}

/// With limits in bytes for one file and for all files of a workspace.
async fn with_storage(owner: PgPool, per_file: u64, per_workspace: u64) -> (Server, Agent) {
    let storage = StorageLimits {
        per_file,
        per_workspace,
    };
    let many = 1_000_000.try_into().unwrap();
    let limits = Limits {
        per_second: many,
        burst: many,
        sign_ins: many,
    };
    let server = Server::with(owner, limits, storage).await;
    let agent = server.acme().await;
    (server, agent)
}

/// The start of an upload as it goes over the wire.
async fn begin_upload(server: &Server, agent: &Agent, length: &str) -> tokio::net::TcpStream {
    let host = server.url.replace("http://", "");
    let head = format!(
        "POST /api/v1/files?name=a.log HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {}\r\n\
         Content-Type: application/octet-stream\r\nConnection: close\r\n{length}\r\n\r\n",
        agent.token
    );
    let mut connection = tokio::net::TcpStream::connect(host).await.unwrap();
    connection.write_all(head.as_bytes()).await.unwrap();
    connection
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_file_up_to_the_limit_is_kept_and_a_larger_one_is_not(owner: PgPool) {
    let (server, agent) = with_storage(owner, 1000, u64::MAX).await;
    let problem = agent.upload("a.log", &[b'x'; 1001]).await.unwrap_err();
    assert_eq!(problem.r#type, ProblemType::TooLarge);
    assert!(problem.detail.contains("1000"), "{}", problem.detail);
    assert_eq!(server.files.all().len(), 0);
    let whole = agent.upload("a.log", &[b'x'; 1000]).await.unwrap();
    assert_eq!(whole.size, 1000);
    let empty = agent.upload("empty.log", b"").await.unwrap();
    assert_eq!(read(&server, &agent, empty.id).await.2, b"");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_file_name_is_no_path(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    for name in ["../a", "a\\b", "a\nb", " ", &"x".repeat(256)] {
        let mut call = File::upload("x".try_into().unwrap(), Vec::new());
        call.path = format!("/files?name={}", topos_api::percent_encoded(name));
        let refused = agent.send(call).await.unwrap_err();
        assert_eq!(refused.violations[0].field, "name", "{name}");
    }
    assert!(!server.files.0.join("a").exists());
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_upload_says_its_length_and_sends_bytes(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let mut chunked = begin_upload(&server, &agent, "Transfer-Encoding: chunked").await;
    chunked.write_all(b"3\r\nabc\r\n0\r\n\r\n").await.unwrap();
    let mut answer = String::new();
    chunked.read_to_string(&mut answer).await.unwrap();
    assert!(answer.starts_with("HTTP/1.1 400"), "{answer}");
    assert!(answer.contains("Content-Length"), "{answer}");
    let typed = reqwest::Client::new().post(format!("{}/api/v1/files?name=a", server.url));
    let typed = typed.bearer_auth(&agent.token);
    let typed = typed.header("content-type", "text/html").body("x").send();
    assert_eq!(typed.await.unwrap().status(), 415);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_upload_that_is_cut_leaves_nothing(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let mut cut = begin_upload(&server, &agent, "Content-Length: 900").await;
    cut.write_all(&[b'x'; 500]).await.unwrap();
    until(|| server.files.0.exists() && server.files.all().len() == 1).await;
    drop(cut);
    until(|| server.files.all().is_empty()).await;
}

async fn until(so: impl Fn() -> bool) {
    for _ in 0..world::TRIES {
        if so() {
            return;
        }
        tokio::time::sleep(world::LOOK).await;
    }
    panic!("it did not happen in two minutes");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn idempotency_key_makes_one_file_of_an_upload_that_is_sent_again(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let upload = |name: &str, bytes: &[u8]| {
        let call = File::upload(name.try_into().unwrap(), bytes.to_vec());
        agent.send(call.key("one"))
    };
    let first = upload("a.log", b"one").await.unwrap();
    assert_eq!(upload("a.log", b"one").await.unwrap(), first);
    for (name, bytes) in [("a.log", b"two"), ("b.log", b"one")] {
        let other = upload(name, bytes).await.unwrap_err();
        assert_eq!(other.r#type, ProblemType::IdempotencyKeyReused);
    }
    let rows: i64 = sqlx::query_scalar("select count(*) from files")
        .fetch_one(&server.owner)
        .await
        .unwrap();
    assert_eq!(rows, 1);
    assert_eq!(server.files.all().len(), 1);
    clean_up(&server).await;
    assert_eq!(read(&server, &agent, first.id).await.2, b"one");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn file_quota_is_of_all_files_of_a_workspace(owner: PgPool) {
    let (server, agent) = with_storage(owner, 10, 10).await;
    let other = server.workspace("other", "ann").await;
    agent.upload("six.log", b"6 byte").await.unwrap();
    let refused = agent.upload("five.log", b"12345").await.unwrap_err();
    assert_eq!(refused.r#type, ProblemType::TooLarge);
    assert!(refused.detail.contains("10 bytes"), "{}", refused.detail);
    assert_eq!(server.files.all().len(), 1);
    other.upload("ten.log", b"0123456789").await.unwrap();
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn file_quota_does_not_stop_the_answer_to_an_upload_that_is_sent_again(owner: PgPool) {
    let (_server, agent) = with_storage(owner, 10, 10).await;
    let six = || File::upload("six.log".try_into().unwrap(), b"6 byte".to_vec());
    let first = agent.send(six().key("one")).await.unwrap();
    assert_eq!(agent.send(six().key("one")).await.unwrap(), first);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn file_quota_holds_for_uploads_at_once(owner: PgPool) {
    let (_server, agent) = with_storage(owner, 10, 5).await;
    let two = || agent.upload("2", b"xx");
    let (a, b, c) = tokio::join!(two(), two(), two());
    let kept = [a, b, c].iter().filter(|answer| answer.is_ok()).count();
    assert_eq!(kept, 2);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn file_quota_counts_the_trash_until_it_is_erased(owner: PgPool) {
    let (server, agent) = with_storage(owner, 10, 10).await;
    let first = agent.upload("six.log", b"6 byte").await.unwrap();
    agent.delete(&format!("/files/{}", first.id)).await.unwrap();
    clean_up(&server).await;
    assert!(agent.upload("six.log", b"6 byte").await.is_err());
    a_month_later(&server.owner).await;
    clean_up(&server).await;
    agent.upload("six.log", b"6 byte").await.unwrap();
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn only_a_member_reads_a_file(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let zebra = server.workspace("zebra-space", "zebra").await;
    let file = agent.upload("secret.png", PNG).await.unwrap();
    assert_eq!(status(&server, &zebra, &file).await, 404);
    zebra
        .post("/teams", json!({ "key": "ZEB", "name": "Z" }))
        .await;
    let named = json!({ "team": "ZEB", "title": "x", "description": file.markdown });
    zebra.post("/issues", named).await;
    assert_eq!(files(&zebra, "ZEB-1").await.len(), 0);

    let caleb = server.sign_in("caleb@acme.test").await.open("acme");
    let ann = caleb.invite(&server, "ann@example.com", "member").await;
    let anns_agent = ann.token("claude", "agent").await;
    assert_eq!(status(&server, &anns_agent, &file).await, 200);
    let address = File::address(file.id, "acme");
    let picture = |address: &str, cookie: &str, site: &str| {
        let request = reqwest::Client::new().get(format!("{}{address}", server.url));
        let request = request.header("cookie", cookie);
        let request = request.header("sec-fetch-site", site).send();
        async { request.await.unwrap().status().as_u16() }
    };
    let cookie = ann.cookie.clone();
    assert_eq!(picture(&address, &cookie, "same-origin").await, 200);
    assert_eq!(picture(&address, &cookie, "none").await, 200);
    for site in ["cross-site", "same-site"] {
        assert_eq!(picture(&address, &cookie, site).await, 403, "{site}");
    }
    assert_eq!(picture(&address, "", "same-origin").await, 401);
    let elsewhere = File::address(file.id, "zebra-space");
    assert_eq!(picture(&elsewhere, &cookie, "same-origin").await, 403);

    let removed = caleb.request(Method::Delete, "/users/ann@example.com", Value::Null);
    removed.await.unwrap();
    assert_eq!(picture(&address, &cookie, "same-origin").await, 403);
    assert_eq!(status(&server, &anns_agent, &file).await, 401);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_file_goes_with_the_last_text_that_named_it(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let [one, two] = agent.issues(["one", "two"]).await;
    let upload = async |name: &str| agent.upload(name, name.as_bytes()).await.unwrap();
    let (described, said, shared) = (upload("a").await, upload("b").await, upload("c").await);
    let path = format!("/issues/{one}");
    let text = json!({ "description": described.markdown });
    agent.patch(&path, text).await.unwrap();
    let text = json!({ "description": "Nothing.", "descriptionVersion": 2 });
    agent.patch(&path, text).await.unwrap();
    let first = comment(&agent, &one, &said).await;
    comment(&agent, &one, &shared).await;
    comment(&agent, &two, &shared).await;
    assert_eq!(files(&agent, &one).await, ["a", "b", "c"]);
    assert_eq!(files(&agent, &two).await, ["c"]);

    let edited = json!({ "body": "Nothing." });
    let comment = format!("/comments/{first}");
    agent.patch(&comment, edited).await.unwrap();
    clean_up(&server).await;
    assert_eq!(status(&server, &agent, &said).await, 200);
    agent.delete(&comment).await.unwrap();
    assert_eq!(files(&agent, &one).await, ["a", "c"]);
    agent.delete(&path).await.unwrap();
    clean_up(&server).await;
    // A comment and an issue in the trash still show their files.
    for file in [&said, &described] {
        assert_eq!(status(&server, &agent, file).await, 200);
    }
    a_month_later(&server.owner).await;
    clean_up(&server).await;
    for file in [&said, &described] {
        assert_eq!(status(&server, &agent, file).await, 404);
    }
    assert_eq!(status(&server, &agent, &shared).await, 200);
    assert_eq!(server.files.all().len(), 1);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_text_names_a_file_in_capitals_too(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let upload = async |name: &str| {
        let file = agent.upload(name, b"x").await.unwrap();
        format!("/Files/{}", file.id.to_string().to_uppercase())
    };
    let (described, planned, said) = (upload("a").await, upload("b").await, upload("c").await);
    let issue = json!({ "team": "ENG", "title": "one", "description": described });
    agent.post("/issues", issue).await;
    let project = json!({ "name": "P", "teams": ["ENG"], "description": planned });
    agent.post("/projects", project).await;
    let comment = json!({ "body": said });
    agent.post("/issues/ENG-1/comments", comment).await;
    assert_eq!(files(&agent, "ENG-1").await, ["a", "c"]);
    let later = "update files set created_at = created_at - interval '31 days'";
    sqlx::query(later).execute(&server.owner).await.unwrap();
    clean_up(&server).await;
    assert_eq!(server.files.all().len(), 3);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_write_that_leaves_the_text_does_not_look_for_files_again(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let file = agent.upload("a", b"x").await.unwrap();
    let new = json!({ "team": "ENG", "title": "one", "description": file.markdown });
    agent.post("/issues", new).await;
    let notes = async |sql: &'static str| {
        let sql = format!("begin; set local session_replication_role = replica; {sql}; commit");
        let sql = sqlx::raw_sql(sqlx::AssertSqlSafe(sql));
        sql.execute(&server.owner).await.unwrap();
    };
    // Without its note, the file is of the issue again only when something writes the note.
    notes("delete from file_uses").await;
    let status = json!({ "status": "Done", "title": "two" });
    agent.patch("/issues/ENG-1", status).await.unwrap();
    assert_eq!(files(&agent, "ENG-1").await.len(), 0);
    let text = format!("{} again", file.markdown);
    let text = json!({ "description": text, "descriptionVersion": 1 });
    agent.patch("/issues/ENG-1", text).await.unwrap();
    assert_eq!(files(&agent, "ENG-1").await, ["a"]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_merge_and_a_project_hold_their_files(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let [stays, goes] = agent.issues(["stays", "goes"]).await;
    let upload = async |name: &str| agent.upload(name, name.as_bytes()).await.unwrap();
    let (described, said, planned) = (upload("a").await, upload("b").await, upload("c").await);
    let text = json!({ "description": described.markdown });
    agent.patch(&format!("/issues/{goes}"), text).await.unwrap();
    comment(&agent, &goes, &said).await;
    let into = json!({ "into": stays });
    agent.post(&format!("/issues/{goes}/merge"), into).await;
    assert_eq!(files(&agent, &stays).await, ["a", "b"]);

    let project = json!({ "name": "P", "teams": ["ENG"], "description": planned.markdown });
    agent.post("/projects", project).await;
    clean_up(&server).await;
    assert_eq!(server.files.all().len(), 3);
    agent.delete("/projects/P").await.unwrap();
    clean_up(&server).await;
    assert_eq!(status(&server, &agent, &planned).await, 404);
    assert_eq!(server.files.all().len(), 2);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_file_that_no_text_named_goes_after_30_days(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let [issue] = agent.issues(["one"]).await;
    let upload = async |name: &str| agent.upload(name, b"x").await.unwrap();
    let (used, unused, deleted) = (upload("a").await, upload("b").await, upload("c").await);
    comment(&agent, &issue, &used).await;
    clean_up(&server).await;
    assert_eq!(server.files.all().len(), 3);
    sqlx::query("update files set created_at = created_at - interval '31 days'")
        .execute(&server.owner)
        .await
        .unwrap();
    let deleted = format!("/files/{}", deleted.id);
    agent.delete(&deleted).await.unwrap();
    let head = agent.head().await;
    clean_up(&server).await;
    assert_eq!(status(&server, &agent, &used).await, 200);
    assert_eq!(status(&server, &agent, &unused).await, 404);
    let page = agent.changes_after(head).await;
    let erased = page["items"].as_array().unwrap();
    assert_eq!(erased.len(), 1);
    assert_eq!(erased[0]["id"], unused.id.to_string());
    // The trash keeps what somebody deleted for its own 30 days.
    agent.post(&format!("{deleted}/restore"), Value::Null).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_deleted_and_a_restored_file_is_a_change_of_each_issue_that_named_it(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let [described, said, other] = agent.issues(["described", "said", "other"]).await;
    let file = agent.upload("secret.log", b"x").await.unwrap();
    let text = json!({ "description": file.markdown });
    let path = format!("/issues/{described}");
    agent.patch(&path, text).await.unwrap();
    comment(&agent, &described, &file).await;
    comment(&agent, &said, &file).await;
    let (head, before) = (agent.head().await, agent.updated(&said).await);
    let quiet = agent.updated(&other).await;

    let path = format!("/files/{}", file.id);
    let of = |row: &Value| [&row["issue"], &row["object"], &row["op"]].map(Value::to_string);
    let rows = |op: &str| {
        let row = |issue: &str| [issue, "file", op].map(|word| format!("\"{word}\""));
        [row(&described), row(&said)]
    };
    for _ in 0..2 {
        agent.delete(&path).await.unwrap();
    }
    let page = agent.changes_after(head).await;
    let gone = page["items"].as_array().unwrap();
    assert_eq!(gone.iter().map(of).collect::<Vec<_>>(), rows("trash"));
    assert_eq!(gone[0]["id"], file.id.to_string());
    assert_eq!(gone[0]["handle"], "secret.log");
    assert_ne!(agent.updated(&said).await, before);
    assert_eq!(files(&agent, &described).await.len(), 0);
    let answer = content(&server, file.id).bearer_auth(&agent.token).send();
    let refused: Problem = answer.await.unwrap().json().await.unwrap();
    assert_eq!(refused.r#type, ProblemType::NotFound);
    assert!(
        refused.detail.contains(&format!("{path}/restore")),
        "{refused}"
    );

    let head = agent.head().await;
    for _ in 0..2 {
        let restored = agent.post(&format!("{path}/restore"), Value::Null).await;
        assert_eq!(restored, json!(file));
    }
    let page = agent.changes_after(head).await;
    let back = page["items"].as_array().unwrap();
    assert_eq!(back.iter().map(of).collect::<Vec<_>>(), rows("restore"));
    assert_eq!(read(&server, &agent, file.id).await.2, b"x");
    assert_eq!(files(&agent, &said).await, ["secret.log"]);
    assert_eq!(agent.updated(&other).await, quiet);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn its_uploader_or_an_admin_deletes_a_file(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let [issue] = agent.issues(["one"]).await;
    let caleb = server.sign_in("caleb@acme.test").await.open("acme");
    let ann = caleb.invite(&server, "ann@example.com", "member").await;
    let ann = ann.token("claude", "agent").await;
    let delete = async |by: &Agent, file: &File| by.delete(&format!("/files/{}", file.id)).await;

    let mine = ann.upload("a", b"a").await.unwrap();
    comment(&ann, &issue, &mine).await;
    let refused: Problem = delete(&agent, &mine).await.unwrap_err();
    assert_eq!(refused.r#type, ProblemType::Forbidden);
    delete(&ann, &mine).await.unwrap();
    assert_eq!(status(&server, &agent, &mine).await, 404);
    assert_eq!(files(&agent, &issue).await.len(), 0);
    let restore = format!("/files/{}/restore", mine.id);
    let refused = agent.request(Method::Post, &restore, Value::Null).await;
    assert_eq!(refused.unwrap_err().r#type, ProblemType::Forbidden);
    ann.post(&restore, Value::Null).await;
    assert_eq!(status(&server, &agent, &mine).await, 200);
    delete(&ann, &mine).await.unwrap();

    let theirs = ann.upload("b", b"b").await.unwrap();
    let path = format!("/files/{}", theirs.id);
    let by_admin: &Browser = &caleb;
    let deleted = by_admin.request(Method::Delete, &path, Value::Null).await;
    deleted.unwrap();
    assert_eq!(status(&server, &ann, &theirs).await, 404);
    clean_up(&server).await;
    assert_eq!(server.files.all().len(), 2);
    a_month_later(&server.owner).await;
    clean_up(&server).await;
    assert_eq!(server.files.all().len(), 0);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_log_has_the_trash_of_a_file_that_no_issue_names(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let [issue] = agent.issues(["one"]).await;
    let upload = async |name: &str| agent.upload(name, b"x").await.unwrap();
    let (planned, loose, both) = (upload("a").await, upload("b").await, upload("c").await);
    let text = format!("{} {}", planned.markdown, both.markdown);
    let project = json!({ "name": "P", "teams": ["ENG"], "description": text });
    agent.post("/projects", project).await;
    comment(&agent, &issue, &both).await;
    let head = agent.head().await;

    for file in [&planned, &loose, &both] {
        let path = format!("/files/{}", file.id);
        agent.delete(&path).await.unwrap();
        agent.post(&format!("{path}/restore"), Value::Null).await;
        agent.delete(&path).await.unwrap();
    }
    a_month_later(&server.owner).await;
    clean_up(&server).await;
    let page = agent.changes_after(head).await;
    let rows = page["items"].as_array().unwrap().iter();
    let rows: Vec<_> = rows
        .map(|row| [&row["handle"], &row["op"], &row["issue"]].map(Value::clone))
        .collect();
    let of = |file: &str, issue: &Value| {
        let row = |op: &str| [json!(file), json!(op), issue.clone()];
        ["trash", "restore", "trash", "delete"].map(row)
    };
    let mut expected: Vec<_> = [("a", Value::Null), ("b", Value::Null), ("c", json!(issue))]
        .iter()
        .flat_map(|(file, issue)| of(file, issue))
        .collect();
    let sorted = |mut rows: Vec<[Value; 3]>| {
        // A stable sort: the rows of one file stay in their order.
        rows.sort_by_key(|[file, ..]| file.to_string());
        rows
    };
    expected = sorted(expected);
    assert_eq!(sorted(rows), expected);

    // No file is among the names that every browser holds, so none loads them again.
    let mut stream = agent.client.open(&SyncEvent::stream(head)).await.unwrap();
    let first = stream.chunk().await.unwrap().unwrap();
    let Ok(SyncEvent::Rows { seq, rows }) = serde_json::from_slice(&first) else {
        panic!("{first:?}");
    };
    assert_eq!(seq, agent.head().await);
    assert!(rows.names.is_none());
    assert_eq!(rows.issues.len(), 1);
}
