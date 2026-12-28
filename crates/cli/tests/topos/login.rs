use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::Value;
use sqlx::PgPool;

use crate::{Acme, Cli, Scratch};

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

/// Without the variables that `Cli` sets.
fn bare(cli: &Cli, arguments: &[&str]) -> Command {
    let mut command = cli.command(arguments);
    command.env_remove("TOPOS_URL").env_remove("TOPOS_TOKEN");
    command
}

fn login(cli: &Cli, url: &str, token: &str) -> Output {
    let signed_out = Cli {
        login: cli.login.clone(),
        ..Cli::new("", "")
    };
    signed_out.piped(&["auth", "login", url], token)
}

/// `toposctl` with a file for its login, and no other word of who calls.
struct Home(Cli, Scratch);

impl Home {
    fn new(url: &str) -> Self {
        let scratch = Scratch::new();
        let mut cli = Cli::new(url, "");
        cli.login = scratch.path("topos/login.json").into();
        Self(cli, scratch)
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_wrong_login_is_not_saved(owner: PgPool) {
    let script = |agent: &Cli| {
        let Home(cli, _scratch) = Home::new(&agent.url);
        for (url, token, code) in [
            (agent.url.as_str(), "topos_wrong", 4),
            (&agent.url, "", 2),
            ("notaurl", &agent.token, 2),
        ] {
            let refused = login(&cli, url, token);
            assert_eq!(refused.status.code(), Some(code), "{url} {token}");
        }
        assert!(!cli.login.exists());
        let status = bare(&cli, &["auth", "status"]).output().unwrap();
        assert_eq!(status.status.code(), Some(4));
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_login_is_kept_for_its_server_and_its_user(owner: PgPool) {
    let script = |agent: &Cli| {
        let Home(cli, _scratch) = Home::new(&agent.url);
        let run = |arguments: &[&str]| bare(&cli, arguments).output().unwrap();
        let done = login(&cli, &format!("{}/acme/ENG-1", cli.url), &agent.token);
        let who = "Signed in as caleb in acme, admin, with test  agent.\n";
        assert_eq!(text(&done.stdout), who);
        assert!(!text(&done.stderr).contains("person"));
        let mode = std::fs::metadata(&cli.login).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let status = format!(
            "user: caleb (admin)\nworkspace: acme\nserver: {}\ntoken: test  agent\nfrom: {}\n",
            cli.url,
            cli.login.display()
        );
        assert_eq!(text(&run(&["auth", "status"]).stdout), status);
        let json: Value = serde_json::from_slice(&run(&["me", "-j"]).stdout).unwrap();
        assert_eq!(json["user"], "caleb");
        assert_eq!(json["server"], cli.url.as_str());

        // The token goes to no server but its own.
        let elsewhere = cli.url.replace("127.0.0.1", "localhost");
        let mut command = bare(&cli, &["me"]);
        let refused = command.env("TOPOS_URL", &elsewhere).output().unwrap();
        assert_eq!(refused.status.code(), Some(4));
        let errors = text(&refused.stderr);
        assert!(errors.contains(&elsewhere), "{errors}");
        assert!(errors.contains("TOPOS_TOKEN"), "{errors}");
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_logout_revokes_the_token(owner: PgPool) {
    let script = |agent: &Cli| {
        let Home(cli, _scratch) = Home::new(&agent.url);
        login(&cli, &cli.url, &agent.token);
        let logout = || bare(&cli, &["auth", "logout"]).output().unwrap();
        assert_eq!(
            text(&logout().stdout),
            "Signed out. The token is revoked.\n"
        );
        assert!(!cli.login.exists());
        assert_eq!(text(&logout().stdout), "No login is saved.\n");
        let again = login(&cli, &cli.url, &agent.token);
        assert_eq!(again.status.code(), Some(4), "it was revoked");
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_token_of_a_person_comes_with_a_warning(owner: PgPool) {
    let acme = Acme::start(owner).await;
    let person = acme.person().await;
    let script = move |_: &Cli| {
        let Home(cli, _scratch) = Home::new(&person.url);
        let done = login(&cli, &cli.url, &person.token);
        assert!(text(&done.stderr).contains("kind `agent`"));
    };
    acme.run(script).await;
}

/// None of these may send a request: the saved login is of the workspace where people work.
#[test]
fn nothing_is_guessed_about_the_connection() {
    let home =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("no-{}", std::process::id()));
    std::fs::create_dir_all(home.join("topos")).unwrap();
    let file = home.join("topos/login.json");
    let cli = Cli {
        login: file.clone(),
        url: String::new(),
        token: String::new(),
    };
    let run = |set: &[(&str, &str)]| {
        let mut command = bare(&cli, &["issue", "list"]);
        let output = command.envs(set.iter().copied()).output().unwrap();
        (output.status.code().unwrap(), text(&output.stderr))
    };
    let signed_out = "toposctl: Not signed in. Run: toposctl auth login https://HOST < TOKEN-FILE\n\
                      or set TOPOS_URL and TOPOS_TOKEN.\n";
    assert_eq!(run(&[]), (4, signed_out.to_owned()));
    let (code, errors) = run(&[("TOPOS_TOKEN", "topos_x")]);
    assert!(code == 4 && errors.contains("TOPOS_URL is not"), "{errors}");
    let (code, errors) = run(&[("TOPOS_URL", "http://127.0.0.1:1")]);
    assert!(
        code == 4 && errors.contains("Not signed in to http://127.0.0.1:1."),
        "{errors}"
    );
    let (code, errors) = run(&[("TOPOS_URL", "notaurl"), ("TOPOS_TOKEN", "topos_x")]);
    assert!(
        code == 2 && errors.contains("TOPOS_URL \"notaurl\" is not"),
        "{errors}"
    );

    std::fs::write(&file, "{ \"server\": ").unwrap();
    let (code, errors) = run(&[]);
    assert!(
        code == 4 && errors.contains(file.to_str().unwrap()),
        "{errors}"
    );

    // This is a debug build: it leaves the login of the user alone, wherever that is.
    std::fs::write(
        &file,
        r#"{ "server": "http://127.0.0.1:1", "token": "topos_x" }"#,
    )
    .unwrap();
    assert_eq!(run(&[]).0, 1, "a named file is read");
    let mut command = bare(&cli, &["issue", "list"]);
    let command = command
        .env_remove("TOPOS_CONFIG")
        .env("XDG_CONFIG_HOME", &home);
    let output = command.output().unwrap();
    assert_eq!(
        (output.status.code(), text(&output.stderr)),
        (Some(4), signed_out.to_owned())
    );
    std::fs::remove_dir_all(home).unwrap();
}
