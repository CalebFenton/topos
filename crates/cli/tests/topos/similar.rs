//! What is similar comes with a new issue, and a search says what it misses.

use serde_json::{Value, json};
use sqlx::PgPool;

use crate::mcp::Session;
use crate::{Cli, world};

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_new_issue_comes_with_those_like_it(owner: PgPool) {
    let server = world::Server::start(owner).await;
    let agent = server.acme().await;
    let cli = Cli {
        login: "/nonexistent".into(),
        url: server.url.clone(),
        token: agent.token.clone(),
    };
    let script = move || {
        prints_them_under_the_new_one(&cli);
        gives_them_to_a_tool(&cli);
    };
    tokio::task::spawn_blocking(script).await.unwrap();

    // Nothing reads this one.
    agent.issues(["Dark mode"]).await;
    let cli = Cli {
        login: "/nonexistent".into(),
        url: server.url.clone(),
        token: agent.token.clone(),
    };
    let script = move || says_what_a_search_misses(&cli);
    tokio::task::spawn_blocking(script).await.unwrap();
}

fn prints_them_under_the_new_one(cli: &Cli) {
    let create = |title: &str, flags: &[&str]| {
        let create = ["issue", "create", "--team", "ENG", "-t", title];
        cli.text(&[&create[..], flags].concat())
    };
    let first = "Users cannot sign in after changing their password";
    let line = "ENG-1  Backlog  none  -  Users cannot sign in after changing their password";
    assert_eq!(create(first, &[]), line);
    let again = "Login is broken once a password was reset";
    let expected = format!(
        "ENG-2  Backlog  none  -  {again}\nsimilar:\n  ENG-1  Backlog  Users cannot sign in after \
         changing their password"
    );
    assert_eq!(create(again, &["--dry-run"]), expected);
    let made: Value = serde_json::from_str(&create(again, &["-j"])).unwrap();
    assert_eq!(made["key"], "ENG-2");
    assert_eq!(made["similar"][0]["key"], "ENG-1");
}

fn gives_them_to_a_tool(cli: &Cli) {
    let mut session = Session::start(cli);
    let new = json!({ "team": "ENG", "title": "Sign-in fails with a new password" });
    let made = session.json("create_issue", new);
    assert_eq!(made["key"], "ENG-3");
    assert_eq!(made["similar"].as_array().unwrap().len(), 2, "{made}");
    let similar = session.json("similar_issues", json!({ "issue": "ENG-3", "limit": 1 }));
    assert_eq!(similar["items"].as_array().unwrap().len(), 1);
    assert_eq!(similar["pending_vectors"], 0);
    let tools = session.ask("tools/list", json!({}));
    let mut tools = tools["tools"].as_array().unwrap().iter();
    let create = tools.find(|tool| tool["name"] == "create_issue").unwrap();
    assert!(create["inputSchema"]["properties"].get("similar").is_none());
    session.end();
}

fn says_what_a_search_misses(cli: &Cli) {
    for arguments in [&["search", "dark"][..], &["issue", "similar", "ENG-1"]] {
        let found = cli.run(arguments);
        let notes = String::from_utf8(found.stderr).unwrap();
        assert_eq!(found.status.code(), Some(0), "{notes}");
        assert!(notes.contains("not read 1 new or changed"), "{notes}");
        let json = cli.run(&[arguments, &["-j"]].concat());
        assert_eq!(json.stderr, b"");
        let json: Value = serde_json::from_slice(&json.stdout).unwrap();
        assert_eq!(json["pending_vectors"], 1);
    }
}
