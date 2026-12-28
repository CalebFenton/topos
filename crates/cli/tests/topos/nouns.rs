use sqlx::PgPool;

use crate::{Cli, world};

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_workspace_is_set_up_from_the_shell(owner: PgPool) {
    let server = world::Server::start(owner).await;
    let agent = server.workspace("acme", "caleb").await;
    let caleb = server.sign_in("caleb@acme.test").await.open("acme");
    caleb.invite(&server, "ben@example.com", "member").await;
    let cli = |token: String| Cli {
        login: "/nonexistent".into(),
        url: server.url.clone(),
        token,
    };
    let admin = cli(caleb.token("laptop", "person").await.token);
    let agent = cli(agent.token);
    let script = move || {
        teams_and_statuses(&agent);
        labels_and_views(&agent);
        cycles(&agent);
        users(&agent, &admin);
        tokens(&agent, &admin);
    };
    tokio::task::spawn_blocking(script).await.unwrap();
}

/// Refused without `--yes`, and nothing changed; then done.
fn deletes(cli: &Cli, line: &[&str], list: &[&str], done: &str) {
    let before = cli.text(list);
    let refused = cli.run(line);
    let errors = String::from_utf8(refused.stderr).unwrap();
    assert_eq!(refused.status.code(), Some(2), "{line:?}: {errors}");
    assert!(errors.contains("--yes"), "{line:?}: {errors}");
    assert_eq!(cli.text(list), before);
    assert_eq!(cli.text(&[line, &["--yes"]].concat()), done);
    assert_ne!(cli.text(list), before);
}

fn teams_and_statuses(cli: &Cli) {
    let made = cli.text(&["team", "create", "eng", "Engineering"]);
    assert_eq!(made, "ENG  Engineering  new issues: Backlog");
    let named = cli.text(&[
        "team",
        "update",
        "ENG",
        "--name",
        "Core",
        "--default-status",
        "Todo",
    ]);
    assert_eq!(named, "ENG  Core  new issues: Todo");
    assert_eq!(cli.text(&["team", "list"]), named);
    let blocked = "status create Blocked -T ENG --category started --position 0";
    let blocked = cli.text(&blocked.split(' ').collect::<Vec<_>>());
    assert_eq!(blocked, "Blocked  started");
    cli.text(&[
        "status", "update", "blocked", "-T", "ENG", "--name", "Stuck", "--review", "true",
    ]);
    let list = ["status", "list", "--team", "ENG"];
    let listed = cli.text(&list);
    assert!(
        listed.starts_with("Stuck  started  tells a person\nBacklog  backlog\n"),
        "{listed}"
    );
    let team = cli.text(&["team", "get", "ENG"]);
    assert!(
        team.contains("\nstatus: In Review  started  tells a person\n"),
        "{team}"
    );
    cli.text(&["issue", "create", "Waits", "-T", "ENG", "-s", "Stuck"]);
    let delete = ["status", "delete", "Stuck", "-T", "ENG"];
    let used = cli.run(&[&delete[..], &["--yes"]].concat());
    assert_eq!(used.status.code(), Some(5));
    let delete = [&delete[..], &["--move-to", "Todo"]].concat();
    deletes(cli, &delete, &list, "Deleted status Stuck.");
    assert!(cli.text(&["get", "ENG-1"]).starts_with("ENG-1  Todo"));
}

fn labels_and_views(cli: &Cli) {
    assert_eq!(
        cli.text(&["label", "create", "bug", "--color", "#D97706"]),
        "bug  #d97706"
    );
    let taken = cli.run(&["label", "create", "Bug"]);
    assert_eq!(taken.status.code(), Some(5));
    assert_eq!(
        cli.text(&["label", "update", "bug", "--name", "defect"]),
        "defect  #d97706"
    );
    deletes(
        cli,
        &["label", "delete", "defect"],
        &["label", "list"],
        "Deleted label defect.",
    );

    let view = [
        "view",
        "create",
        "Mine",
        "--filter",
        "assignee:me",
        "--sort",
        "-due",
    ];
    assert_eq!(cli.text(&view), "Mine  filter: assignee:me  sort: -due");
    cli.text(&["view", "update", "Mine", "--filter", "team:ENG"]);
    assert_eq!(
        cli.text(&["view", "list"]),
        "Mine  filter: team:ENG  sort: -due"
    );
    assert!(
        cli.text(&["issue", "list", "--view", "mine"])
            .starts_with("ENG-1 ")
    );
    let project = ["project", "create", "Login", "-T", "ENG"];
    cli.text(&project);
    cli.text(&["milestone", "create", "Login", "Beta"]);
    let list = ["milestone", "list", "Login"];
    deletes(
        cli,
        &["milestone", "delete", "Login", "Beta"],
        &list,
        "Deleted milestone Beta.",
    );
    deletes(
        cli,
        &["project", "delete", "Login"],
        &["project", "list"],
        "Deleted project Login.",
    );
    deletes(
        cli,
        &["view", "delete", "Mine"],
        &["view", "list"],
        "Deleted view Mine.",
    );
}

fn cycles(cli: &Cli) {
    let team = cli.text(&["team", "update", "ENG", "--cycle-weeks", "2"]);
    assert!(team.ends_with("  cycles of 2 weeks"), "{team}");
    let list = cli.text(&["cycle", "list", "ENG"]);
    assert!(list.starts_with("ENG cycle 1  active  "), "{list}");
    let next = cli.text(&["cycle", "get", "next", "-T", "ENG"]);
    assert!(next.starts_with("ENG cycle 2  upcoming  "), "{next}");
    cli.text(&["issue", "update", "ENG-1", "--cycle", "active"]);
    assert!(
        cli.text(&["issue", "list", "--cycle", "active"])
            .starts_with("ENG-1 ")
    );
    let none = cli.run(&["cycle", "get", "9", "-T", "ENG"]);
    assert_eq!(none.status.code(), Some(3));
}

fn users(agent: &Cli, admin: &Cli) {
    let list = agent.text(&["user", "list"]);
    assert!(
        list.starts_with("ben  A Person  ben@example.com  member\n"),
        "{list}"
    );
    assert!(agent.text(&["user", "get", "me"]).starts_with("caleb "));
    assert_eq!(
        agent
            .run(&["user", "update", "ben", "--role", "admin"])
            .status
            .code(),
        Some(4)
    );
    assert_eq!(
        agent.run(&["user", "remove", "ben", "--yes"]).status.code(),
        Some(4)
    );
    let ben = admin.text(&["user", "update", "ben", "--role", "admin"]);
    assert_eq!(ben, "ben  A Person  ben@example.com  admin");
    let gone = format!("{ben}  (left)");
    deletes(
        admin,
        &["user", "remove", "ben"],
        &["user", "get", "ben"],
        &gone,
    );
}

fn tokens(agent: &Cli, admin: &Cli) {
    let list = agent.text(&["token", "list"]);
    assert!(list.contains("laptop  person  last used: "), "{list}");
    for line in [
        &["token", "create", "--name", "x"][..],
        &["call", "create_token", "name=x"],
    ] {
        let refused = agent.run(line);
        assert_eq!(refused.status.code(), Some(4), "{line:?}");
        let errors = String::from_utf8(refused.stderr).unwrap();
        let page = format!("{}/acme/settings/tokens", agent.url);
        assert!(errors.contains(&page), "{errors}");
    }
    assert_eq!(
        agent.run(&["token", "delete", "laptop"]).status.code(),
        Some(4)
    );
    assert_eq!(
        admin.text(&["token", "delete", "test"]),
        "Revoked token test."
    );
    assert_eq!(agent.run(&["token", "list"]).status.code(), Some(4));
}
