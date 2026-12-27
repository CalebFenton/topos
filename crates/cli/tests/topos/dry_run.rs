use serde_json::Value;
use sqlx::PgPool;

use crate::{Cli, world};

#[sqlx::test(migrator = "topos_store::MIGRATOR")]
async fn a_dry_run_checks_everything_and_saves_nothing(owner: PgPool) {
    let server = world::Server::start(owner).await;
    let agent = server.acme().await;
    agent.issues(["Here", "Other"]).await;
    let head = agent.head().await;
    let cli = Cli {
        login: "/nonexistent".into(),
        url: server.url.clone(),
        token: agent.token.clone(),
    };
    let script = move || {
        let dry = |arguments: &[&str]| cli.run(&[arguments, &["--dry-run"]].concat());
        for (line, start) in [
            ("issue create -T ENG -t New", "ENG-3  Backlog  none  -  New"),
            ("issue update ENG-1 --status Done", "ENG-1  Done"),
            (
                "issue update ENG-1 ENG-2 --category completed",
                "ENG-1  Done",
            ),
            ("issue delete ENG-1", "ENG-1  Backlog"),
            ("issue merge ENG-1 --into ENG-2", "ENG-2  Backlog"),
            ("comment create ENG-1 -b Hi", "0"),
            ("link create ENG-1 https://x.test/", "https://x.test/"),
            ("relation create ENG-1 blocks ENG-2", "ENG-1  Backlog"),
            ("label create bug", "bug  #6b7280"),
            ("team create OPS Ops", "OPS  Ops"),
            (
                "status delete In_Review -T ENG",
                "Deleted status In Review.",
            ),
        ] {
            let words = line.replace("In_Review", "In\u{1}Review");
            let words: Vec<_> = words
                .split(' ')
                .map(|word| word.replace('\u{1}', " "))
                .collect();
            let done = dry(&words.iter().map(String::as_str).collect::<Vec<_>>());
            let notes = String::from_utf8(done.stderr).unwrap();
            assert_eq!(done.status.code(), Some(0), "{line}: {notes}");
            let text = String::from_utf8(done.stdout).unwrap();
            assert!(text.starts_with(start), "{line}: {text}");
            assert!(notes.contains("saved nothing"), "{line}: {notes}");
        }
        let json = dry(&["issue", "update", "ENG-1", "-r", "high", "-j"]);
        assert_eq!(json.stderr, b"");
        let json: Value = serde_json::from_slice(&json.stdout).unwrap();
        assert_eq!(
            (&json["priority"], &json["dry_run"]),
            (&"high".into(), &true.into())
        );
        let call = dry(&["call", "create_label", "name=bug"]);
        let call: Value = serde_json::from_slice(&call.stdout).unwrap();
        assert_eq!(
            (&call["name"], &call["dry_run"]),
            (&"bug".into(), &true.into())
        );

        for (line, code, why) in [
            ("issue update ENG-1 --status Dnoe", 3, "Available: Done"),
            (
                "issue update ENG-1 --expect status=Todo -r low",
                5,
                "Changed since",
            ),
            ("file upload Cargo.toml", 2, "does not take --dry-run"),
            (
                "comment create ENG-1 --attach Cargo.toml",
                2,
                "--attach uploads",
            ),
            (
                "call create_invitations emails=a@b.test role=member",
                2,
                "--dry-run",
            ),
            ("import /dev/null", 2, "does not take --dry-run"),
            ("issue list", 2, "does not take --dry-run"),
        ] {
            let refused = dry(&line.split(' ').collect::<Vec<_>>());
            let errors = String::from_utf8(refused.stderr).unwrap();
            assert_eq!(refused.status.code(), Some(code), "{line}: {errors}");
            assert!(errors.contains(why), "{line}: {errors}");
        }
    };
    tokio::task::spawn_blocking(script).await.unwrap();
    assert_eq!(agent.head().await, head);
}
