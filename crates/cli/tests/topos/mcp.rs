use std::io::{BufRead as _, BufReader, Write as _};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};

use serde_json::{Value, json};
use sqlx::PgPool;

use crate::{Acme, Cli, Scratch};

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

    /// Calls an operation that is no tool.
    fn other(&mut self, operation: &str, arguments: &Value) -> Result<String, String> {
        let call = json!({ "operation": operation, "arguments": arguments });
        self.call("topos_call_operation", call)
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

/// Runs a script with a session of the agent.
async fn run(acme: &Acme, script: impl FnOnce(&mut Session) + Send + 'static) {
    let script = move |cli: &Cli| {
        let mut session = Session::start(cli);
        script(&mut session);
        session.end();
    };
    acme.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_client_sees_the_instructions_and_few_tools(owner: PgPool) {
    let script = |session: &mut Session| {
        let about = session.ask("server/discover", json!({}));
        let about = about["instructions"].as_str().unwrap();
        assert!(about.contains("Topos"), "{about}");
        let listed = session.ask("tools/list", json!({}));
        let tools = listed["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 12);
        assert!(listed["ttlMs"].as_u64().unwrap() > 0);
        for tool in tools {
            assert!(
                tool["name"].as_str().unwrap().starts_with("topos_"),
                "{tool}"
            );
        }
        let find = |name: &str| tools.iter().find(|tool| tool["name"] == name).unwrap();
        let create = find("topos_create_issue");
        assert_eq!(create["inputSchema"]["required"], json!(["team", "title"]));
        assert_eq!(create["annotations"]["readOnlyHint"], false);
        assert_eq!(
            find("topos_search_issues")["annotations"]["readOnlyHint"],
            true
        );
        let others = find("topos_call_operation")["description"]
            .as_str()
            .unwrap();
        for name in ["createMilestone", "mergeIssue", "listChanges", "uploadFile"] {
            assert!(others.contains(name), "{others}");
        }
        for name in [
            "createToken",
            "createInvitations",
            "followIssue",
            "createIssue,",
        ] {
            assert!(!others.contains(name), "{others}");
        }
    };
    run(&Acme::start(owner).await, script).await;
}

/// Models write the same arguments in another order, and add `fields`, when they try again.
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_same_issue_in_other_words_of_json_is_one_issue(owner: PgPool) {
    let script = |cli: &Cli| {
        let mut session = Session::start(cli);
        let first = json!({ "title": "Once", "team": "ENG", "priority": "low" });
        let made = session.json("topos_create_issue", first);
        assert_eq!(made["key"], "ENG-1");
        assert!(made.get("assignee").is_none(), "no null: {made}");
        let again = json!({ "fields": "key", "priority": "low", "team": "ENG", "title": "Once" });
        let again = json!({ "name": "topos_create_issue", "arguments": again });
        let again = session.ask("tools/call", again);
        assert_eq!(again["content"][0]["text"], r#"{"key":"ENG-1"}"#);
        let then = again["content"][1]["text"].as_str().unwrap();
        assert!(then.contains("created before"), "{then}");
        session.end();
        let create = "issue create -T ENG -t Once -r low";
        assert_eq!(cli.text(create), "ENG-1  Backlog  low  -  Once");
        assert_eq!(cli.text("issue list").lines().count(), 1);
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_is_claimed_once(owner: PgPool) {
    let script = |session: &mut Session| {
        let claim = json!({ "issue": "ENG-1" });
        let claimed = session.json("topos_claim_issue", claim.clone());
        assert_eq!(claimed["status"], "In Progress");
        let taken = session.call("topos_claim_issue", claim).unwrap_err();
        assert!(taken.contains("In Progress already"), "{taken}");
    };
    run(&Acme::with(owner, ["One"]).await, script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_refused_update_says_what_is_right(owner: PgPool) {
    let script = |session: &mut Session| {
        let mut refused = |arguments: Value| {
            let answer = session.call("topos_update_issue", arguments);
            answer.unwrap_err()
        };
        let expect = json!({ "issue": "ENG-1", "priority": "low", "expect": { "status": "Done" } });
        let changed = refused(expect);
        assert!(
            changed.contains(r#"current: {"status":"Backlog"}"#),
            "{changed}"
        );
        let unknown = refused(json!({ "issue": "ENG-1", "status": "Dnoe", "heading": "x" }));
        assert!(unknown.contains("heading"), "{unknown}");
        let wrong = refused(json!({ "issue": "ENG-1", "status": "Dnoe" }));
        assert!(wrong.contains("Available: Done"), "{wrong}");
    };
    run(&Acme::with(owner, ["One"]).await, script).await;
}

/// The tool does not show it, and `topos_describe_operation` does.
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_tool_takes_the_arguments_that_it_leaves_out(owner: PgPool) {
    let script = |session: &mut Session| {
        let about = json!({ "operation": "updateIssue" });
        let about = session.call("topos_describe_operation", about).unwrap();
        assert!(about.contains(r#""rankAfter":"#), "{about}");
        let first = json!({ "issue": "ENG-2", "rankAfter": null });
        session.call("topos_update_issue", first).unwrap();
        let ranked = json!({ "sort": "rank", "fields": "key" });
        let ranked = session.json("topos_list_issues", ranked);
        let keys = json!([{ "key": "ENG-2" }, { "key": "ENG-1" }]);
        assert_eq!(ranked["items"], keys);
    };
    run(&Acme::with(owner, ["One", "Two"]).await, script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_comment_is_read_as_it_was_written(owner: PgPool) {
    let script = |session: &mut Session| {
        let text = "Run `make $TARGET` and \"wait\".\n\n- then look";
        let comment = json!({ "issue": "ENG-1", "body": text });
        session.call("topos_create_comment", comment).unwrap();
        let whole = session.json("topos_get_issue_context", json!({ "issue": "eng-1" }));
        assert_eq!(whole["comments"][0]["body"], text);
    };
    run(&Acme::with(owner, ["One"]).await, script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_list_without_a_match_is_an_empty_list(owner: PgPool) {
    let script = |session: &mut Session| {
        let none = json!({ "filter": "priority:urgent" });
        assert_eq!(session.json("topos_list_issues", none)["items"], json!([]));
    };
    run(&Acme::with(owner, ["One"]).await, script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_operation_without_a_tool_is_called_by_its_name(owner: PgPool) {
    let script = |session: &mut Session| {
        session
            .other("createLabel", &json!({ "name": "a/b" }))
            .unwrap();
        let painted = json!({ "label": "a/b", "color": "#d97706" });
        let painted = session.other("update_label", &painted).unwrap();
        assert!(painted.contains("#d97706"), "{painted}");
        let gone = session.other("deleteLabel", &json!({ "label": "a/b" }));
        assert_eq!(gone.unwrap(), "Done.");
    };
    run(&Acme::start(owner).await, script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_guess_gets_what_the_operation_takes(owner: PgPool) {
    let script = |session: &mut Session| {
        let guessed = json!({ "project": "Login", "title": "Beta" });
        let guessed = session.other("createMilestone", &guessed).unwrap_err();
        assert!(guessed.contains("title"), "{guessed}");
        assert!(guessed.contains("targetDate"), "{guessed}");
        let unknown = session.other("make_milestone", &json!({})).unwrap_err();
        assert!(unknown.contains("createMilestone"), "{unknown}");
        let direct = session.call("createLabel", json!({ "name": "c" }));
        let direct = direct.unwrap_err();
        assert!(direct.contains("`topos_call_operation`"), "{direct}");
        let listed = session.other("listLabels", &json!({})).unwrap();
        assert!(!listed.contains("\"c\""), "{listed}");
    };
    run(&Acme::start(owner).await, script).await;
}

/// Models route one general tool through the other.
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_operation_is_described_through_either_tool(owner: PgPool) {
    let script = |session: &mut Session| {
        let about = json!({ "operation": "mergeIssue" });
        let through = ["topos_describe_operation", "describe_operation"]
            .map(|name| session.other(name, &about).unwrap());
        let direct = session.call("topos_describe_operation", about).unwrap();
        assert!(direct.contains(r#""into":"#), "{direct}");
        assert_eq!(through, [direct.as_str(), &direct]);
    };
    run(&Acme::start(owner).await, script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_file_is_sent_from_a_path_and_saved_to_one(owner: PgPool) {
    let script = |session: &mut Session| {
        let scratch = Scratch::new();
        let log = scratch.file("run.log", b"panicked\n");
        let sent = session
            .other("uploadFile", &json!({ "path": log }))
            .unwrap();
        let sent: Value = serde_json::from_str(&sent).unwrap();
        let markdown = sent["markdown"].as_str().unwrap();
        assert!(markdown.starts_with("[run.log]("), "{markdown}");
        let read = session.other("getFileContent", &json!({ "file": sent["id"] }));
        assert_eq!(read.unwrap(), "panicked\n");
        let copy = scratch.path("copy.log");
        let save = json!({ "file": sent["id"], "saveTo": copy });
        let saved = session.other("getFileContent", &save).unwrap();
        assert!(saved.starts_with("Saved 9 bytes"), "{saved}");
        assert_eq!(std::fs::read(&copy).unwrap(), b"panicked\n");
        let number = json!({ "file": sent["id"], "saveTo": 7 });
        let number = session.other("getFileContent", &number).unwrap_err();
        assert!(
            number.starts_with("`saveTo` is a file path string."),
            "{number}"
        );
        let none = json!({ "path": "/nonexistent/x.log" });
        let none = session.other("uploadFile", &none).unwrap_err();
        assert!(none.starts_with("/nonexistent/x.log: "), "{none}");
        assert!(none.contains("uploadFile: "), "{none}");
    };
    run(&Acme::start(owner).await, script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_token_that_reads_is_offered_no_write_and_refused_one(owner: PgPool) {
    let acme = Acme::start(owner).await;
    let reader = acme.caleb().await.token("reviewer", "read_only").await;
    let reader = acme.cli(&reader);
    let script = move |_: &Cli| {
        let mut session = Session::start(&reader);
        let listed = session.ask("tools/list", json!({})).to_string();
        assert!(listed.contains("topos_get_issue_context"), "{listed}");
        for write in ["topos_create_issue", "topos_claim_issue", "createLabel"] {
            assert!(!listed.contains(write), "{write}: {listed}");
        }
        let new = json!({ "team": "ENG", "title": "By a reviewer" });
        let refused = session.call("topos_create_issue", new).unwrap_err();
        assert!(refused.contains("This token only reads"), "{refused}");
        let refused = session.other("createLabel", &json!({ "name": "x" }));
        assert!(refused.unwrap_err().contains("This token only reads"));
        session.end();
    };
    acme.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_client_with_a_handshake_is_served_too(owner: PgPool) {
    let script = |session: &mut Session| {
        let hello = json!({ "protocolVersion": "2025-06-18", "capabilities": {},
                            "clientInfo": { "name": "test", "version": "1" } });
        let hello = session.exchange("initialize", &hello);
        assert_eq!(hello["protocolVersion"], "2025-06-18");
        let ready = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        writeln!(session.input, "{ready}").unwrap();
        let who = json!({ "name": "topos_call_operation", "arguments": { "operation": "getMe" } });
        let who = session.exchange("tools/call", &who);
        let who = who["content"][0]["text"].as_str().unwrap();
        assert!(who.contains("caleb"), "{who}");
    };
    run(&Acme::start(owner).await, script).await;
}

/// No tool may be missing because the server is away.
#[test]
fn the_tools_are_there_without_a_server() {
    let mut session = Session::start(&Cli::new("http://127.0.0.1:1", "topos_x"));
    let listed = session.ask("tools/list", json!({}));
    assert_eq!(listed["tools"].as_array().unwrap().len(), 12);
    let new = json!({ "team": "ENG", "title": "x" });
    let lost = session.call("topos_create_issue", new).unwrap_err();
    assert!(lost.contains("Send the same arguments again"), "{lost}");
    let comment = json!({ "issue": "ENG-1", "body": "x" });
    let lost = session.call("topos_create_comment", comment).unwrap_err();
    assert!(lost.contains("read before you send it again"), "{lost}");
    session.end();
}
