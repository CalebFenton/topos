//! The server saved a write and its answer was lost: the recovery that `toposctl` prints works, and
//! nothing is there twice.

use sqlx::PgPool;

use crate::proxy::{self, Fault};
use crate::{Acme, Cli, Scratch, stderr};

/// Loses the answer to `request`, then runs the command again as its error says.
#[track_caller]
fn recover(cli: &Cli, request: &'static str, command: &str) -> String {
    let through = cli.at(&proxy::start(&cli.url, request, Fault::Lost));
    let lost = through.run(command);
    let errors = stderr(&lost);
    assert_eq!(lost.status.code(), Some(1), "{errors}");
    let (_, key) = errors
        .split_once("Run the same command again with --idempotency-key ")
        .expect(&errors);
    cli.text(&format!("{command} --idempotency-key {}", key.trim()))
}

fn count(cli: &Cli, list: &str) -> usize {
    cli.text(list).lines().count()
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn issue_create_recovers_from_a_lost_answer(owner: PgPool) {
    let script = |cli: &Cli| {
        let create = "issue create -T ENG -t Once";
        let made = recover(cli, "POST /api/v1/issues?", create);
        assert_eq!(made, "ENG-1  Backlog  none  -  Once");
        assert_eq!(count(cli, "issue list"), 1);
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn issue_create_with_new_recovers_from_a_lost_answer(owner: PgPool) {
    let script = |cli: &Cli| {
        let create = "issue create -T ENG -t Again";
        cli.text(create);
        let made = recover(cli, "POST /api/v1/issues?", &format!("{create} --new"));
        assert!(made.starts_with("ENG-2  "), "{made}");
        assert_eq!(count(cli, "issue list"), 2);
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn issue_create_with_a_file_recovers_from_a_lost_answer(owner: PgPool) {
    let script = |cli: &Cli| {
        let scratch = Scratch::new();
        let log = scratch.file("run.log", b"panicked");
        let create = format!("issue create -T ENG -t Once --attach {log}");
        recover(cli, "POST /api/v1/issues?", &create);
        assert_eq!(count(cli, "issue list"), 1);
        assert_eq!(
            cli.json("issue get ENG-1")["files"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn issue_update_with_a_file_recovers_from_a_lost_answer(owner: PgPool) {
    let script = |cli: &Cli| {
        let scratch = Scratch::new();
        let log = scratch.file("run.log", b"panicked");
        cli.text("issue create -T ENG -t One -d 'It fails.'");
        let update = format!("issue update ENG-1 --status Todo --attach {log}");
        let made = recover(cli, "PATCH /api/v1/issues/ENG-1 ", &update);
        assert_eq!(made, "ENG-1  Todo  none  -  One");
        let context = cli.json("issue get ENG-1");
        let files = context["files"].as_array().unwrap();
        assert_eq!(files.len(), 1);
        let link = files[0]["markdown"].as_str().unwrap();
        assert_eq!(context["description"], format!("It fails.\n\n{link}"));
        assert_eq!(context["descriptionVersion"], 2);
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn issue_update_with_a_file_recovers_from_a_lost_upload(owner: PgPool) {
    let script = |cli: &Cli| {
        let scratch = Scratch::new();
        let log = scratch.file("run.log", b"panicked");
        cli.text("issue create -T ENG -t One");
        let update = format!("issue update ENG-1 --status Todo --attach {log}");
        let made = recover(cli, "POST /api/v1/files?", &update);
        assert_eq!(made, "ENG-1  Todo  none  -  One");
        assert_eq!(
            cli.json("issue get ENG-1")["files"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn comment_create_with_a_file_recovers_from_a_lost_answer(owner: PgPool) {
    let script = |cli: &Cli| {
        let scratch = Scratch::new();
        let log = scratch.file("run.log", b"panicked");
        cli.text("issue create -T ENG -t One");
        let create = format!("comment create ENG-1 -b See --attach {log}");
        recover(cli, "POST /api/v1/issues/ENG-1/comments ", &create);
        let context = cli.json("issue get ENG-1");
        assert_eq!(context["comments"].as_array().unwrap().len(), 1);
        assert_eq!(context["files"].as_array().unwrap().len(), 1);
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn relation_create_recovers_from_a_lost_answer(owner: PgPool) {
    let script = |cli: &Cli| {
        for title in ["One", "Two", "Three"] {
            cli.text(&format!("issue create -T ENG -t {title}"));
        }
        let first = "PUT /api/v1/issues/ENG-1/relations/blocks/ENG-2 ";
        let related = recover(cli, first, "relation create ENG-1 blocks ENG-2 ENG-3");
        assert_eq!(related.lines().count(), 2);
        let shown = cli.text("issue get ENG-1 --fields blocks");
        assert_eq!(shown, r#"{"blocks":["ENG-2","ENG-3"]}"#);
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn one_key_relates_an_issue_to_several(owner: PgPool) {
    let script = |cli: &Cli| {
        for title in ["One", "Two", "Three"] {
            cli.text(&format!("issue create -T ENG -t {title}"));
        }
        let relate = "relation create ENG-1 blocks ENG-2 ENG-3 --idempotency-key k";
        assert_eq!(cli.text(relate).lines().count(), 2);
        let changes = count(cli, "changes --after 0 -l 200");
        assert_eq!(cli.text(relate).lines().count(), 2);
        assert_eq!(count(cli, "changes --after 0 -l 200"), changes);
    };
    Acme::start(owner).await.run(script).await;
}

/// The file that was there is worth more than half of the new one.
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_download_that_breaks_off_leaves_the_file_alone(owner: PgPool) {
    let script = |cli: &Cli| {
        let scratch = Scratch::new();
        let log = scratch.file("run.log", b"new and longer");
        let markdown = cli.text(&format!("file upload {log}"));
        let (_, link) = markdown.trim_end_matches(')').rsplit_once('(').unwrap();
        let get = format!("file get {link} -o {log}");
        std::fs::write(&log, "old").unwrap();
        let through = cli.at(&proxy::start(
            &cli.url,
            "GET /api/v1/files/",
            Fault::CutShort,
        ));
        let broken = through.run(&get);
        assert_eq!(broken.status.code(), Some(1), "{}", stderr(&broken));
        assert_eq!(std::fs::read(&log).unwrap(), b"old");
        assert_eq!(scratch.names(), ["run.log"], "no part of it stays");
        cli.text(&get);
        assert_eq!(std::fs::read(&log).unwrap(), b"new and longer");
        assert_eq!(scratch.names(), ["run.log"]);
    };
    Acme::start(owner).await.run(script).await;
}
