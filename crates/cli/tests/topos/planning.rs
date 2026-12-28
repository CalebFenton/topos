use sqlx::PgPool;

use crate::{Acme, Cli, keys};

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_is_planned_into_a_project_and_a_milestone(owner: PgPool) {
    let script = |cli: &Cli| {
        let made = cli.text("project create 'Login rewrite' -T ENG --lead me");
        assert_eq!(made, "Login rewrite  backlog  ENG  caleb  0 of 0 done");
        cli.text("milestone create 'login rewrite' Beta --target 2027-03-01");
        let beta = cli.text("milestone get 'login rewrite' beta");
        assert_eq!(beta, "0  Beta  target: 2027-03-01");
        cli.text("issue create Planned -T ENG --project 'Login rewrite' --milestone Beta");
        let found = cli.text("issue list 'project:\"login rewrite\" milestone:beta'");
        assert_eq!(found, "ENG-2  Backlog  none  -  Planned");
        let whole = cli.text("issue get ENG-2");
        let plan = "project: Login rewrite\nmilestone: Beta";
        assert!(whole.contains(plan), "{whole}");
        let project = cli.text("project get 'Login rewrite'");
        assert!(project.contains(&format!("milestone: {beta}")), "{project}");
    };
    Acme::with(owner, ["Elsewhere"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_project_keeps_the_texts_that_were_replaced(owner: PgPool) {
    let script = |cli: &Cli| {
        cli.text("project create Login -T ENG --description 'The first plan.'");
        let second = "--description 'The second plan.' --description-version 1";
        cli.text(&format!("project update Login {second}"));
        cli.text("project update Login --replace second third");
        let whole = cli.text("project get Login");
        let text = "descriptionVersion: 3\n\nThe third plan.";
        assert!(whole.contains(text), "{whole}");
        assert_eq!(keys(&cli.text("project versions Login")), ["2", "1"]);
        assert_eq!(cli.text("project versions Login 1"), "The first plan.");
    };
    Acme::start(owner).await.run(script).await;
}

/// Refused without `--yes`; then gone.
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_project_and_its_milestones_are_deleted_only_with_yes(owner: PgPool) {
    let script = |cli: &Cli| {
        cli.text("project create Login -T ENG");
        cli.text("milestone create Login Beta");
        for (delete, list) in [
            ("milestone delete Login Beta", "milestone list Login"),
            ("project delete Login", "project list"),
        ] {
            assert!(cli.error(2, delete).contains("--yes"), "{delete}");
            assert_eq!(cli.text(list).lines().count(), 1);
            cli.text(&format!("{delete} --yes"));
            assert_eq!(cli.text(list), "", "{delete}");
        }
    };
    Acme::start(owner).await.run(script).await;
}
