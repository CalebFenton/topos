//! What the server hears of who sends a request.

use serde_json::json;
use sqlx::PgPool;

use crate::mcp::Session;
use crate::proxy::{self, Heads};
use crate::{Acme, Cli};

const SESSIONS: [(&str, &str); 5] = [
    ("PI_SESSION_ID", "pi:1"),
    ("CLAUDE_CODE_SESSION_ID", "claude:2"),
    ("CODEX_THREAD_ID", "codex:3"),
    ("ANTIGRAVITY_CONVERSATION_ID", "antigravity:4"),
    ("PASEO_AGENT_ID", "paseo:5"),
];

#[track_caller]
fn assert_sent(heads: &Heads, request: &str, surface: &str, command: &str) {
    let of = |name| heads.last(request, name);
    let agent = concat!("toposctl/", env!("CARGO_PKG_VERSION"));
    assert_eq!(of("User-Agent").as_deref(), Some(agent));
    assert_eq!(of("Topos-Client-Surface").as_deref(), Some(surface));
    assert_eq!(of("Topos-Client-Command").as_deref(), Some(command));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_command_says_its_name_and_not_its_alias(owner: PgPool) {
    let script = |cli: &Cli| {
        let (url, heads) = proxy::listen(&cli.url);
        let cli = cli.at(&url);
        for (line, request, command) in [
            (
                "issue claim ENG-1",
                "POST /api/v1/issues/ENG-1/claim",
                "issue.claim",
            ),
            (
                "show ENG-1",
                "GET /api/v1/issues/ENG-1/context",
                "issue.get",
            ),
            ("search words", "GET /api/v1/search?", "search"),
            ("changes --after 0", "GET /api/v1/changes?", "changes"),
            ("labels add bug", "POST /api/v1/labels", "label.create"),
            ("whoami", "GET /api/v1/me", "auth.status"),
        ] {
            cli.text(line);
            assert_sent(&heads, request, "cli", command);
        }
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_command_names_the_session_of_its_agent(owner: PgPool) {
    let script = |cli: &Cli| {
        let (url, heads) = proxy::listen(&cli.url);
        let cli = cli.at(&url);
        // The first one that is set counts, and one that is empty is not set.
        for first in 0..=SESSIONS.len() {
            let mut command = cli.command("label list");
            for (place, (name, id)) in SESSIONS.into_iter().enumerate() {
                let (_, id) = id.split_once(':').unwrap();
                command.env(name, if place < first { "" } else { id });
            }
            assert!(command.output().unwrap().status.success());
            let sent = heads.last("GET /api/v1/labels", "Topos-Client-Session");
            let expected = SESSIONS.get(first).map(|(_, id)| *id);
            assert_eq!(sent.as_deref(), expected);
        }
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_tool_says_its_name_and_an_operation_its_own(owner: PgPool) {
    let script = |cli: &Cli| {
        let (url, heads) = proxy::listen(&cli.url);
        let mut session = Session::start(&cli.at(&url));
        session.json("topos_claim_issue", json!({ "issue": "ENG-1" }));
        let claim = "POST /api/v1/issues/ENG-1/claim";
        assert_sent(&heads, claim, "mcp", "tool:topos_claim_issue");
        let label = json!({ "operation": "create_label", "arguments": { "name": "bug" } });
        session.json("topos_call_operation", label);
        assert_sent(&heads, "POST /api/v1/labels", "mcp", "op:createLabel");
        session.end();
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}
