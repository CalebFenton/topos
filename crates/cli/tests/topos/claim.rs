use serde_json::json;
use sqlx::PgPool;

use crate::{Acme, Cli};

/// Refused, and nothing changed.
#[track_caller]
fn refused(cli: &Cli, issue: &str) -> String {
    let changes = "changes --after 0 -l 200";
    let before = cli.text(changes);
    let errors = cli.error(5, &format!("issue claim {issue}"));
    assert_eq!(cli.text(changes), before);
    errors
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_claimed_issue_is_started_and_says_who_has_it(owner: PgPool) {
    let script = |cli: &Cli| {
        let dry = cli.text("issue claim ENG-1 --dry-run");
        let claimed = "ENG-1  In Progress  none  -  Free\nClaimed. ";
        assert!(dry.starts_with(claimed), "{dry}");
        assert_eq!(cli.text("issue claim ENG-1"), dry);
        let taken = refused(cli, "ENG-1");
        let started = "toposctl: ENG-1 is In Progress already. Nothing was changed.\n";
        assert!(taken.starts_with(started), "{taken}");
        let holder = taken.lines().last().unwrap();
        assert!(holder.starts_with("It is In Progress since "), "{taken}");
        assert!(holder.ends_with(" by caleb (agent test)."), "{taken}");
    };
    Acme::with(owner, ["Free"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_issue_of_another_person_cannot_be_claimed(owner: PgPool) {
    let acme = Acme::with(owner, ["Of ben", "Of my person"]).await;
    let caleb = acme.caleb().await;
    caleb
        .invite(&acme.server, "ben@example.com", "member")
        .await;
    for (issue, person) in [("ENG-1", "ben"), ("ENG-2", "caleb")] {
        let assign = json!({ "assignee": person });
        let path = format!("/issues/{issue}");
        acme.agent.patch(&path, assign).await.unwrap();
    }
    let script = |cli: &Cli| {
        let taken = refused(cli, "ENG-1");
        let assigned = "toposctl: ENG-1 is assigned to ben. Nothing was changed.\n";
        assert!(taken.starts_with(assigned), "{taken}");
        // It waits for the agent's own person, and stays theirs.
        let mine = cli.text("issue claim ENG-2");
        assert!(
            mine.starts_with("ENG-2  In Progress  none  caleb  "),
            "{mine}"
        );
    };
    acme.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_that_is_over_cannot_be_claimed(owner: PgPool) {
    let script = |cli: &Cli| {
        cli.text("issue update ENG-1 --status Done");
        cli.text("issue delete ENG-2");
        assert!(refused(cli, "ENG-1").contains("ENG-1 is closed (Done)"));
        assert!(refused(cli, "ENG-2").contains("ENG-2 is in the trash"));
        cli.error(3, "issue claim ENG-99");
    };
    Acme::with(owner, ["Done", "Gone"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn of_eight_agents_at_once_one_gets_the_issue(owner: PgPool) {
    let script = |cli: &Cli| {
        let claim = |_| cli.command("issue claim ENG-1").spawn().unwrap();
        let claims: Vec<_> = (0..8).map(claim).collect();
        let codes = claims.into_iter().map(|mut claim| claim.wait().unwrap());
        let mut codes: Vec<_> = codes.map(|status| status.code().unwrap()).collect();
        codes.sort_unstable();
        assert_eq!(codes, [0, 5, 5, 5, 5, 5, 5, 5]);
    };
    Acme::with(owner, ["Raced"]).await.run(script).await;
}
