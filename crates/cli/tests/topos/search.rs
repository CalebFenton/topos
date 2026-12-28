use sqlx::PgPool;

use crate::{Acme, Cli};

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_hit_says_where_the_words_are(owner: PgPool) {
    let script = |cli: &Cli| {
        cli.text("issue create 'Uploads stop' -T ENG -d 'The proxy answers EPIPE after 30 s.'");
        cli.text("issue create 'Dark colors' -T ENG -d 'White hurts at night.'");
        cli.text("comment create ENG-2 'The logo needs a zebra too'");
        for (words, issue, why) in [
            (
                "epipe",
                "ENG-1  Backlog  Uploads stop",
                "    in the description: The proxy answers EPIPE after 30 s.",
            ),
            (
                "dark",
                "ENG-2  Backlog  Dark colors",
                "    in the title; description: White hurts at night.",
            ),
            (
                "zebra colors",
                "ENG-2  Backlog  Dark colors",
                "    in a comment: The logo needs a zebra too",
            ),
        ] {
            let found = cli.text(&format!("search {words}"));
            let lines: Vec<_> = found.lines().take(2).collect();
            assert_eq!(lines, [issue, why], "{words}");
        }
    };
    Acme::start(owner).await.run(script).await;
}

/// The words of the draft are in no issue.
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_draft_finds_the_issue_that_means_the_same(owner: PgPool) {
    let acme = Acme::start(owner).await;
    acme.server.read_issues();
    let script = |cli: &Cli| {
        cli.text("issue create 'Uploads stop' -T ENG -d 'The proxy answers EPIPE after 30 s.'");
        cli.text("issue create 'Dark colors' -T ENG -d 'White hurts at night.'");
        let draft = "'Sending a big file breaks off in the middle'";
        let nearest_is_upload = |line: &str| {
            // Poll until the background embedder has read the new issues.
            for _ in 0..crate::world::TRIES {
                let found = cli.text(line);
                if found.contains("similar 0.") && found.starts_with("ENG-1 ") {
                    return;
                }
                std::thread::sleep(crate::world::LOOK);
            }
            panic!("{line}: ENG-1 is not the nearest after two minutes");
        };
        nearest_is_upload(&format!("search {draft} --limit 1"));
        cli.text(&format!("issue create {draft} -T ENG"));
        nearest_is_upload("issue similar ENG-3 --limit 1");
    };
    acme.run(script).await;
}
