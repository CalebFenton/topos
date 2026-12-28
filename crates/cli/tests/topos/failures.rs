//! One test for each exit code, and for each thing that once sent an agent the wrong way.

use std::io::{BufRead as _, BufReader, Read as _};
use std::process::Stdio;

use serde_json::Value;
use sqlx::PgPool;

use crate::{Acme, Cli, stderr};

/// The error object of a command that ends with this code; stdout has nothing and stderr one line.
#[track_caller]
fn error(cli: &Cli, code: i32, line: &str) -> Value {
    let errors = cli.error(code, &format!("{line} -j"));
    assert_eq!(errors.lines().count(), 1, "{errors}");
    let error: Value = serde_json::from_str(&errors).unwrap();
    let error = error["error"].clone();
    assert_eq!(error["exitCode"], code, "{error}");
    let detail = error["detail"].as_str();
    assert!(detail.is_some_and(|text| !text.is_empty()), "{error}");
    error
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_wrong_command_says_what_is_wrong_and_changes_nothing(owner: PgPool) {
    let script = |cli: &Cli| {
        let head = cli.text("changes --after 0");
        for (line, message) in [
            (
                "issue update ENG-1 --stat Todo",
                "has no flag --stat. Did you mean --status?",
            ),
            (
                "issue update ENG-1",
                "Give a flag such as --status or --add-label.",
            ),
            (
                "issue update ENG-1 --expect status=Todo",
                "Nothing to change.",
            ),
            ("issue create -T ENG", "issue create needs <TITLE>."),
            ("issue merge ENG-1 --into ENG-2", "cannot be undone."),
            ("project update Login", "Nothing to change."),
            ("issue list --view", "--view needs a value."),
            ("issue list --label=", "--label needs a value."),
        ] {
            let errors = cli.error(2, line);
            assert!(errors.starts_with("toposctl: "), "{errors}");
            assert!(errors.contains(message), "{line}: {errors}");
            let error = error(cli, 2, line);
            let detail = error["detail"].as_str().unwrap();
            assert!(detail.contains(message), "{line}: {error}");
        }
        assert_eq!(cli.text("changes --after 0"), head);
    };
    Acme::with(owner, ["One", "Two"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_value_that_the_server_refuses_is_named_by_its_flag(owner: PgPool) {
    let script = |cli: &Cli| {
        for (line, message) in [
            (
                "issue create -T ENG -t Bad --estimate 9999",
                "toposctl: --estimate: ",
            ),
            ("label create none", "\"none\" has a meaning"),
            (
                "team update ENG --cycle-weeks 9",
                "toposctl: --cycle-weeks: ",
            ),
        ] {
            let errors = cli.error(2, line);
            assert!(errors.contains(message), "{line}: {errors}");
        }
        let error = error(cli, 2, "issue create -T ENG -t Bad --estimate 9999");
        assert_eq!(error["type"], "/problems/validation-failed");
        assert_eq!(error["violations"][0]["field"], "estimate");
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn errors_are_json_wherever_the_flag_stands(owner: PgPool) {
    let script = |cli: &Cli| {
        for line in [
            "--json issue update ENG-1 --stat x",
            "issue update -j ENG-1 --stat x",
        ] {
            let error: Value = serde_json::from_str(&cli.error(2, line)).unwrap();
            assert_eq!(error["error"]["exitCode"], 2, "{line}");
        }
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_wrong_flag_lists_the_right_ones(owner: PgPool) {
    let script = |cli: &Cli| {
        let errors = cli.error(2, "issue update ENG-1 --stat x");
        assert!(
            errors.contains("\nFlags: -s/--status --category "),
            "{errors}"
        );
        assert!(
            !errors.contains("tip:") && !errors.contains("-- --"),
            "{errors}"
        );
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_merge_without_yes_names_what_can_be_undone(owner: PgPool) {
    let script = |cli: &Cli| {
        let errors = cli.error(2, "issue merge ENG-1 --into ENG-2");
        let instead = "toposctl relation create ENG-1 duplicate_of ENG-2";
        assert!(errors.contains(instead), "{errors}");
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_unknown_name_gets_the_nearest_ones(owner: PgPool) {
    let script = |cli: &Cli| {
        cli.text("label create bug");
        for (line, message) in [
            (
                "issue update ENG-1 --status Dnoe",
                "toposctl: --status: Team ENG has no status \"Dnoe\". Available: Done, ",
            ),
            (
                "issue update ENG-1 --add-label nope",
                "toposctl: --add-label: No label \"nope\". Available: bug\n",
            ),
            ("issue get ENG-999", "toposctl: No issue ENG-999.\n"),
            (
                "issue list --status Nope",
                "No status \"Nope\". Available: ",
            ),
        ] {
            let errors = cli.error(3, line);
            assert!(errors.contains(message), "{line}: {errors}");
            assert_eq!(errors.lines().count(), 1, "{errors}");
        }
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}

/// Agents that know the API know the errors of `toposctl -j`.
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_error_in_json_has_the_fields_of_the_servers_problem(owner: PgPool) {
    let script = |cli: &Cli| {
        cli.text("label create bug");
        let status = error(cli, 3, "issue update ENG-1 --status Dnoe");
        assert_eq!(status["type"], "/problems/validation-failed");
        assert_eq!(status["status"], 422);
        assert_eq!(status["title"], "The request is not valid");
        assert!(status["requestId"].is_string(), "{status}");
        let violation = &status["violations"][0];
        assert_eq!(violation["field"], "status");
        assert_eq!(violation["code"], "unknown_reference");
        assert_eq!(violation["candidates"][0], "Done");
        let missing = error(cli, 3, "issue get ENG-999");
        assert_eq!(missing["type"], "/problems/not-found");
        let taken = error(cli, 5, "label create bug");
        assert_eq!(taken["type"], "/problems/name-taken");
        assert_eq!(taken["existing"], "bug");
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_conflict_shows_the_present_values(owner: PgPool) {
    let script = |cli: &Cli| {
        let expect = "issue update ENG-1 -s Todo --expect status=Done";
        let errors = cli.error(5, expect);
        assert!(
            errors.contains("current: {\"status\":\"Backlog\"}"),
            "{errors}"
        );
        let lost = error(cli, 5, expect);
        assert_eq!(lost["type"], "/problems/value-changed");
        assert_eq!(lost["current"]["status"], "Backlog");
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_in_the_trash_takes_no_change(owner: PgPool) {
    let script = |cli: &Cli| {
        cli.text("issue delete ENG-1");
        let trashed = error(cli, 5, "issue update ENG-1 -r low");
        assert_eq!(trashed["type"], "/problems/in-trash");
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_wrong_token_is_told_to_sign_in(owner: PgPool) {
    let script = |cli: &Cli| {
        let wrong = error(&Cli::new(&cli.url, "topos_wrong"), 4, "issue list");
        assert_eq!(wrong["type"], "/problems/unauthenticated");
        let detail = wrong["detail"].as_str().unwrap();
        assert!(detail.contains("toposctl auth login"), "{detail}");
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_token_that_reads_writes_nothing(owner: PgPool) {
    let acme = Acme::start(owner).await;
    let reader = acme.caleb().await.token("reviewer", "read_only").await;
    let reader = acme.cli(&reader);
    let script = move |_: &Cli| {
        let refused = error(&reader, 4, "issue create x -T ENG");
        assert_eq!(refused["type"], "/problems/forbidden");
    };
    acme.run(script).await;
}

/// Nothing listens there.
fn away() -> Cli {
    Cli::new("http://127.0.0.1:1", "topos_x")
}

#[test]
fn a_write_without_an_answer_prints_the_key_of_its_retry() {
    let create = "issue create x --team ENG";
    let errors = away().error(1, create);
    let reason = "toposctl: No answer from http://127.0.0.1:1: Connection refused";
    assert!(errors.starts_with(reason), "{errors}");
    assert!(errors.contains("--idempotency-key cli-"), "{errors}");
    let lost = error(&away(), 1, create);
    assert!(lost["retryKey"].as_str().unwrap().starts_with("cli-"));
}

#[test]
fn what_saves_nothing_has_no_key_to_retry_with() {
    for line in ["issue list", "issue create x --team ENG --dry-run"] {
        let lost = error(&away(), 1, line);
        assert!(lost.get("retryKey").is_none(), "{line}: {lost}");
    }
}

/// An empty pipe is a command before it that failed.
#[test]
fn an_empty_text_is_refused_before_anything_is_sent() {
    for line in [
        "issue create -T ENG -t Empty -d -",
        "issue create -T ENG -t Empty --description-file -",
        "comment create ENG-1 --body-file -",
    ] {
        let empty = away().piped(line, "");
        assert_eq!(empty.status.code(), Some(2), "{line}");
        assert!(stderr(&empty).contains("stdin was empty"), "{line}");
    }
    let empty = away().error(2, &["comment", "create", "ENG-1", "-b", ""]);
    assert!(empty.contains("The comment is empty."), "{empty}");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_description_is_not_replaced_unread(owner: PgPool) {
    let script = |cli: &Cli| {
        cli.text("issue update ENG-1 -d First.");
        let errors = cli.error(2, "issue update ENG-1 -d Second.");
        let flag = "toposctl: --description-version: There is a description already.";
        assert!(errors.starts_with(flag), "{errors}");
        // The error names a field of the API, which is a flag too.
        cli.text("issue update ENG-1 --description-edits First Second");
        cli.text("issue update ENG-1 -d Third. --description-version 3");
        assert_eq!(cli.json("issue get ENG-1")["description"], "Third.");
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_deleted_link_is_one_json_object(owner: PgPool) {
    let script = |cli: &Cli| {
        cli.text("link create ENG-1 https://x.test/a");
        let gone = cli.text("link delete ENG-1 https://x.test/a -j");
        assert_eq!(gone, r#"{"deleted":true,"link":"https://x.test/a"}"#);
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}

/// More issues than a page holds.
async fn many(owner: PgPool) -> Acme {
    let acme = Acme::start(owner).await;
    for batch in 0..5 {
        let issue = |n| serde_json::json!({ "team": "ENG", "title": format!("Many {batch} {n}") });
        let issues: Vec<_> = (0..45).map(issue).collect();
        let issues = serde_json::json!({ "issues": issues });
        acme.agent.post("/issues/batch", issues).await;
    }
    acme
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn every_page_is_one_json_document(owner: PgPool) {
    let script = |cli: &Cli| {
        let all = cli.json("issue list --all");
        assert_eq!(all["items"].as_array().unwrap().len(), 225);
        assert!(all.get("nextCursor").is_none());
        let first = &all["items"][0];
        assert!(first.get("parent").is_none(), "no null: {first}");
        assert!(first["labels"].is_array(), "an empty list stays: {first}");
        let page = cli.run("issue list -l 2 -j");
        assert_eq!(page.stderr, b"");
        let page: Value = serde_json::from_slice(&page.stdout).unwrap();
        assert!(page["nextCursor"].is_string());
    };
    many(owner).await.run(script).await;
}

/// `toposctl issue list --all | head -1`
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_reader_that_has_enough_is_no_error(owner: PgPool) {
    let script = |cli: &Cli| {
        let mut command = cli.command("issue list --all");
        let command = command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let mut first = String::new();
        let mut lines = BufReader::with_capacity(16, child.stdout.take().unwrap());
        lines.read_line(&mut first).unwrap();
        drop(lines);
        let mut errors = String::new();
        let mut stderr = child.stderr.take().unwrap();
        stderr.read_to_string(&mut errors).unwrap();
        let code = child.wait().unwrap().code();
        assert_eq!((code, errors.as_str()), (Some(0), ""));
    };
    many(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn fields_are_picked_from_what_the_command_makes_itself(owner: PgPool) {
    let script = |cli: &Cli| {
        let log = cli.text("issue activity ENG-1 --fields op,object");
        let picked = r#"{"items":[{"op":"create","object":"issue"}]"#;
        assert!(log.starts_with(picked), "{log}");
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}
