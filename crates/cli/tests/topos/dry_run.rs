use sqlx::PgPool;

use crate::{Acme, Cli, stderr};

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_dry_run_answers_as_the_write_would_and_saves_nothing(owner: PgPool) {
    let script = |cli: &Cli| {
        for (line, start) in [
            ("issue create -T ENG -t New", "ENG-3  Backlog  none  -  New"),
            ("issue update ENG-1 --status Done", "ENG-1  Done"),
            (
                "issue update ENG-1 ENG-2 --category completed",
                "ENG-1  Done",
            ),
            ("issue delete ENG-1", "Trashed issue ENG-1."),
            ("issue merge ENG-1 --into ENG-2", "ENG-2  Backlog"),
            ("comment create ENG-1 -b Hi", "0"),
            ("link create ENG-1 https://x.test/", "https://x.test/"),
            ("relation create ENG-1 blocks ENG-2", "ENG-1  Backlog"),
            ("label create bug", "bug  #6b7280"),
            ("team create OPS Ops", "OPS  Ops"),
            (
                "status delete 'In Review' -T ENG",
                "Deleted status In Review.",
            ),
            ("favorite create issue ENG-1", "issue  "),
        ] {
            let done = cli.run(&format!("{line} --dry-run"));
            let notes = stderr(&done);
            assert_eq!(done.status.code(), Some(0), "{line}: {notes}");
            let text = String::from_utf8(done.stdout).unwrap();
            assert!(text.starts_with(start), "{line}: {text}");
            assert!(notes.contains("saved nothing"), "{line}: {notes}");
        }
    };
    let acme = Acme::with(owner, ["Here", "Other"]).await;
    let head = acme.agent.head().await;
    acme.run(script).await;
    assert_eq!(acme.agent.head().await, head);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_dry_run_in_json_says_so_in_the_object(owner: PgPool) {
    let script = |cli: &Cli| {
        let line = "issue update ENG-1 -r high --dry-run";
        let json = cli.json(line);
        assert_eq!(json["priority"], "high");
        assert_eq!(json["dryRun"], true);
        assert_eq!(cli.run(&format!("{line} -j")).stderr, b"");
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_dry_run_is_refused_as_the_write_would_be(owner: PgPool) {
    let script = |cli: &Cli| {
        for (line, code, why) in [
            ("issue update ENG-1 --status Dnoe", 3, "Available: Done"),
            (
                "issue update ENG-1 --expect status=Todo -r low",
                5,
                "Changed since",
            ),
            (
                "comment create ENG-1 --attach Cargo.toml",
                2,
                "--attach uploads",
            ),
            ("file upload Cargo.toml", 2, "does not take --dry-run"),
            ("issue list", 2, "does not take --dry-run"),
        ] {
            let errors = cli.error(code, &format!("{line} --dry-run"));
            assert!(errors.contains(why), "{line}: {errors}");
        }
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}
