//! What `docs/telemetry.md` promises: the rows of requests and of what people do in the browser.

use std::process::Command;

use jiff::{SignedDuration, Timestamp};
use reqwest::{Method, RequestBuilder};
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, PgPool};
use topos_api::{ClientEvent, ClientEventKind, CommandTrigger, TelemetryBatch};
use uuid::Uuid;

use crate::github::{GitHub, Pull};
use crate::operating::serve;
use crate::people::acme;
use crate::world::{LOOK, Server, TRIES};

const SESSION: &str = "pi:0199-a";
/// An address for documentation.
const ADDRESS: &str = "192.0.2.7";

fn request(url: &str, method: Method, path: &str) -> RequestBuilder {
    let request = reqwest::Client::new().request(method, format!("{url}/api/v1{path}"));
    request
        .header("x-real-ip", ADDRESS)
        .header("user-agent", "toposctl/0.1.0")
        .header("topos-client-session", SESSION)
        .header("topos-client-surface", "cli")
        .header("topos-client-command", "issue.create")
}

/// Sends it, and says its status and its ID.
async fn send(request: RequestBuilder) -> (u16, Uuid) {
    let answer = request.send().await.unwrap();
    let id = answer.headers()["x-request-id"].to_str().unwrap().parse();
    (answer.status().as_u16(), id.unwrap())
}

/// The first value that `query` finds, which another task writes.
async fn found(owner: &PgPool, query: &str) -> Value {
    for _ in 0..TRIES {
        let row = sqlx::query_scalar(AssertSqlSafe(query.to_owned()));
        if let Some(row) = row.fetch_optional(owner).await.unwrap() {
            return row;
        }
        tokio::time::sleep(LOOK).await;
    }
    panic!("nothing in two minutes: {query}");
}

async fn row(server: &Server, id: Uuid) -> Value {
    let query = format!("select to_jsonb(r) from telemetry.requests r where id = '{id}'");
    found(&server.owner, &query).await
}

async fn count(owner: &PgPool, query: &'static str) -> i64 {
    sqlx::query_scalar(query).fetch_one(owner).await.unwrap()
}

#[track_caller]
fn assert_has(row: &Value, expected: &Value) {
    for (name, value) in expected.as_object().unwrap() {
        assert_eq!(&row[name], value, "{name} of {row:#}");
    }
}

fn command(at: Timestamp) -> ClientEvent {
    let kind = ClientEventKind::Command {
        command: "Claim".to_owned(),
        trigger: CommandTrigger::Key,
        acted: true,
    };
    ClientEvent {
        occurred_at: at,
        kind,
    }
}

fn batch(events: usize) -> Value {
    let events = vec![command(Timestamp::now()); events];
    json!(TelemetryBatch { events })
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_refused_request_says_who_where_and_why(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let caleb = "select to_jsonb(m) from members m where username = 'caleb'";
    let caleb = found(&server.owner, caleb).await;
    let token = found(&server.owner, "select to_jsonb(id) from tokens").await;

    // Postgres takes no NUL in a text, and a client chooses the names of what it sends.
    let wrong = json!({ "team": "ENG", "title": "x", "sta\0tus": "Done" });
    let refused = request(&server.url, Method::POST, "/issues?dryRun=true&fields=key");
    let (status, id) = send(refused.bearer_auth(&agent.token).json(&wrong)).await;
    assert_eq!(status, 422);
    let refused = row(&server, id).await;
    let expected = json!({
        "build": "dev", "method": "POST", "http_route": "/api/v1/issues",
        "operation_id": "createIssue", "path": "/api/v1/issues",
        "query": "dryRun=true&fields=key", "status_code": 422, "replayed": false,
        "problem_type": "/problems/validation-failed", "problem_fields": ["status"],
        "problem_detail": "1 field is not valid. Fix it and send the request again.",
        "workspace_id": caleb["workspace_id"], "user_id": caleb["id"], "credential_id": token,
        "credential_kind": "agent", "client_name": "test", "client_surface": "cli",
        "client_command": "issue.create", "client_address": ADDRESS,
        "user_agent": "toposctl/0.1.0", "client_session": SESSION, "seq": null,
    });
    assert_has(&refused, &expected);
    assert!(refused["duration_ms"].is_u64() && refused["response_bytes"].as_u64() > Some(100));

    let nobody = json!({ "workspace_id": null, "user_id": null, "credential_id": null,
        "credential_kind": null, "client_name": null, "client_address": ADDRESS });
    let unknown = request(&server.url, Method::GET, "/labels").bearer_auth("topos_wrong");
    let (status, id) = send(unknown).await;
    assert_eq!(status, 401);
    let unknown = row(&server, id).await;
    assert_has(&unknown, &nobody);
    assert_has(
        &unknown,
        &json!({ "problem_fields": null, "operation_id": "listLabels" }),
    );

    let (status, id) = send(request(&server.url, Method::GET, "/nothing")).await;
    assert_eq!(status, 404);
    let nowhere = json!({ "http_route": null, "operation_id": null, "path": "/api/v1/nothing" });
    assert_has(&row(&server, id).await, &nowhere);
}

/// A workspace that is not theirs refuses a person whom Topos knows.
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn who_is_refused_a_workspace_is_known(owner: PgPool) {
    let server = Server::start(owner).await;
    let (agent, caleb) = acme(&server).await;
    server.workspace("initech", "peter").await;
    let there = |request: RequestBuilder| request.header("topos-workspace", "initech");
    let with_token = request(&server.url, Method::GET, "/me").bearer_auth(&agent.token);
    let in_browser = request(&server.url, Method::GET, "/me")
        .header("cookie", &caleb.cookie)
        .header("sec-fetch-site", "same-origin");
    for (request, kind) in [(with_token, "agent"), (in_browser, "session")] {
        let (status, id) = send(there(request)).await;
        assert_eq!(status, 403);
        let row = row(&server, id).await;
        assert_eq!(row["credential_kind"], kind);
        assert!(row["user_id"].is_string() && row["credential_id"].is_string());
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_write_leads_to_its_changes_and_a_replay_is_marked(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let write = || {
        request(&server.url, Method::POST, "/labels")
            .bearer_auth(&agent.token)
            .header("idempotency-key", "one")
            .json(&json!({ "name": "bug" }))
    };
    let ((_, first), (_, again)) = (send(write()).await, send(write()).await);
    let (first, again) = (row(&server, first).await, row(&server, again).await);
    let head = agent.head().await;
    assert_has(
        &first,
        &json!({ "status_code": 201, "replayed": false, "seq": head }),
    );
    assert_has(
        &again,
        &json!({ "status_code": 201, "replayed": true, "seq": head }),
    );
    let joined = "select jsonb_agg(jsonb_build_array(r.id, c.object, c.seq))
                  from telemetry.requests r
                  join changes c on c.workspace_id = r.workspace_id and c.request_id = r.id
                  where r.operation_id = 'createLabel'";
    let joined = found(&server.owner, joined).await;
    assert_eq!(joined, json!([[first["id"], "label", head]]));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn requests_outside_a_workspace_name_the_person(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    caleb.get("/account").await;
    let end = "/sessions/current";
    let ended = caleb.request(topos_api::Method::Delete, end, Value::Null);
    ended.await.unwrap();
    let id = "select to_jsonb(id) from members where username = 'caleb'";
    let id = found(&server.owner, id).await;
    for operation in ["createSession", "getAccount", "deleteCurrentSession"] {
        let row = format!(
            "select to_jsonb(r) from telemetry.requests r where operation_id = '{operation}'"
        );
        let expected = json!({ "user_id": id, "credential_kind": "session", "client_name": "web",
                               "workspace_id": null });
        assert_has(&found(&server.owner, &row).await, &expected);
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_delivery_of_github_is_from_github(owner: PgPool) {
    let server = Server::start(owner).await;
    let (_, caleb) = acme(&server).await;
    let github = GitHub::connect(&server, &caleb).await;
    github.tell(&Pull::new(1, "Nothing", "main")).await;
    let row = "select to_jsonb(r) from telemetry.requests r
               where operation_id = 'receiveGitHubEvent'";
    let row = found(&server.owner, row).await;
    let expected = json!({ "credential_kind": "github", "client_name": "github", "user_id": null,
                           "credential_id": null, "status_code": 200 });
    assert_has(&row, &expected);
    assert!(row["workspace_id"].is_string());
}

/// The process itself: what it logs, and that it writes what waits before it ends.
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_server_that_stops_writes_what_waits_and_logs_no_good_probe(owner: PgPool) {
    let seeded = Server::start(owner.clone()).await;
    let agent = seeded.acme().await;
    let (mut process, log, url) = serve(&owner, &seeded);
    for path in ["/health", "/ready"] {
        let mut tries = TRIES;
        while reqwest::get(format!("{url}{path}")).await.unwrap().status() != 200 {
            tries -= 1;
            assert!(tries > 0, "{path}");
            tokio::time::sleep(LOOK).await;
        }
    }
    reqwest::get(&url).await.unwrap();
    let wrong = json!({ "name": "x", "secret words": 1 });
    let mut sent = Vec::new();
    for _ in 0..20 {
        let request = request(&url, Method::POST, "/labels?dryRun=true");
        let (status, id) = send(request.bearer_auth(&agent.token).json(&wrong)).await;
        assert_eq!(status, 422);
        sent.push(id);
    }
    let process_id = process.0.id().to_string();
    let killed = Command::new("kill").args(["-TERM", &process_id]).status();
    assert!(killed.unwrap().success());
    assert!(process.0.wait().unwrap().success());

    let written = "select count(*) from telemetry.requests where id = any($1)";
    let written = sqlx::query_scalar::<_, i64>(written).bind(&sent);
    assert_eq!(written.fetch_one(&owner).await.unwrap(), 20);
    let others = "select count(*) from telemetry.requests where path !~ '^/api/'";
    assert_eq!(count(&owner, others).await, 0);

    let lines = log.map(|line| serde_json::from_str::<Value>(&line.unwrap()).unwrap());
    let lines: Vec<_> = lines
        .filter(|line| line["fields"]["message"] == "request")
        .collect();
    for probe in ["/health", "/ready"] {
        let mut lines = lines.iter();
        let logged = lines.find(|line| {
            line["span"]["http_route"] == probe && line["fields"]["status_code"] == 200
        });
        assert_eq!(logged, None);
    }
    let mut refusals = lines.iter();
    let refusal = refusals.find(|line| line["span"]["request_id"] == json!(sent[0]));
    let fields = &refusal.unwrap()["fields"];
    let expected = json!({
        "status_code": 422, "operation_id": "createLabel", "credential_kind": "agent",
        "client_name": "test", "client_address": ADDRESS, "client_surface": "cli",
        "client_command": "issue.create", "client_session": SESSION,
        "problem_type": "/problems/validation-failed", "problem_fields": "secret words",
    });
    assert_has(fields, &expected);
    assert!(fields["user_id"].is_string());
    for hidden in ["path", "query", "problem_detail"] {
        assert_eq!(fields[hidden], Value::Null);
    }
    assert!(!json!(lines).to_string().contains("dryRun"));
}

/// Telemetry is no write of the workspace: it waits for no lock, and no client hears of it.
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn events_are_kept_while_the_workspace_is_locked(owner: PgPool) {
    let server = Server::start(owner).await;
    let (agent, caleb) = acme(&server).await;
    let head = agent.head().await;
    let mut lock = server.owner.begin().await.unwrap();
    let locking = sqlx::query("select from workspaces for update").execute(&mut *lock);
    locking.await.unwrap();

    let now = Timestamp::now();
    let years = SignedDuration::from_hours(24 * 365);
    let events = [
        now - SignedDuration::from_secs(5),
        now + years * 100,
        Timestamp::MIN,
    ];
    let events = events.map(command).to_vec();
    let in_browser = request(&server.url, Method::POST, "/telemetry")
        .header("cookie", &caleb.cookie)
        .header("sec-fetch-site", "same-origin")
        .header("topos-workspace", "acme")
        .json(&TelemetryBatch { events });
    let (status, id) = send(in_browser).await;
    assert_eq!(status, 204);
    let query = format!(
        "select jsonb_agg(to_jsonb(e) order by ordinal) from telemetry.events e
         where request_id = '{id}' having count(*) = 3"
    );
    let events = found(&server.owner, &query).await;
    let request = row(&server, id).await;
    lock.rollback().await.unwrap();

    let expected = json!({
        "ordinal": 0, "workspace_id": request["workspace_id"], "user_id": request["user_id"],
        "client_session": SESSION, "event_name": "command",
        "properties": { "command": "Claim", "trigger": "key", "acted": true },
    });
    assert_has(&events[0], &expected);
    assert!(request["user_id"].is_string());
    assert_has(
        &request,
        &json!({ "operation_id": "recordTelemetry", "seq": null }),
    );
    let at = |event: &Value, name: &str| event[name].as_str().unwrap().parse::<Timestamp>();
    // Postgres keeps microseconds.
    let late = at(&events[0], "occurred_at").unwrap().duration_since(now);
    assert_eq!(late.as_secs(), -5);
    assert_eq!(events[1]["occurred_at"], events[1]["received_at"]);
    let kept = at(&events[2], "received_at").unwrap() - at(&events[2], "occurred_at").unwrap();
    assert_eq!(kept.get_seconds(), 90 * 24 * 3600);

    assert_eq!(agent.head().await, head);
    assert_eq!(caleb.get("/sync/rows").await["seq"], head);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_batch_of_events_has_a_caller_and_a_limit(owner: PgPool) {
    let server = Server::start(owner).await;
    let (agent, caleb) = acme(&server).await;
    let reader = caleb.token("reader", "read_only").await;
    let post = |token: &str| request(&server.url, Method::POST, "/telemetry").bearer_auth(token);
    let mut large = batch(1);
    large["events"][0]["properties"]["command"] = "x".repeat(65_536).into();
    let unknown = json!({ "events": [{ "occurredAt": Timestamp::now(), "eventName": "x" }] });
    for (request, expected) in [
        (post(&agent.token).json(&batch(100)), 204),
        (post(&reader.token).json(&batch(1)), 204),
        (post(&agent.token).json(&batch(101)), 422),
        (post(&agent.token).json(&unknown), 422),
        (post(&agent.token).json(&large), 413),
        (post(&agent.token).body(batch(1).to_string()), 415),
        (post("topos_wrong").json(&batch(1)), 401),
    ] {
        let (status, _) = send(request).await;
        assert_eq!(status, expected);
    }
    let all = "select to_jsonb(1) from telemetry.events having count(*) = 101";
    found(&server.owner, all).await;
}

/// More rows than fit wait behind a lock, and then a table is gone: no request notices either.
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn no_fault_of_telemetry_fails_a_request(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let post = || {
        let post = request(&server.url, Method::POST, "/telemetry");
        post.bearer_auth(&agent.token).json(&batch(100))
    };
    let mut lock = server.owner.begin().await.unwrap();
    sqlx::query("lock table telemetry.requests, telemetry.events in access exclusive mode")
        .execute(&mut *lock)
        .await
        .unwrap();
    // 10,000 wait, and the writer has up to 1,000.
    for _ in 0..115 {
        assert_eq!(send(post()).await.0, 204);
    }
    agent.post("/labels", json!({ "name": "while full" })).await;
    lock.rollback().await.unwrap();
    let kept = "select to_jsonb(count(*)) from telemetry.events having count(*) > 9000";
    let kept = found(&server.owner, kept).await;
    assert!(kept.as_i64() < Some(11_500), "nothing was dropped: {kept}");

    sqlx::query("alter table telemetry.requests rename to gone")
        .execute(&server.owner)
        .await
        .unwrap();
    let (status, id) = send(post()).await;
    assert_eq!(status, 204);
    agent.post("/labels", json!({ "name": "no table" })).await;
    // The writer goes on with the other table.
    let event = format!(
        "select to_jsonb(e) from telemetry.events e where request_id = '{id}' and ordinal = 0"
    );
    found(&server.owner, &event).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn telemetry_goes_after_90_days(owner: PgPool) {
    let server = Server::start(owner).await;
    sqlx::raw_sql(
        "insert into telemetry.requests (id, started_at, build, method, path, status_code,
                                         duration_ms, replayed)
           select gen_random_uuid(), now() - make_interval(days => days), 'dev', 'GET',
                  days::text, 200, 1, false
           from unnest(array[89, 91]) days;
         insert into telemetry.events (request_id, ordinal, workspace_id, occurred_at,
                                       received_at, event_name, properties)
           select gen_random_uuid(), 0, gen_random_uuid(), now() - make_interval(days => days),
                  now(), days::text, '{}'
           from unnest(array[89, 91]) days",
    )
    .execute(&server.owner)
    .await
    .unwrap();
    server.store.prune().await.unwrap();
    let left = "select jsonb_agg(name) from (select path as name from telemetry.requests
                union all select event_name from telemetry.events) rows";
    assert_eq!(found(&server.owner, left).await, json!(["89", "89"]));
}

/// As `topos_analyst`, which logs in only from inside the container of the database.
async fn as_analyst(owner: &PgPool, sql: &str) -> Result<Vec<sqlx::postgres::PgRow>, sqlx::Error> {
    let mut tx = owner.begin().await?;
    let role = sqlx::query("set local role topos_analyst").execute(&mut *tx);
    role.await?;
    let sql = AssertSqlSafe(sql.to_owned());
    sqlx::query(sql).fetch_all(&mut *tx).await
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_analyst_answers_the_questions_and_reads_no_secret(owner: PgPool) {
    let server = Server::start(owner).await;
    let agent = server.acme().await;
    let other = server.workspace("initech", "peter").await;
    let team = json!({ "key": "TPS", "name": "Reports" });
    other.post("/teams", team).await;
    let mut last = Uuid::nil();
    for (agent, team) in [(&agent, "ENG"), (&other, "TPS")] {
        let issue = request(&server.url, Method::POST, "/issues").bearer_auth(&agent.token);
        let (status, id) = send(issue.json(&json!({ "team": team, "title": "x" }))).await;
        assert_eq!(status, 201);
        last = id;
    }
    row(&server, last).await;
    let everywhere = "select m.username, i.title from telemetry.requests r
         join members m on m.workspace_id = r.workspace_id and m.id = r.user_id
         join changes c on c.workspace_id = r.workspace_id and c.request_id = r.id
         join issues i on i.workspace_id = c.workspace_id and i.id = c.issue_id";
    let everywhere = as_analyst(&server.owner, everywhere).await.unwrap();
    assert_eq!(everywhere.len(), 2, "one of each workspace");

    let page = include_str!("../../../../docs/telemetry.md");
    let queries = page.split("```sql\n").skip(1);
    let queries: Vec<_> = queries
        .map(|query| query.split("```").next().unwrap())
        .collect();
    assert_eq!(queries.len(), 10);
    for query in queries {
        if let Err(error) = as_analyst(&server.owner, query).await {
            panic!("{error}: {query}");
        }
    }

    for refused in [
        "select * from tokens",
        "select * from sessions",
        "select * from sign_in_codes",
        "select * from github_connections",
        "select * from users",
        "delete from telemetry.requests",
        "update issues set title = 'x'",
        "select telemetry.prune()",
    ] {
        let error = as_analyst(&server.owner, refused).await.unwrap_err();
        let error = error.to_string();
        assert!(error.contains("permission denied"), "{refused}: {error}");
    }
}
