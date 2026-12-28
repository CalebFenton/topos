//! The nouns that a workspace is set up with.

use sqlx::PgPool;

use crate::{Acme, Cli};

/// Refused without `--yes`, and nothing changed; then done.
#[track_caller]
fn deletes(cli: &Cli, delete: &str, list: &str, done: &str) {
    let before = cli.text(list);
    let errors = cli.error(2, delete);
    assert!(errors.contains("--yes"), "{delete}: {errors}");
    assert_eq!(cli.text(list), before);
    assert_eq!(cli.text(&format!("{delete} --yes")), done);
    assert_ne!(cli.text(list), before);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn teams(owner: PgPool) {
    let script = |cli: &Cli| {
        let made = cli.text("team create ops Operations");
        assert_eq!(made, "OPS  Operations  new issues: Backlog");
        let named = cli.text("team update OPS --name Core --default-status Todo");
        assert_eq!(named, "OPS  Core  new issues: Todo");
        assert!(cli.text("team list").contains(&named));
        let team = cli.text("team get OPS");
        let review = "\nstatus: In Review  started  tells a person\n";
        assert!(team.contains(review), "{team}");
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn statuses(owner: PgPool) {
    let script = |cli: &Cli| {
        let made = cli.text("status create Blocked -T ENG --category started --position 0");
        assert_eq!(made, "Blocked  started");
        cli.text("status update blocked -T ENG --name Stuck --review true");
        let shown = cli.text("status get stuck -T ENG");
        assert_eq!(shown, "Stuck  started  tells a person");
        let listed = cli.text("status list --team ENG");
        assert!(
            listed.starts_with(&format!("{shown}\nBacklog  backlog\n")),
            "{listed}"
        );
        cli.text("issue create Waits -T ENG -s Stuck");
        cli.error(5, "status delete Stuck -T ENG --yes");
        let delete = "status delete Stuck -T ENG --move-to Todo";
        deletes(cli, delete, "status list ENG", "Deleted status Stuck.");
        assert!(cli.text("issue get ENG-1").starts_with("ENG-1  Todo"));
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn labels(owner: PgPool) {
    let script = |cli: &Cli| {
        let made = cli.text("label create bug --color #D97706");
        assert_eq!(made, "bug  #d97706");
        cli.error(5, "label create Bug");
        let named = cli.text("label update bug --name defect");
        assert_eq!(named, "defect  #d97706");
        assert_eq!(cli.text("label get defect"), named);
        deletes(
            cli,
            "label delete defect",
            "label list",
            "Deleted label defect.",
        );
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn views(owner: PgPool) {
    let script = |cli: &Cli| {
        let made = cli.text("view create Mine --filter assignee:me --sort -due");
        assert_eq!(made, "Mine  filter: assignee:me  sort: -due");
        cli.text("view update Mine --filter team:ENG");
        let shown = "Mine  filter: team:ENG  sort: -due";
        assert_eq!(cli.text("view list"), shown);
        assert_eq!(cli.text("view get mine"), shown);
        assert!(cli.text("issue list --view mine").starts_with("ENG-1 "));
        deletes(cli, "view delete Mine", "view list", "Deleted view Mine.");
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn cycles(owner: PgPool) {
    let script = |cli: &Cli| {
        let team = cli.text("team update ENG --cycle-weeks 2");
        assert!(team.ends_with("  cycles of 2 weeks"), "{team}");
        let list = cli.text("cycle list ENG");
        assert!(list.starts_with("ENG cycle 1  active  "), "{list}");
        let next = cli.text("cycle get next -T ENG");
        assert!(next.starts_with("ENG cycle 2  upcoming  "), "{next}");
        cli.text("issue update ENG-1 --cycle active");
        assert!(cli.text("issue get ENG-1").contains("\ncycle: 1"));
        assert!(cli.text("issue list --cycle active").starts_with("ENG-1 "));
        cli.error(3, "cycle get 9 -T ENG");
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn favorites(owner: PgPool) {
    let script = |cli: &Cli| {
        cli.text("view create 'Urgent bugs' --filter priority:urgent");
        let view = cli.text("favorite create view 'Urgent bugs'");
        assert!(view.starts_with("view  "), "{view}");
        let issue = cli.text("favorite add issue ENG-1");
        assert_eq!(cli.text("favorite list"), format!("{view}\n{issue}"));
        let gone = cli.text("favorite delete issue ENG-1");
        assert_eq!(gone, "Deleted favorite ENG-1.");
        assert_eq!(cli.text("favorite list"), view);
        cli.error(3, "favorite create project None");
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_workspace(owner: PgPool) {
    let acme = Acme::start(owner).await;
    let caleb = acme.caleb().await;
    let new = serde_json::json!({ "emails": ["dora@acme.test"], "role": "member" });
    caleb.post("/invitations", new).await;
    let script = |cli: &Cli| {
        assert_eq!(cli.text("workspace get"), "acme  acme");
        assert_eq!(cli.text("workspace github"), "GitHub is not connected.");
        let invited = cli.text("workspace invitations");
        let dora = "dora@acme.test  member  invited by caleb  expires: ";
        assert!(invited.starts_with(dora), "{invited}");
    };
    acme.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn people(owner: PgPool) {
    let acme = Acme::start(owner).await;
    let caleb = acme.caleb().await;
    caleb
        .invite(&acme.server, "ben@example.com", "member")
        .await;
    let admin = acme.person().await;
    let script = move |agent: &Cli| {
        let list = agent.text("user list");
        let ben = "ben  A Person  ben@example.com  member\n";
        assert!(list.starts_with(ben), "{list}");
        assert!(agent.text("user get me").starts_with("caleb "));
        agent.error(4, "user update ben --role admin");
        agent.error(4, "user remove ben --yes");
        let ben = admin.text("user update ben --role admin");
        assert_eq!(ben, "ben  A Person  ben@example.com  admin");
        deletes(
            &admin,
            "user remove ben",
            "user get ben",
            &format!("{ben}  (left)"),
        );
    };
    acme.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn tokens(owner: PgPool) {
    let acme = Acme::start(owner).await;
    let admin = acme.person().await;
    let script = move |agent: &Cli| {
        let list = agent.text("token list");
        assert!(list.contains("laptop  person  last used: "), "{list}");
        assert!(agent.text("token get me").starts_with("test  agent  "));
        let refused = agent.error(4, "token create --name x");
        let page = format!("{}/acme/settings/tokens", agent.url);
        assert!(refused.contains(&page), "{refused}");
        agent.error(4, "token delete laptop");
        assert_eq!(admin.text("token delete test"), "Revoked token test.");
        agent.error(4, "token list");
    };
    acme.run(script).await;
}
