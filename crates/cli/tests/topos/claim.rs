use serde_json::json;
use sqlx::PgPool;

use crate::{Cli, world};

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_has_one_taker(owner: PgPool) {
    let server = world::Server::start(owner).await;
    let agent = server.acme().await;
    let caleb = server.sign_in("caleb@acme.test").await.open("acme");
    caleb.invite(&server, "ben@example.com", "member").await;
    agent
        .issues(["Free", "Of ben", "Mine", "Done", "Gone", "Raced"])
        .await;
    let ben = json!({ "assignee": "ben", "status": "Todo" });
    agent.patch("/issues/ENG-2", ben).await.unwrap();
    agent
        .patch("/issues/ENG-3", json!({ "assignee": "caleb" }))
        .await
        .unwrap();
    agent
        .patch("/issues/ENG-4", json!({ "status": "Done" }))
        .await
        .unwrap();
    agent.delete("/issues/ENG-5").await.unwrap();
    let cli = Cli {
        login: "/nonexistent".into(),
        url: server.url.clone(),
        token: agent.token.clone(),
    };
    let script = move || {
        let refused = |issue: &str| {
            let head = cli.text(&["changes", "--after", "0", "-l", "200"]);
            let output = cli.run(&["issue", "claim", issue]);
            assert_eq!(output.status.code(), Some(5), "{issue}");
            assert_eq!(output.stdout, b"");
            assert_eq!(cli.text(&["changes", "--after", "0", "-l", "200"]), head);
            String::from_utf8(output.stderr).unwrap()
        };
        let dry = cli.text(&["issue", "claim", "ENG-1", "--dry-run"]);
        assert!(
            dry.starts_with("ENG-1  In Progress  none  -  Free\nClaimed. "),
            "{dry}"
        );
        assert_eq!(cli.text(&["issue", "claim", "ENG-1"]), dry);
        let taken = refused("ENG-1");
        let mut lines = taken.lines();
        let first = lines.next().unwrap();
        let started = "toposctl: ENG-1 is In Progress already. Nothing was changed. \
                       It is In Progress since ";
        assert!(first.starts_with(started), "{taken}");
        assert!(first.ends_with(" by caleb (agent test)."), "{taken}");
        let assigned = "toposctl: ENG-2 is assigned to ben. Nothing was changed.\n";
        let taken = refused("ENG-2");
        assert!(taken.starts_with(assigned), "{taken}");
        // It waits for the agent's own person, and stays theirs.
        let mine = cli.text(&["start", "ENG-3"]);
        assert!(mine.starts_with("ENG-3  In Progress  none  caleb  Mine\n"));
        assert!(refused("ENG-4").contains("ENG-4 is closed (Done)"));
        assert!(refused("ENG-5").contains("ENG-5 is in the trash"));
        assert_eq!(
            cli.run(&["issue", "claim", "ENG-99"]).status.code(),
            Some(3)
        );

        let claims: Vec<_> = (0..8)
            .map(|_| cli.command(&["issue", "claim", "ENG-6"]).spawn().unwrap())
            .collect();
        let codes = claims
            .into_iter()
            .map(|mut claim| claim.wait().unwrap().code());
        let mut codes: Vec<_> = codes.map(Option::unwrap).collect();
        codes.sort_unstable();
        assert_eq!(codes, [0, 5, 5, 5, 5, 5, 5, 5]);
    };
    tokio::task::spawn_blocking(script).await.unwrap();
}
