use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use serde_json::Value;
use sqlx::PgPool;

use crate::{Cli, world};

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
    let mut command = bare(cli, &["auth", "login", url]);
    let command = command.stdin(Stdio::piped());
    let command = command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    // It may refuse before it reads.
    _ = writeln!(input, "{token}");
    drop(input);
    child.wait_with_output().unwrap()
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_login_is_kept_until_the_logout(owner: PgPool) {
    let server = world::Server::start(owner).await;
    server.workspace("acme", "caleb").await;
    let caleb = server.sign_in("caleb@acme.test").await.open("acme");
    let agent = caleb.token("codex@laptop", "agent").await.token;
    let person = caleb.token("script", "person").await.token;
    let home = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{}", std::process::id()));
    let cli = Cli {
        login: home.join("topos/login.json"),
        url: server.url.clone(),
        token: String::new(),
    };
    let script = move || {
        let page = format!("{}/acme/ENG-1", cli.url);
        let run = |arguments: &[&str]| bare(&cli, arguments).output().unwrap();
        assert_eq!(login(&cli, &page, "topos_wrong").status.code(), Some(4));
        assert_eq!(login(&cli, &page, "").status.code(), Some(2));
        assert_eq!(login(&cli, "notaurl", &agent).status.code(), Some(2));
        assert!(!cli.login.exists());
        assert_eq!(run(&["auth", "status"]).status.code(), Some(4));

        let done = login(&cli, &page, &agent);
        let who = "Signed in as caleb in acme, admin, with codex@laptop  agent.\n";
        assert_eq!(text(&done.stdout), who);
        assert!(!text(&done.stderr).contains("person"));
        let mode = std::fs::metadata(&cli.login).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let status = format!(
            "user: caleb (admin)\nworkspace: acme\nserver: {}\ntoken: codex@laptop  agent\nfrom: {}\n",
            cli.url,
            cli.login.display()
        );
        assert_eq!(text(&run(&["auth", "status"]).stdout), status);
        assert_eq!(text(&run(&["whoami"]).stdout), status);
        let json: Value = serde_json::from_slice(&run(&["me", "-j"]).stdout).unwrap();
        assert_eq!(
            (&json["user"], &json["server"]),
            (&"caleb".into(), &cli.url.as_str().into())
        );

        // The token goes to no server but its own.
        let elsewhere = cli.url.replace("127.0.0.1", "localhost");
        let refused = bare(&cli, &["me"])
            .env("TOPOS_URL", &elsewhere)
            .output()
            .unwrap();
        assert_eq!(refused.status.code(), Some(4));
        let errors = text(&refused.stderr);
        assert!(
            errors.contains(&elsewhere) && errors.contains("TOPOS_TOKEN"),
            "{errors}"
        );

        assert_eq!(
            text(&run(&["auth", "logout"]).stdout),
            "Signed out. The token is revoked.\n"
        );
        assert!(!cli.login.exists());
        assert_eq!(text(&run(&["logout"]).stdout), "No login is saved.\n");
        assert_eq!(
            login(&cli, &page, &agent).status.code(),
            Some(4),
            "it was revoked"
        );

        assert!(text(&login(&cli, &page, &person).stderr).contains("kind `agent`"));
    };
    tokio::task::spawn_blocking(script).await.unwrap();
    std::fs::remove_dir_all(home).unwrap();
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
