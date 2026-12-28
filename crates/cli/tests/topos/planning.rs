use sqlx::PgPool;

use crate::{Cli, world};

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_agent_plans_with_nothing_but_topos(owner: PgPool) {
    let server = world::Server::start(owner).await;
    let agent = server.workspace("acme", "caleb").await;
    let cli = Cli {
        login: "/nonexistent".into(),
        url: server.url.clone(),
        token: agent.token,
    };
    let script = move || files_into_a_project(&cli);
    tokio::task::spawn_blocking(script).await.unwrap();
}

fn files_into_a_project(cli: &Cli) {
    cli.text(&["call", "create_team", "key=ENG", "name=Engineering"]);
    let new = ["project", "create", "Login rewrite", "--team", "ENG"];
    let mut with_text = new.to_vec();
    with_text.extend(["--lead", "me", "--description", "The first plan."]);
    assert_eq!(
        cli.text(&with_text),
        "Login rewrite  backlog  ENG  caleb  0 of 0 done"
    );
    let beta = ["milestone", "create", "login rewrite", "Beta"];
    cli.text(&[&beta[..], &["--target", "2027-03-01"]].concat());
    let issue = ["issue", "create", "Fix the login", "--team", "ENG"];
    let plan = ["--project", "Login rewrite", "--milestone", "Beta"];
    cli.text(&[&issue[..], &plan].concat());
    cli.text(&["issue", "create", "Elsewhere", "--team", "ENG"]);
    let filter = "project:\"login rewrite\" milestone:beta";
    let found = cli.text(&["issue", "list", filter]);
    assert_eq!(found, "ENG-1  Backlog  none  -  Fix the login");
    let whole = cli.text(&["issue", "view", "ENG-1"]);
    assert!(whole.contains("project: Login rewrite\nmilestone: Beta"));

    let edit = ["project", "edit", "Login rewrite"];
    let whole = ["--description", "The second plan."];
    cli.text(&[&edit[..], &whole, &["--description-version", "1"]].concat());
    cli.text(&[&edit[..], &["--replace", "second", "third"]].concat());
    let whole = cli.text(&["project", "view", "Login rewrite"]);
    assert!(
        whole.contains("description_version: 3\n\nThe third plan."),
        "{whole}"
    );
    assert!(
        whole.contains("milestone: 0  Beta  target: 2027-03-01"),
        "{whole}"
    );
    let versions = cli.text(&["project", "versions", "Login rewrite"]);
    assert_eq!(versions.lines().count(), 2, "{versions}");
    let first = cli.text(&["project", "versions", "Login rewrite", "1"]);
    assert_eq!(first, "The first plan.");

    let today = jiff::Timestamp::now().to_zoned(jiff::tz::TimeZone::UTC);
    let cycles = format!(
        r#"cycles={{"weeks": 1, "starts_on": "{}", "time_zone": "UTC"}}"#,
        today.date()
    );
    cli.text(&["call", "update_team", "team=ENG", &cycles]);
    cli.text(&["issue", "edit", "ENG-1", "--cycle", "active"]);
    assert!(cli.text(&["issue", "view", "ENG-1"]).contains("\ncycle: 1"));
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_agent_of_an_admin_keeps_the_numbers_of_another_tracker(owner: PgPool) {
    let server = world::Server::start(owner).await;
    let agent = server.acme().await;
    let caleb = server.sign_in("caleb@acme.test").await.open("acme");
    let ann = caleb.invite(&server, "ann@acme.test", "member").await;
    let cli = |token: String| Cli {
        login: "/nonexistent".into(),
        url: server.url.clone(),
        token,
    };
    let member = cli(ann.token("claude", "agent").await.token);
    let admin = cli(agent.token);
    let script = move || {
        let create = |cli: &Cli, title: &str, number: &[&str]| {
            let line = ["issue", "create", "-T", "ENG", "-t", title];
            let output = cli.run(&[&line[..], number].concat());
            let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
            (output.status.code(), text)
        };
        let number = &["--number", "42"][..];
        let (code, refused) = create(&member, "Moved", number);
        assert_eq!(code, Some(4), "{refused}");
        assert!(refused.contains("Only an admin"), "{refused}");
        let (code, made) = create(&admin, "Moved", number);
        assert!(code == Some(0) && made.starts_with("ENG-42  "), "{made}");
        let (_, next) = create(&admin, "Next", &[]);
        assert!(next.starts_with("ENG-43  "), "{next}");
        let (code, taken) = create(&admin, "Another", number);
        assert_eq!(code, Some(5), "{taken}");
        assert!(taken.contains("ENG-42 is taken"), "{taken}");
    };
    tokio::task::spawn_blocking(script).await.unwrap();
}
