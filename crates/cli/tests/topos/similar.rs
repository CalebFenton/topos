//! What is similar comes with a new issue, and a search says what it misses.

use serde_json::{Value, json};
use sqlx::PgPool;

use crate::mcp::Session;
use crate::{Acme, Cli};

const FIRST: &str = "Users cannot sign in after changing their password";

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_new_issue_is_printed_with_those_like_it(owner: PgPool) {
    let script = |cli: &Cli| {
        let alone = format!("ENG-1  Backlog  none  -  {FIRST}");
        assert_eq!(
            cli.text(&format!("issue create -T ENG -t '{FIRST}'")),
            alone
        );
        let create = "issue create -T ENG -t 'Login is broken once a password was reset'";
        let expected = format!(
            "ENG-2  Backlog  none  -  Login is broken once a password was reset\nsimilar:\n  \
             ENG-1  Backlog  {FIRST}"
        );
        assert_eq!(cli.text(&format!("{create} --dry-run")), expected);
        assert_eq!(cli.json(create)["similar"][0]["key"], "ENG-1");
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_tool_gives_those_like_a_new_issue(owner: PgPool) {
    let script = |cli: &Cli| {
        cli.text(&format!("issue create -T ENG -t '{FIRST}'"));
        let mut session = Session::start(cli);
        let new = json!({ "team": "ENG", "title": "Sign-in fails with a new password" });
        let made = session.json("topos_create_issue", new);
        assert_eq!(made["similar"][0]["key"], "ENG-1", "{made}");
        let issue = json!({ "issue": "ENG-2", "limit": 1 });
        let similar = session.json("topos_list_similar_issues", issue);
        assert_eq!(similar["items"][0]["key"], "ENG-1", "{similar}");
        assert_eq!(similar["pendingVectors"], 0);
        session.end();
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_search_says_that_an_issue_was_not_read_yet(owner: PgPool) {
    // Nothing reads the issue: `issues` asks for nothing similar.
    let script = |cli: &Cli| {
        for line in ["search dark", "issue similar ENG-1"] {
            let found = cli.run(line);
            let notes = crate::stderr(&found);
            assert_eq!(found.status.code(), Some(0), "{notes}");
            assert!(notes.contains("not read 1 new or changed"), "{notes}");
            let json = cli.run(&format!("{line} -j"));
            assert_eq!(json.stderr, b"");
            let json: Value = serde_json::from_slice(&json.stdout).unwrap();
            assert_eq!(json["pendingVectors"], 1);
        }
    };
    Acme::with(owner, ["Dark mode"]).await.run(script).await;
}
