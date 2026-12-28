//! One test for each exit code, and for each thing that once sent an agent the wrong way.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::process::{Output, Stdio};

use serde_json::Value;
use sqlx::PgPool;

use crate::{Cli, world};

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

/// The error object; stdout has nothing and stderr one line.
#[track_caller]
fn error(output: &Output) -> Value {
    let errors = text(&output.stderr);
    assert!(output.stdout.is_empty(), "{output:?}");
    assert_eq!(errors.lines().count(), 1, "{errors}");
    let error: Value = serde_json::from_str(&errors).unwrap();
    let error = error["error"].clone();
    let code = i64::from(output.status.code().unwrap());
    assert_eq!(error["exitCode"], code, "{error}");
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|text| !text.is_empty())
    );
    error
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_failure_says_what_to_do_next(owner: PgPool) {
    let server = world::Server::start(owner).await;
    let agent = server.acme().await;
    let caleb = server.sign_in("caleb@acme.test").await.open("acme");
    let reader = caleb.token("reviewer", "read_only").await.token;
    agent
        .post("/labels", serde_json::json!({ "name": "bug" }))
        .await;
    agent.issues(["One", "Two", "Three"]).await;
    let cli = Cli {
        login: "/nonexistent".into(),
        url: server.url.clone(),
        token: agent.token.clone(),
    };
    let reader = Cli {
        login: cli.login.clone(),
        url: cli.url.clone(),
        token: reader,
    };
    let script = move || {
        wrong_commands(&cli);
        unknown_names(&cli);
        conflicts(&cli);
        needs_a_person(&cli, &reader);
        no_answer(&cli);
        empty_and_whole(&cli);
        takes_urls_and_text(&cli);
        prints_one_document(&cli);
    };
    tokio::task::spawn_blocking(script).await.unwrap();
}

fn wrong_commands(cli: &Cli) {
    let head = cli.text(&["changes", "--after", "0"]);
    for (line, message) in [
        (
            "issue update ENG-1 --stat Todo",
            "issue update has no flag --stat. Did you mean --status?",
        ),
        (
            "issue update ENG-1",
            "Nothing to change. Give a flag such as --status or --add-label.",
        ),
        (
            "issue update ENG-1 --expect status=Todo",
            "Nothing to change.",
        ),
        ("issue list --limit 900", "--limit: "),
        ("issue create -T ENG", "issue create needs <TITLE>."),
        ("issue create -T ENG -t Bad --estimate 9999", "--estimate: "),
        ("label create none", "\"none\" has a meaning"),
        (
            "issue merge ENG-1 --into ENG-2",
            "Merging ENG-1 into ENG-2 cannot be undone.",
        ),
        ("project update Login", "Nothing to change."),
        ("issue list --view", "--view needs a value."),
        ("issue list --label=", "--label needs a value."),
    ] {
        let words: Vec<_> = line.split(' ').collect();
        let wrong = cli.run(&words);
        assert_eq!(wrong.status.code(), Some(2), "{line}");
        assert!(wrong.stdout.is_empty(), "{line}");
        let errors = text(&wrong.stderr);
        assert!(errors.starts_with("toposctl: "), "{errors}");
        assert!(errors.contains(message), "{line}: {errors}");
        // JSON is JSON wherever `-j` stands.
        for words in [
            [&words[..], &["-j"]].concat(),
            [&["--json"], &words[..]].concat(),
        ] {
            let error = error(&cli.run(&words));
            assert_eq!(error["code"], "usage", "{words:?}");
            assert!(
                error["message"].as_str().unwrap().contains(message),
                "{error}"
            );
        }
    }
    let merge = cli.run(&["issue", "merge", "ENG-1", "--into", "ENG-2"]);
    let instead = "toposctl relation create ENG-1 duplicate_of ENG-2";
    assert!(text(&merge.stderr).contains(instead));
    let flags = text(&cli.run(&["issue", "update", "ENG-1", "--stat", "x"]).stderr);
    assert!(
        flags.contains("\nFlags: -s/--status --category "),
        "{flags}"
    );
    assert!(
        !flags.contains("tip:") && !flags.contains("-- --"),
        "{flags}"
    );
    assert_eq!(cli.text(&["changes", "--after", "0"]), head);
}

fn unknown_names(cli: &Cli) {
    let update = ["issue", "update", "ENG-1", "--status", "Dnoe"];
    let wrong = cli.run(&update);
    assert_eq!(wrong.status.code(), Some(3));
    let errors = text(&wrong.stderr);
    let message = "toposctl: Team ENG has no status \"Dnoe\". Available: Done, ";
    assert!(
        errors.starts_with(message) && errors.lines().count() == 1,
        "{errors}"
    );
    let error_of = |words: &[&str]| error(&cli.run(&[words, &["-j"]].concat()));
    let status = error_of(&update);
    assert_eq!(status["code"], "not_found");
    assert_eq!(status["type"], "/problems/validation-failed");
    assert_eq!(status["candidates"][0], "Done");
    assert_eq!(status["fields"][0]["flag"], "--status");
    assert!(status["requestId"].is_string());

    let label = text(
        &cli.run(&["issue", "update", "ENG-1", "--add-label", "nope"])
            .stderr,
    );
    assert_eq!(label, "toposctl: No label \"nope\". Available: bug\n");
    let missing = text(&cli.run(&["issue", "get", "ENG-999"]).stderr);
    assert_eq!(missing, "toposctl: No issue ENG-999.\n");
    assert_eq!(
        error_of(&["issue", "get", "ENG-999"])["type"],
        "/problems/not-found"
    );
    // A list has its names in a filter, which is no flag.
    let listed = cli.run(&["issue", "list", "--status", "Nope"]);
    assert_eq!(listed.status.code(), Some(3));
    assert!(text(&listed.stderr).starts_with("toposctl: No status \"Nope\". Available: "));
}

fn conflicts(cli: &Cli) {
    let expect = [
        "issue",
        "update",
        "ENG-1",
        "-s",
        "Todo",
        "--expect",
        "status=Done",
    ];
    let lost = error(&cli.run(&[&expect[..], &["-j"]].concat()));
    assert_eq!(
        (&lost["code"], &lost["type"]),
        (&"conflict".into(), &"/problems/value-changed".into())
    );
    assert_eq!(lost["current"]["status"], "Backlog");
    assert!(text(&cli.run(&expect).stderr).contains("Current: {\"status\":\"Backlog\"}"));
    let taken = error(&cli.run(&["label", "create", "bug", "-j"]));
    assert_eq!(
        (&taken["type"], &taken["existing"]),
        (&"/problems/name-taken".into(), &"bug".into())
    );
    cli.text(&["issue", "delete", "ENG-3"]);
    let trashed = cli.run(&["issue", "update", "ENG-3", "-r", "low"]);
    assert_eq!(trashed.status.code(), Some(5));
    cli.text(&["issue", "restore", "ENG-3"]);
}

fn needs_a_person(cli: &Cli, reader: &Cli) {
    let mut wrong = cli.command(&["issue", "list", "-j"]);
    let wrong = wrong.env("TOPOS_TOKEN", "topos_wrong").output().unwrap();
    let wrong = error(&wrong);
    assert_eq!(
        (&wrong["code"], &wrong["type"]),
        (&"auth".into(), &"/problems/unauthenticated".into())
    );
    assert!(
        wrong["message"]
            .as_str()
            .unwrap()
            .contains("toposctl auth login")
    );
    let refused = error(&reader.run(&["issue", "create", "x", "-T", "ENG", "-j"]));
    assert_eq!(
        (&refused["code"], &refused["type"]),
        (&"auth".into(), &"/problems/forbidden".into())
    );
}

fn no_answer(cli: &Cli) {
    let away = Cli {
        login: cli.login.clone(),
        url: "http://127.0.0.1:1".to_owned(),
        token: cli.token.clone(),
    };
    let create = ["issue", "create", "x", "--team", "ENG"];
    let lost = away.run(&create);
    assert_eq!(lost.status.code(), Some(1));
    let errors = text(&lost.stderr);
    let reason = "toposctl: No answer from http://127.0.0.1:1: Connection refused";
    assert!(errors.starts_with(reason), "{errors}");
    assert!(errors.contains("--idempotency-key cli-"), "{errors}");
    let lost = error(&away.run(&[&create[..], &["-j"]].concat()));
    assert_eq!(lost["code"], "error");
    assert!(lost["retryKey"].as_str().unwrap().starts_with("cli-"));
    let read = error(&away.run(&["issue", "list", "-j"]));
    assert!(read.get("retryKey").is_none(), "{read}");
    let dry = error(&away.run(&[&create[..], &["-j", "--dry-run"]].concat()));
    assert!(dry.get("retryKey").is_none(), "{dry}");
}

fn piped(cli: &Cli, arguments: &[&str], input: &str) -> Output {
    let mut command = cli.command(arguments);
    let command = command.stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut child = command.stderr(Stdio::piped()).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).unwrap();
    drop(stdin);
    child.wait_with_output().unwrap()
}

fn empty_and_whole(cli: &Cli) {
    let head = cli.text(&["changes", "--after", "0", "-l", "200"]);
    let create = ["issue", "create", "-T", "ENG", "-t", "Empty"];
    for more in [["-d", "-"], ["--description-file", "-"]] {
        let empty = piped(cli, &[&create[..], &more].concat(), "");
        assert_eq!(empty.status.code(), Some(2));
        assert!(text(&empty.stderr).contains("stdin was empty"));
    }
    let comment = ["comment", "create", "ENG-1"];
    assert_eq!(
        cli.run(&[&comment[..], &["-b", ""]].concat()).status.code(),
        Some(2)
    );
    assert_eq!(cli.text(&["changes", "--after", "0", "-l", "200"]), head);
    let whole = piped(
        cli,
        &[&comment[..], &["--body-file", "-"]].concat(),
        "`a` $b\n",
    );
    assert!(whole.status.success());
    assert!(cli.text(&["issue", "get", "ENG-1"]).ends_with("\n  `a` $b"));

    // A description that is there is not lost unseen.
    cli.text(&["issue", "update", "ENG-1", "-d", "First."]);
    let unread = cli.run(&["issue", "update", "ENG-1", "-d", "Second."]);
    assert_eq!(unread.status.code(), Some(2));
    let errors = text(&unread.stderr);
    assert!(
        errors.contains("send its --description-version, or change a part with --replace"),
        "{errors}"
    );
}

fn takes_urls_and_text(cli: &Cli) {
    let url = format!("{}/acme/ENG-1?tab=x", cli.url);
    assert!(cli.text(&["issue", "get", &url]).starts_with("ENG-1  "));
    assert!(
        cli.text(&["show", "ENG-1", "--comments"])
            .starts_with("ENG-1  ")
    );
    let done = cli.text(&["issue", "update", &url, "ENG-2", "--category", "completed"]);
    assert!(
        done.starts_with("ENG-1  Done") && done.contains("\nENG-2  Done"),
        "{done}"
    );
    let open = cli.text(&["issue", "list", "--open", "-T", "ENG", "--label", "none"]);
    assert_eq!(open, "ENG-3  Backlog  none  -  Three");
    let related = cli.text(&["relation", "create", "ENG-3", "blocks", "ENG-1", "ENG-2"]);
    assert_eq!(related.lines().count(), 2);
    let link = ["link", "create", "ENG-3", "https://x.test/a"];
    cli.text(&link);
    let gone = cli.text(&["link", "delete", "ENG-3", "https://x.test/a", "-j"]);
    assert_eq!(gone, r#"{"deleted":true,"link":"https://x.test/a"}"#);
}

fn prints_one_document(cli: &Cli) {
    let many: Vec<_> = (0..45)
        .map(|n| format!("{{\"team\":\"ENG\",\"title\":\"Many {n}\"}}"))
        .collect();
    for _ in 0..5 {
        cli.text(&[
            "issue",
            "create-many",
            "--new",
            &format!("[{}]", many.join(",")),
        ]);
    }
    let all: Value = serde_json::from_str(&cli.text(&["issue", "list", "--all", "-j"])).unwrap();
    assert_eq!(all["items"].as_array().unwrap().len(), 228);
    assert!(all.get("nextCursor").is_none());
    let first = &all["items"][0];
    assert!(
        first.get("parent").is_none() && first["labels"].is_array(),
        "{first}"
    );
    let log = cli.text(&["issue", "activity", "ENG-3", "--fields", "op,object"]);
    assert!(
        log.starts_with(r#"{"items":[{"op":"create","object":"issue"}"#),
        "{log}"
    );
    let page = cli.run(&["issue", "list", "-l", "2", "-j"]);
    assert_eq!(page.stderr, b"");
    assert!(serde_json::from_slice::<Value>(&page.stdout).unwrap()["nextCursor"].is_string());

    // `toposctl issue list --all | head -1`
    let mut command = cli.command(&["issue", "list", "--all"]);
    let command = command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    let mut first = String::new();
    let mut lines = BufReader::with_capacity(16, child.stdout.take().unwrap());
    lines.read_line(&mut first).unwrap();
    drop(lines);
    let mut errors = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut errors)
        .unwrap();
    assert_eq!(
        (child.wait().unwrap().code(), errors.as_str()),
        (Some(0), "")
    );
}
