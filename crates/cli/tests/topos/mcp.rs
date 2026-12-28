use std::io::{BufRead as _, BufReader, Write as _};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};

use serde_json::{Value, json};
use sqlx::PgPool;

use crate::{Cli, world};

pub struct Session {
    process: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Session {
    pub fn start(cli: &Cli) -> Self {
        let mut command = cli.command(&["mcp"]);
        let command = command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut process = command.spawn().unwrap();
        Self {
            input: process.stdin.take().unwrap(),
            output: BufReader::new(process.stdout.take().unwrap()),
            process,
        }
    }

    /// Sends a stateless MCP 2026-07-28 request (per-request `_meta`, no
    /// `initialize` handshake).
    pub fn ask(&mut self, method: &str, mut params: Value) -> Value {
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": { "name": "test", "version": "1" },
            "io.modelcontextprotocol/clientCapabilities": {},
        });
        self.exchange(method, &params)
    }

    fn exchange(&mut self, method: &str, params: &Value) -> Value {
        let request = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        writeln!(self.input, "{request}").unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        let answer: Value = serde_json::from_str(&line).unwrap();
        assert!(answer["error"].is_null(), "{method}: {answer}");
        answer["result"].clone()
    }

    fn call(&mut self, tool: &str, arguments: Value) -> Result<String, String> {
        let mut params = json!({ "name": tool });
        params["arguments"] = arguments;
        let result = self.ask("tools/call", params);
        let text = result["content"][0]["text"].as_str().unwrap().to_owned();
        if result["isError"] == true {
            Err(text)
        } else {
            Ok(text)
        }
    }

    pub fn json(&mut self, tool: &str, arguments: Value) -> Value {
        serde_json::from_str(&self.call(tool, arguments).unwrap()).unwrap()
    }

    pub fn end(self) {
        let Self {
            mut process, input, ..
        } = self;
        drop(input);
        assert!(process.wait().unwrap().success());
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_agent_works_with_nothing_but_the_tools(owner: PgPool) {
    let server = world::Server::start(owner).await;
    let agent = server.acme().await;
    let cli = Cli {
        login: "/nonexistent".into(),
        url: server.url.clone(),
        token: agent.token.clone(),
    };
    let caleb = server.sign_in("caleb@acme.test").await.open("acme");
    let reader = Cli {
        login: cli.login.clone(),
        url: cli.url.clone(),
        token: caleb.token("reviewer", "read_only").await.token,
    };
    let script = move || {
        let mut session = Session::start(&cli);
        shows_few_tools(&mut session);
        files_and_finishes(&mut session);
        reaches_the_other_operations(&mut session);
        sends_and_reads_a_file(&mut session);
        session.end();
        writes_nothing_with_a_token_that_reads(&reader);
        speaks_with_older_clients(&cli);
    };
    let head = tokio::task::spawn_blocking(script).await;
    head.unwrap();
}

fn shows_few_tools(session: &mut Session) {
    let about = session.ask("server/discover", json!({}));
    let about = about["instructions"].as_str().unwrap();
    assert!(about.contains("Topos"), "{about}");
    let listed = session.ask("tools/list", json!({}));
    let tools = listed["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 11);
    assert!(listed["ttlMs"].as_u64().unwrap() > 0);
    let find = |name: &str| tools.iter().find(|tool| tool["name"] == name).unwrap();
    let create = find("create_issue");
    assert_eq!(create["inputSchema"]["required"], json!(["team", "title"]));
    assert_eq!(create["annotations"]["readOnlyHint"], false);
    assert_eq!(find("search")["annotations"]["readOnlyHint"], true);
    let update = &find("update_issue")["inputSchema"];
    assert_eq!(update["required"], json!(["issue"]));
    assert!(update["properties"]["expect"].is_object());
    let others = find("call_operation")["description"].as_str().unwrap();
    for name in [
        "create_milestone",
        "merge_issue",
        "list_changes",
        "upload_file",
    ] {
        assert!(others.contains(name), "{others}");
    }
    let people = ["create_token", "create_invitations", "follow_issue"];
    for name in ["sign_in", "export", "create_issue,"]
        .into_iter()
        .chain(people)
    {
        assert!(!others.contains(name), "{others}");
    }
}

fn files_and_finishes(session: &mut Session) {
    let new = json!({ "team": "ENG", "title": "Fix the login", "description": "It fails." });
    let made = session.json("create_issue", new.clone());
    assert_eq!(made["key"], "ENG-1");
    assert!(made.get("assignee").is_none(), "{made}");
    let again = json!({ "name": "create_issue", "arguments": new });
    let again = session.ask("tools/call", again);
    let first = again["content"][0]["text"].as_str().unwrap();
    let first: Value = serde_json::from_str(first).unwrap();
    assert_eq!(first["key"], "ENG-1");
    let then = again["content"][1]["text"].as_str().unwrap();
    assert!(then.contains("created before"), "{then}");

    let claim = json!({ "issue": "ENG-1", "status": "In Progress",
                        "expect": { "status": "Backlog" } });
    session.call("update_issue", claim.clone()).unwrap();
    let taken = session.call("update_issue", claim).unwrap_err();
    assert!(
        taken.contains("status") && taken.contains("In Progress"),
        "{taken}"
    );
    let wrong = json!({ "issue": "ENG-1", "status": "Dnoe", "heading": "x" });
    let wrong = session.call("update_issue", wrong).unwrap_err();
    assert!(wrong.contains("heading"), "{wrong}");
    let wrong = json!({ "issue": "ENG-1", "status": "Dnoe" });
    let wrong = session.call("update_issue", wrong).unwrap_err();
    assert!(wrong.contains("Available: Done"), "{wrong}");

    let text = "Run `make $TARGET` and \"wait\".\n\n- then look";
    let comment = json!({ "issue": "ENG-1", "body": text });
    session.call("create_comment", comment).unwrap();
    let whole = session.json("get_issue_context", json!({ "issue": "eng-1" }));
    assert_eq!(whole["comments"][0]["body"], text);
    let under_way = json!({ "filter": "assignee:none category:started", "fields": "key" });
    let under_way = session.json("list_issues", under_way);
    assert_eq!(under_way["items"], json!([{ "key": "ENG-1" }]));
    let none = session.json("list_issues", json!({ "filter": "priority:urgent" }));
    assert_eq!(none["items"], json!([]));
}

fn reaches_the_other_operations(session: &mut Session) {
    let mut other = |operation: &str, arguments: Value| {
        let call = json!({ "operation": operation, "arguments": arguments });
        session.call("call_operation", call)
    };
    other("create_label", json!({ "name": "a/b" })).unwrap();
    let painted = json!({ "label": "a/b", "color": "#d97706" });
    assert!(other("update_label", painted).unwrap().contains("#d97706"));
    assert_eq!(
        other("delete_label", json!({ "label": "a/b" })).unwrap(),
        "Done."
    );
    let guessed = json!({ "project": "Login", "title": "Beta" });
    let guessed = other("create_milestone", guessed).unwrap_err();
    assert!(
        guessed.contains("title") && guessed.contains("target_date"),
        "{guessed}"
    );
    let unknown = other("make_milestone", json!({})).unwrap_err();
    assert!(unknown.contains("create_milestone"), "{unknown}");
    let direct = json!({ "name": "c" });
    let direct = session.call("create_label", direct).unwrap_err();
    assert!(direct.contains("`call_operation`"), "{direct}");
    let mut other = |operation: &str, arguments: Value| {
        let call = json!({ "operation": operation, "arguments": arguments });
        session.call("call_operation", call)
    };
    assert!(!other("list_labels", json!({})).unwrap().contains("\"c\""));
    let about = json!({ "operation": "merge_issue" });
    let asked = other("describe_operation", about.clone()).unwrap();
    let about = session.call("describe_operation", about).unwrap();
    assert!(about.contains(r#""into":"#), "{about}");
    assert_eq!(asked, about);
}

fn sends_and_reads_a_file(session: &mut Session) {
    let mut other = |operation: &str, arguments: Value| {
        let call = json!({ "operation": operation, "arguments": arguments });
        session.call("call_operation", call)
    };
    let log = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("mcp-{}.log", std::process::id()));
    std::fs::write(&log, "panicked\n").unwrap();
    let sent = other("upload_file", json!({ "path": log })).unwrap();
    let sent: Value = serde_json::from_str(&sent).unwrap();
    let markdown = sent["markdown"].as_str().unwrap();
    assert!(markdown.starts_with("[mcp-"), "{markdown}");
    let read = json!({ "file": sent["id"] });
    assert_eq!(other("get_file_content", read).unwrap(), "panicked\n");
    let copy = log.with_extension("copy");
    let saved = json!({ "file": sent["id"], "save_to": copy });
    let saved = other("get_file_content", saved).unwrap();
    assert!(saved.starts_with("Saved 9 bytes"), "{saved}");
    assert_eq!(std::fs::read(&copy).unwrap(), b"panicked\n");
    let none = other("upload_file", json!({ "path": "/nonexistent/x.log" })).unwrap_err();
    assert!(none.starts_with("/nonexistent/x.log: "), "{none}");
    assert!(none.contains("upload_file: "), "{none}");
    for file in [log, copy] {
        std::fs::remove_file(file).unwrap();
    }
}

fn writes_nothing_with_a_token_that_reads(cli: &Cli) {
    let mut session = Session::start(cli);
    let listed = session.ask("tools/list", json!({})).to_string();
    assert!(listed.contains("get_issue_context"), "{listed}");
    for write in ["create_issue", "create_comment", "create_label"] {
        assert!(!listed.contains(write), "{write}: {listed}");
    }
    let new = json!({ "team": "ENG", "title": "By a reviewer" });
    let refused = session.call("create_issue", new).unwrap_err();
    assert!(refused.contains("This token only reads"), "{refused}");
    let label = json!({ "operation": "create_label", "arguments": { "name": "x" } });
    let refused = session.call("call_operation", label).unwrap_err();
    assert!(refused.contains("This token only reads"), "{refused}");
    let found = session.json("list_issues", json!({ "filter": "reviewer" }));
    assert_eq!(found["items"], json!([]));
    session.end();
}

fn speaks_with_older_clients(cli: &Cli) {
    let mut asks = Session::start(cli);
    asks.ask("server/discover", json!({}));
    asks.end();
    let mut session = Session::start(cli);
    let hello = json!({ "protocolVersion": "2025-06-18", "capabilities": {},
                        "clientInfo": { "name": "test", "version": "1" } });
    let hello = session.exchange("initialize", &hello);
    assert_eq!(hello["protocolVersion"], "2025-06-18");
    let ready = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    writeln!(session.input, "{ready}").unwrap();
    let who = json!({ "name": "call_operation", "arguments": { "operation": "get_me" } });
    let who = session.exchange("tools/call", &who);
    let who = who["content"][0]["text"].as_str().unwrap();
    assert!(who.contains("caleb"), "{who}");
    session.end();
}
