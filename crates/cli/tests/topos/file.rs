use sqlx::PgPool;

use crate::{Acme, Cli, Scratch, stderr};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nand what follows";

/// Id and name of each file of an issue.
fn files(cli: &Cli, issue: &str) -> Vec<(String, String)> {
    let context = cli.json(&format!("issue get {issue}"));
    let files = context["files"].as_array().unwrap().iter();
    let text = |value: &serde_json::Value| value.as_str().unwrap().to_owned();
    files
        .map(|file| (text(&file["id"]), text(&file["name"])))
        .collect()
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_attached_file_goes_where_the_text_names_it_and_else_below(owner: PgPool) {
    let script = |cli: &Cli| {
        let scratch = Scratch::new();
        let shot = scratch.file("shot.png", PNG);
        let log = scratch.file("run.log", b"panicked");
        let text = format!("'The page is empty: ![the page]({shot})'");
        cli.text(&format!(
            "comment create ENG-1 {text} --attach {shot} --attach {log}"
        ));
        let found = files(cli, "ENG-1");
        let names: Vec<_> = found.iter().map(|(_, name)| name.as_str()).collect();
        assert_eq!(names, ["shot.png", "run.log"]);
        let comments = cli.text("comment list ENG-1");
        let picture = format!("The page is empty: ![the page](/files/{})", found[0].0);
        assert!(comments.contains(&picture), "{comments}");
        let below = format!("[run.log](/files/{})", found[1].0);
        assert!(comments.contains(&below), "{comments}");
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_comment_can_be_a_file_and_no_text(owner: PgPool) {
    let script = |cli: &Cli| {
        let scratch = Scratch::new();
        let log = scratch.file("run.log", b"panicked");
        cli.text(&format!("comment create ENG-1 --attach {log}"));
        assert_eq!(files(cli, "ENG-1").len(), 1);
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_text_file_is_printed_byte_for_byte_into_a_pipe(owner: PgPool) {
    let script = |cli: &Cli| {
        let scratch = Scratch::new();
        let log = scratch.file("run.log", b"\x1b[31mpanicked\n");
        cli.text(&format!("comment create ENG-1 --attach {log}"));
        let id = &files(cli, "ENG-1")[0].0;
        let read = cli.run(&format!("file get /files/{id}"));
        assert_eq!(read.stdout, b"\x1b[31mpanicked\n", "{}", stderr(&read));
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_picture_is_saved_and_not_printed(owner: PgPool) {
    let script = |cli: &Cli| {
        let scratch = Scratch::new();
        let shot = scratch.file("shot.png", PNG);
        cli.text(&format!("comment create ENG-1 --attach {shot}"));
        let id = &files(cli, "ENG-1")[0].0;
        assert!(cli.error(2, &format!("file get {id}")).contains("-o PATH"));
        let saved = scratch.path("saved.png");
        cli.text(&format!("file get {id} -o {saved}"));
        assert_eq!(std::fs::read(&saved).unwrap(), PNG);
        let about = cli.json(&format!("file get {id}"));
        assert_eq!(about["contentType"], "image/png");
        assert_eq!(about["size"], PNG.len());
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_file_with_other_bytes_makes_another_issue(owner: PgPool) {
    let script = |cli: &Cli| {
        let scratch = Scratch::new();
        let shot = scratch.file("shot.png", PNG);
        let create = format!("issue create 'With a file' -T ENG --attach {shot}");
        assert!(cli.text(&create).starts_with("ENG-1  "));
        assert!(cli.text(&create).starts_with("ENG-1  "));
        assert_eq!(files(cli, "ENG-1").len(), 1);
        scratch.file("shot.png", b"\x89PNG\r\n\x1a\nand something else");
        assert!(cli.text(&create).starts_with("ENG-2  "));
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_update_adds_a_file_to_the_description(owner: PgPool) {
    let script = |cli: &Cli| {
        let scratch = Scratch::new();
        let log = scratch.file("run.log", b"panicked");
        cli.text("issue update ENG-1 -d 'It fails.'");
        let update = format!("--status Todo --attach {log}");
        cli.text(&format!("issue update ENG-1 {update}"));
        let whole = cli.text("issue get ENG-1");
        assert!(whole.starts_with("ENG-1  Todo"), "{whole}");
        assert!(
            whole.contains("  It fails.\n\n  [run.log](/files/"),
            "{whole}"
        );
        cli.text(&format!("issue update ENG-1 {update}"));
        assert_eq!(
            files(cli, "ENG-1").len(),
            2,
            "without a key it is another file"
        );
        cli.error(2, &format!("issue update ENG-1 ENG-2 {update}"));
    };
    Acme::with(owner, ["One", "Two"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_upload_prints_the_markdown_of_each_file(owner: PgPool) {
    let script = |cli: &Cli| {
        let scratch = Scratch::new();
        let shot = scratch.file("shot.png", PNG);
        let log = scratch.file("run.log", b"panicked");
        let markdown = cli.text(&format!("file upload {shot} {log}"));
        assert_eq!(markdown.lines().count(), 2);
        assert!(markdown.starts_with("![shot.png](/files/"), "{markdown}");
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_file_that_cannot_go_is_refused_before_anything_is_sent(owner: PgPool) {
    let script = |cli: &Cli| {
        let scratch = Scratch::new();
        let before = cli.text("changes --after 0");
        let large = scratch.path("large.log");
        let file = std::fs::File::create(&large).unwrap();
        file.set_len(topos_api::File::MOST + 1).unwrap();
        for path in [&scratch.path("none.log"), &large] {
            cli.error(2, &format!("comment create ENG-1 See --attach {path}"));
        }
        assert_eq!(cli.text("changes --after 0"), before);
        file.set_len(topos_api::File::MOST).unwrap();
        cli.text(&format!(
            "comment create ENG-1 'At the limit' --attach {large}"
        ));
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}
