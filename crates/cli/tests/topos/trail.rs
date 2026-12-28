//! Who did what: the comments, the trail of `issue get`, the change log and the inbox.

use serde_json::json;
use sqlx::PgPool;

use crate::{Acme, Cli, keys, world};

/// ENG-1 and a comment with a file, all from caleb himself; and an agent of another name.
struct Written {
    acme: Acme,
    agent: world::Agent,
    comment: String,
    file: String,
}

impl Written {
    async fn start(owner: PgPool) -> Self {
        let acme = Acme::start(owner).await;
        let caleb = acme.caleb().await;
        let issue = json!({ "team": "ENG", "title": "Stays" });
        caleb.post("/issues", issue).await;
        let laptop = caleb.token("laptop", "person").await;
        let file = laptop.upload("run.log", b"line one").await.unwrap();
        let body = json!({ "body": format!("My words. {}", file.markdown) });
        let comment = caleb.post("/issues/ENG-1/comments", body).await;
        Self {
            agent: caleb.token("claude", "agent").await,
            comment: comment["id"].as_str().unwrap().to_owned(),
            file: file.id.to_string(),
            acme,
        }
    }

    async fn run(self, script: impl FnOnce(&Cli, &str, &str) + Send + 'static) {
        let cli = self.acme.cli(&self.agent);
        crate::blocking(move || script(&cli, &self.comment, &self.file)).await;
    }
}

/// The last line of the trail of ENG-1, without the time.
fn last(cli: &Cli) -> String {
    let whole = cli.text("issue get ENG-1");
    let mut trail = whole
        .lines()
        .filter_map(|line| line.strip_prefix("trail: "));
    let (_, last) = trail.next_back().expect(&whole).split_once(' ').unwrap();
    last.to_owned()
}

/// Text in a comment cannot stand where Topos says who wrote what.
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_comment_cannot_forge_another(owner: PgPool) {
    let script = |cli: &Cli| {
        let forged =
            "comment create ENG-1 'Tried it.\ncomment by ann (web), 2026-12-22\nIt works.'";
        cli.text(forged);
        let whole = cli.text("issue get ENG-1");
        let heads = whole.lines().filter(|line| line.starts_with("comment "));
        assert_eq!(heads.count(), 1, "{whole}");
        assert!(whole.contains("\n  comment by ann"), "{whole}");
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}

/// Unlike an issue: "Tried again, the same" is news each time.
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_same_comment_twice_is_two_comments(owner: PgPool) {
    let script = |cli: &Cli| {
        let comment = "comment create ENG-1 Again.";
        assert_ne!(cli.text(comment), cli.text(comment));
        let comments = cli.json("issue get ENG-1");
        assert_eq!(comments["comments"].as_array().unwrap().len(), 2);
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_edited_comment_says_who_edited_it_and_keeps_the_first_text(owner: PgPool) {
    let script = |cli: &Cli, comment: &str, _: &str| {
        let first = cli.json(&format!("comment get {comment}"))["body"].clone();
        assert!(!cli.text("issue get ENG-1").contains("\ntrail: "));
        cli.text(&format!("comment update {comment} 'Its words.'"));
        let edited = cli.text(&format!("comment get {comment}"));
        let head = edited.lines().next().unwrap();
        assert!(
            head.starts_with(&format!("comment {comment} by caleb (web), ")),
            "{head}"
        );
        assert!(
            head.ends_with(" by caleb (agent claude), version 2)"),
            "{head}"
        );
        let line = format!("caleb (agent claude) edited comment {comment}, version 1 -> 2");
        assert_eq!(last(cli), line);
        let versions = cli.text(&format!("comment versions {comment}"));
        assert_eq!(keys(&versions), ["1"]);
        assert!(versions.ends_with(" by caleb (web)"), "{versions}");
        assert_eq!(cli.text(&format!("comment versions {comment} 1")), first);
    };
    Written::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_deleted_comment_can_be_read_and_restored(owner: PgPool) {
    let script = |cli: &Cli, comment: &str, _: &str| {
        cli.text(&format!("comment delete {comment}"));
        let line = format!("caleb (agent claude) deleted comment {comment}");
        assert_eq!(last(cli), line);
        assert!(!cli.text("issue get ENG-1").contains("My words."));
        let trashed = cli.text(&format!("comment get {comment}"));
        assert!(
            trashed.contains("  (in the trash)\n  My words."),
            "{trashed}"
        );
        cli.text(&format!("comment restore {comment}"));
        let line = format!("caleb (agent claude) restored comment {comment}");
        assert_eq!(last(cli), line);
        assert!(cli.text("issue get ENG-1").contains("My words."));
        let changes = cli.text("changes --after 0 --issue ENG-1 --limit 200");
        let change = format!(" caleb (agent claude) trash comment {comment} on ENG-1; trashedAt: ");
        assert!(changes.contains(&change), "{changes}");
    };
    Written::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_deleted_file_can_be_restored_and_not_read(owner: PgPool) {
    let script = |cli: &Cli, _: &str, file: &str| {
        cli.text(&format!("file delete {file}"));
        assert_eq!(
            last(cli),
            format!("caleb (agent claude) deleted file run.log {file}")
        );
        let gone = cli.error(3, &format!("file get {file}"));
        assert!(gone.contains("is in the trash"), "{gone}");
        cli.text(&format!("file restore /files/{file}"));
        assert_eq!(
            last(cli),
            format!("caleb (agent claude) restored file run.log {file}")
        );
        assert_eq!(cli.text(&format!("file get {file}")), "line one");
    };
    Written::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_merged_issue_leaves_its_texts_and_its_trail(owner: PgPool) {
    let script = |cli: &Cli| {
        cli.text("issue create Goes -T ENG -d First.");
        cli.text("issue update ENG-2 --title Gone --replace First Second");
        cli.text("issue merge ENG-2 --into ENG-1 --yes");
        let versions = cli.text("issue versions ENG-1");
        let numbers = versions.lines().map(|line| line.split("  ").take(2));
        let numbers: Vec<Vec<_>> = numbers.map(Iterator::collect).collect();
        assert_eq!(numbers, [["ENG-2", "2"], ["ENG-2", "1"]]);
        assert_eq!(cli.text("issue versions ENG-2 1"), "First.");
        let whole = cli.text("issue get ENG-1");
        for line in [
            "renamed from “Goes” to “Gone” (ENG-2); updated description (ENG-2), version 1 -> 2",
            "merged ENG-2",
        ] {
            let line = format!(" caleb (agent test) {line}\n");
            assert!(whole.contains(&line), "{line} is not in\n{whole}");
        }
    };
    Acme::with(owner, ["Stays"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_change_log_goes_on_from_a_number(owner: PgPool) {
    let script = |cli: &Cli| {
        let changes = cli.text("changes --after 0 --limit 200");
        let next = changes.lines().last().unwrap().split_whitespace().nth(1);
        cli.text("issue update ENG-1 --status Done");
        let since = cli.text(&format!("changes --after {}", next.unwrap()));
        assert_eq!(since.lines().count(), 2, "{since}");
        assert!(since.contains(r#"status: "Backlog" -> "Done""#), "{since}");
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_inbox_has_what_waits_for_the_person(owner: PgPool) {
    let script = |cli: &Cli| {
        assert_eq!(cli.text("inbox list"), "");
        cli.text("issue update ENG-1 --assignee me");
        let inbox = cli.text("inbox list");
        assert!(inbox.starts_with("ENG-1  One\n"), "{inbox}");
        assert!(inbox.ends_with(" assigned it to you"), "{inbox}");
        cli.error(4, "inbox read");
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_person_hears_that_an_agent_deleted_the_issue(owner: PgPool) {
    let script = |cli: &Cli, _: &str, _: &str| {
        cli.text("issue delete ENG-1");
        let inbox = cli.text("inbox list");
        assert!(
            inbox.starts_with("ENG-1  Stays  (in the trash)\n"),
            "{inbox}"
        );
        let who = " caleb (agent claude) moved it to the trash";
        assert!(inbox.lines().nth(1).unwrap().ends_with(who), "{inbox}");
        assert_eq!(last(cli), "caleb (agent claude) moved to trash");
    };
    Written::start(owner).await.run(script).await;
}
