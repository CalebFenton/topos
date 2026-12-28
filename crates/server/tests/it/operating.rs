use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sqlx::PgPool;
use tokio_util::sync::CancellationToken;
use topos_api::{Problem, ProblemType};
use topos_server::{Disk, Mail, StorageLimits};

use crate::world::mails::Mood;
use crate::world::{self, Server};

#[tokio::test]
async fn without_a_database_only_health_answers() {
    let nowhere = "postgres://nobody@127.0.0.1:1/none".parse().unwrap();
    let store =
        topos_server::store::Store::new(nowhere, 16, "https://topos.test", Duration::from_secs(1));
    let web = Path::new("/nonexistent");
    let mail = Mail::new(
        "log",
        "topos@topos.test".parse().unwrap(),
        Duration::from_secs(1),
    )
    .unwrap();
    // Nobody writes the telemetry, which no request notices.
    let (app, _) = topos_server::router(
        store,
        world::model(),
        mail,
        Disk::new(
            "/nonexistent".into(),
            StorageLimits {
                per_file: 1,
                per_workspace: 1,
            },
        ),
        topos_server::Limits::default(),
        web,
        CancellationToken::new(),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(axum::serve(listener, app).into_future());

    let http = reqwest::Client::new();
    let alive = http.get(format!("{url}/health")).send().await.unwrap();
    assert_eq!(alive.status(), 200);
    for path in ["/ready", "/api/v1/labels"] {
        let answer = http
            .get(format!("{url}{path}"))
            .bearer_auth("t")
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), 503, "{path}");
        let problem: Problem = answer.json().await.unwrap();
        assert_eq!(problem.r#type, ProblemType::Unavailable);
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn what_no_handler_answers_is_a_problem_too(owner: PgPool) {
    let server = Server::start(owner).await;
    let http = reqwest::Client::new();
    let wrong_method = http
        .delete(format!("{}/api/v1/labels", server.url))
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_method.status(), 405);
    assert!(
        wrong_method.headers()["allow"]
            .to_str()
            .unwrap()
            .contains("POST")
    );
    assert_eq!(
        wrong_method.json::<Problem>().await.unwrap().r#type,
        ProblemType::MethodNotAllowed
    );
    for path in [
        "/api/v1/nothing",
        "/api",
        "/api/v2/labels",
        "/assets/old.wasm",
    ] {
        let unknown = http
            .get(format!("{}{path}", server.url))
            .send()
            .await
            .unwrap();
        assert_eq!(unknown.status(), 404, "{path}");
        assert_eq!(
            unknown.json::<Problem>().await.unwrap().r#type,
            ProblemType::NotFound
        );
    }
    let mut tries = world::TRIES;
    loop {
        let ready = http
            .get(format!("{}/ready", server.url))
            .send()
            .await
            .unwrap();
        if ready.status() == 200 {
            break;
        }
        tries -= 1;
        assert!(tries > 0, "{}", ready.text().await.unwrap());
        tokio::time::sleep(world::LOOK).await;
    }
}

/// Ends with the test, also when that fails: a server that lives on holds the output of the test
/// open, and whoever reads that waits for ever.
pub struct Running(pub Child);

impl Drop for Running {
    fn drop(&mut self) {
        // It may have ended by itself.
        _ = self.0.kill();
        _ = self.0.wait();
    }
}

pub fn serve(
    owner: &PgPool,
    seeded: &Server,
) -> (
    Running,
    impl Iterator<Item = std::io::Result<String>>,
    String,
) {
    serve_with(owner, seeded, Path::new("../../.model"))
}

fn serve_with(
    owner: &PgPool,
    seeded: &Server,
    model: &Path,
) -> (
    Running,
    impl Iterator<Item = std::io::Result<String>>,
    String,
) {
    let database = owner.connect_options().get_database().unwrap().to_owned();
    let login = std::env::var("DATABASE_URL").unwrap();
    let host = login
        .rsplit_once('@')
        .unwrap()
        .1
        .rsplit_once('/')
        .unwrap()
        .0
        .to_owned();
    let process = Command::new(std::env::var("CARGO_BIN_EXE_topos-server").unwrap())
        .arg("serve")
        .env(
            "TOPOS_DATABASE_URL",
            format!("postgres://topos_app:topos@{host}/{database}"),
        )
        .env("TOPOS_LISTEN", "127.0.0.1:0")
        .env("TOPOS_PUBLIC_URL", "https://topos.test")
        .env("TOPOS_WEB_DIR", "/nonexistent")
        .env("TOPOS_MODEL_DIR", model)
        .env("TOPOS_FILES_DIR", &seeded.files.0)
        .env("TOPOS_MAIL_URL", &seeded.mails.url)
        .env("TOPOS_MAIL_DELAY", "1")
        .env("TOPOS_MAIL_FROM", "topos@topos.test")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut process = Running(process);
    let mut log = BufReader::new(process.0.stdout.take().unwrap()).lines();
    // Skip any startup log lines emitted before the listening address.
    let address = log.find_map(|line| {
        let line: Value = serde_json::from_str(&line.unwrap()).unwrap();
        line["fields"]["address"].as_str().map(str::to_owned)
    });
    let url = format!("http://{}", address.unwrap());
    (process, log, url)
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn sigterm_ends_waits_and_finishes_writes(owner: PgPool) {
    let seeded = Server::start(owner.clone()).await;
    let agent = seeded.acme().await;
    let (mut process, log, url) = serve(&owner, &seeded);

    let mut lock = owner.begin().await.unwrap();
    sqlx::query("select from workspaces for update")
        .execute(&mut *lock)
        .await
        .unwrap();
    let http = reqwest::Client::new();
    let send =
        |request: reqwest::RequestBuilder| tokio::spawn(request.bearer_auth(&agent.token).send());
    let head = agent.head().await;
    let wait = send(http.get(format!("{url}/api/v1/changes?after={head}&wait=30")));
    let stream = send(http.get(format!("{url}/api/v1/sync/stream?after={head}")));
    let label = json!({ "name": "written while stopping" });
    let write = send(http.post(format!("{url}/api/v1/labels")).json(&label));
    tokio::time::sleep(Duration::from_millis(500)).await;

    let stopped = Instant::now();
    let id = process.0.id().to_string();
    assert!(
        Command::new("kill")
            .args(["-TERM", &id])
            .status()
            .unwrap()
            .success()
    );
    let waited = wait.await.unwrap().unwrap();
    assert_eq!(waited.status(), 200);
    assert_eq!(waited.json::<Value>().await.unwrap()["items"], json!([]));
    let stream = stream.await.unwrap().unwrap().text().await.unwrap();
    assert_eq!(stream.lines().count(), 1);
    // Bound against wait=30 rather than a speed guess to prove SIGTERM ended the wait.
    assert!(
        stopped.elapsed() < Duration::from_secs(30),
        "the wait ran to its end"
    );
    assert!(!write.is_finished());
    lock.rollback().await.unwrap();
    assert_eq!(write.await.unwrap().unwrap().status(), 201);
    assert!(process.0.wait().unwrap().success());
    agent
        .patch(
            "/labels/written%20while%20stopping",
            json!({ "color": "#000000" }),
        )
        .await
        .unwrap();

    let lines: Vec<_> = log.map(Result::unwrap).collect();
    let line = lines
        .iter()
        .find(|line| line.contains("\"method\":\"POST\""))
        .unwrap();
    assert!(
        line.contains("\"status_code\":201") && line.contains("\"http_route\":\"/api/v1/labels\"")
    );
    let all = lines.join("\n");
    assert!(!all.contains(&agent.token) && !all.contains("written while") && !all.contains('@'));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_server_that_stops_mails_nothing_twice(owner: PgPool) {
    let seeded = Server::start(owner.clone()).await;
    let agent = seeded.acme().await;
    sqlx::raw_sql(
        "begin; set local session_replication_role = replica;
         update members set email_notifications = true; commit",
    )
    .execute(&owner)
    .await
    .unwrap();
    agent.issues(["Which one?"]).await;
    let ask = json!({ "body": "@caleb, which one?" });
    agent.post("/issues/ENG-1/comments", ask).await;
    seeded.mails.is(Mood::Slow);
    let (mut process, _log, _) = serve(&owner, &seeded);
    assert!(
        seeded
            .mail_to("caleb@acme.test")
            .await
            .contains("which one?")
    );
    let id = process.0.id().to_string();
    let killed = Command::new("kill").args(["-TERM", &id]).status();
    assert!(killed.unwrap().success());
    // Give an uncoordinated shutdown time to exit prematurely before releasing SMTP.
    tokio::time::sleep(Duration::from_millis(500)).await;
    seeded.mails.is(Mood::Answers);
    // Wait off-thread because the test SMTP server runs on this tokio thread.
    let ended = tokio::task::spawn_blocking(move || process.0.wait().unwrap());
    assert!(ended.await.unwrap().success());
    let noted = sqlx::query_scalar::<_, bool>("select mail_done from notifications");
    assert!(noted.fetch_one(&owner).await.unwrap(), "it comes again");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_server_closes_a_cycle_that_is_over(owner: PgPool) {
    let seeded = Server::start(owner.clone()).await;
    let agent = seeded.acme().await;
    let today = jiff::Timestamp::now()
        .to_zoned(jiff::tz::TimeZone::UTC)
        .date();
    let cycles = json!({ "weeks": 1, "startsOn": today, "timeZone": "UTC" });
    agent
        .patch("/teams/ENG", json!({ "cycles": cycles }))
        .await
        .unwrap();
    // Bypass triggers to backdate cycle dates directly.
    let mut tx = owner.begin().await.unwrap();
    for sql in [
        "set local session_replication_role = replica",
        "update cycles set starts_on = starts_on - 8, ends_on = ends_on - 8",
    ] {
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
    }
    tx.commit().await.unwrap();

    let head = agent.head().await;
    let (process, _log, _) = serve(&owner, &seeded);
    let changes = agent.changes_after(head).await;
    drop(process);
    assert_eq!(changes["items"][0]["object"], "cycle");
    assert_eq!(changes["items"][0]["changed"]["state"]["to"], "completed");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_server_that_runs_empties_the_trash(owner: PgPool) {
    let seeded = Server::start(owner.clone()).await;
    let agent = seeded.acme().await;
    let [old, new] = agent.issues(["old", "new"]).await;
    for key in [&old, &new] {
        agent.delete(&format!("/issues/{key}")).await.unwrap();
    }
    sqlx::raw_sql(
        "begin; set local session_replication_role = replica;
         update issues set trashed_at = now() - interval '30 days' where number = 1; commit",
    )
    .execute(&owner)
    .await
    .unwrap();
    let head = agent.head().await;
    let (process, _log, _) = serve(&owner, &seeded);
    let gone = agent.changes_after(head).await;
    drop(process);
    assert_eq!(gone["items"][0]["handle"], json!(old));
    assert_eq!(gone["items"][0]["op"], "delete");
    let left = agent.get("/issues?filter=trashed:yes").await;
    assert_eq!(left["items"].as_array().unwrap().len(), 1);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_workspace_that_cannot_be_pruned_does_not_keep_the_next_from_it(owner: PgPool) {
    let server = Server::start(owner).await;
    // `prune` takes the workspaces in the order in which they were made.
    for (slug, person) in [("first", "ann"), ("second", "ben")] {
        let agent = server.workspace(slug, person).await;
        let team = json!({ "key": "ENG", "name": "Eng" });
        agent.post("/teams", team).await;
        agent.issues(["old"]).await;
        agent.delete("/issues/ENG-1").await.unwrap();
    }
    sqlx::raw_sql(
        "begin; set local session_replication_role = replica;
         update issues set trashed_at = now() - interval '31 days'; commit;
         create function refuse() returns trigger language plpgsql as $$
         begin
           if old.workspace_id = (select id from workspaces where slug = 'first') then
             raise 'a fault in this workspace';
           end if;
           return old;
         end $$;
         create trigger refuse before delete on issues for each row execute function refuse()",
    )
    .execute(&server.owner)
    .await
    .unwrap();
    let error = server.store.prune().await.unwrap_err().to_string();
    assert!(error.contains("a fault in this workspace"), "{error}");
    let left = "select slug from issues join workspaces w on w.id = workspace_id";
    let left: Vec<String> = sqlx::query_scalar(left)
        .fetch_all(&server.owner)
        .await
        .unwrap();
    assert_eq!(left, ["first"]);
}

/// The real model with a tokenizer that refuses every word.
fn model_that_reads_nothing(at: &Path) -> PathBuf {
    let dir = at.join("model");
    std::fs::create_dir(&dir).unwrap();
    for file in std::fs::read_dir("../../.model").unwrap() {
        let file = file.unwrap();
        if file.file_name() != "tokenizer.json" {
            let there = file.path().canonicalize().unwrap();
            std::os::unix::fs::symlink(there, dir.join(file.file_name())).unwrap();
        }
    }
    let words = json!({ "type": "WordLevel", "vocab": { "nothing": 0 }, "unk_token": "[UNK]" });
    let tokenizer = json!({ "version": "1.0", "added_tokens": [], "model": words });
    std::fs::write(dir.join("tokenizer.json"), tokenizer.to_string()).unwrap();
    dir
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_fault_of_the_model_stops_no_create(owner: PgPool) {
    let seeded = Server::start(owner.clone()).await;
    let agent = seeded.acme().await;
    let model = model_that_reads_nothing(&seeded.files.0);
    let (mut process, log, url) = serve_with(&owner, &seeded, &model);
    let http = reqwest::Client::new();
    let new = json!({ "team": "ENG", "title": "Filed all the same" });
    let made = http
        .post(format!("{url}/api/v1/issues?similar=true"))
        .bearer_auth(&agent.token)
        .json(&new)
        .send()
        .await
        .unwrap();
    assert_eq!(made.status(), 201);
    let made: Value = made.json().await.unwrap();
    assert_eq!(made["key"], "ENG-1");
    assert!(made.get("similar").is_none(), "{made}");
    // Nor does it end the server, whose background reading meets the same fault.
    let ready = http.get(format!("{url}/ready")).send().await.unwrap();
    assert_eq!(ready.status(), 200);
    let mut errors = log.map(Result::unwrap);
    for what in ["creating without", "reading issues for the search"] {
        let logged = errors.find(|line| line.contains(what));
        assert!(logged.unwrap().contains("\"level\":\"ERROR\""), "{what}");
    }
    assert!(process.0.try_wait().unwrap().is_none(), "the server ended");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn after_a_restore_every_follower_is_told_to_read_again(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let [key] = agent.issues(["Kept"]).await;
    let head = agent.head().await;
    topos_server::store::workspace::after_restore(&server.owner)
        .await
        .unwrap();
    for follows in ["", "&team=ENG", &format!("&issue={key}")] {
        for lost in [0, 1, 900_000] {
            let path = format!("/changes?after={}{follows}", head + lost);
            let page = agent.get(&path).await;
            let changes = page["items"].as_array().unwrap();
            assert_eq!(changes.len(), 1, "{path}");
            assert_eq!(changes[0]["op"], "reset");
            assert_eq!(page["nextAfter"], changes[0]["seq"]);
        }
    }
    // `after_restore` advances issue numbers by 1,000 to avoid reusing post-backup keys.
    assert_eq!(agent.issues(["New"]).await, ["ENG-1002"]);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn operator_mints_tokens_and_refuses_duplicates_or_strangers(owner: PgPool) {
    use topos_api::{Name, TokenKind};
    use topos_server::store::workspace::{self, NewWorkspace, OperatorToken, create_token};

    let server = Server::start(owner).await;
    let _ = server.acme().await;
    let make = |workspace: &str, user: &str, name: &str, kind| OperatorToken {
        workspace: workspace.to_owned(),
        user: user.to_owned(),
        name: Name::try_from(name.to_owned()).unwrap(),
        kind,
    };
    let secret = create_token(
        &server.owner,
        make("acme", "caleb@acme.test", "cutover", TokenKind::Person),
    )
    .await
    .unwrap();
    let http = reqwest::Client::new();
    let me: Value = http
        .get(format!("{}/api/v1/me", server.url))
        .bearer_auth(&secret)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(me["user"], "caleb");
    assert_eq!(me["token"]["name"], "cutover");
    assert_eq!(me["token"]["kind"], "person");

    let dup = create_token(
        &server.owner,
        make("acme", "caleb", "CUTOVER", TokenKind::Agent),
    )
    .await
    .unwrap_err()
    .into_problem();
    assert_eq!(dup.r#type, ProblemType::NameTaken);

    // The same person in another workspace, where the name is free.
    let other = NewWorkspace {
        slug: "globex".to_owned(),
        name: "Globex".to_owned(),
        email: "caleb@acme.test".to_owned(),
        username: "caleb".to_owned(),
        person: "Caleb".to_owned(),
        token: "test".to_owned(),
        agent: false,
    };
    workspace::create(&server.owner, other).await.unwrap();
    let same_name = make("globex", "caleb", "cutover", TokenKind::Person);
    create_token(&server.owner, same_name).await.unwrap();

    for (workspace, user) in [("missing", "caleb"), ("acme", "nobody")] {
        let err = create_token(
            &server.owner,
            make(workspace, user, "fresh", TokenKind::Agent),
        )
        .await
        .unwrap_err()
        .into_problem();
        assert_eq!(err.r#type, ProblemType::NotFound);
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_change_has_the_id_of_the_request_that_made_it(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let http = reqwest::Client::new();
    let answer = http
        .post(format!("{}/api/v1/labels", server.url))
        .bearer_auth(&agent.token)
        .json(&json!({ "name": "bug" }))
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), 201);
    let sent = answer.headers()["x-request-id"].to_str().unwrap();
    let logged = sqlx::query_scalar::<_, Option<String>>(
        "select request_id::text from changes where object = 'label'",
    );
    let logged = logged.fetch_one(&server.owner).await.unwrap();
    assert_eq!(logged.as_deref(), Some(sent));
}
