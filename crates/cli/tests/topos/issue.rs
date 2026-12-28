use sqlx::PgPool;

use crate::{Acme, Cli, keys, stderr};

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_same_create_returns_the_first_issue_as_it_is_now(owner: PgPool) {
    let script = |cli: &Cli| {
        let create = "issue create 'Fix the login' --team ENG --priority high";
        assert_eq!(cli.text(create), "ENG-1  Backlog  high  -  Fix the login");
        cli.text("issue update ENG-1 --status Todo");
        let again = cli.run(create);
        let shown = String::from_utf8(again.stdout.clone()).unwrap();
        assert_eq!(shown, "ENG-1  Todo  high  -  Fix the login\n");
        assert!(stderr(&again).contains("--new"));
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_same_create_shows_that_the_first_issue_is_in_the_trash(owner: PgPool) {
    let script = |cli: &Cli| {
        let create = "issue create Short -T ENG";
        let made = cli.text(create);
        cli.text("issue delete ENG-1");
        assert_eq!(cli.text(create), format!("{made}  (in the trash)"));
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_batch_is_created_once_and_its_entries_name_each_other(owner: PgPool) {
    let script = |cli: &Cli| {
        let plan = r#"[{ "ref": "top", "team": "ENG", "title": "Top", "estimate": 8 },
                       { "team": "ENG", "title": "Second", "parent": "ref:top" },
                       { "team": "ENG", "title": "Third", "parent": "ref:top" }]"#;
        let create = ["issue", "create-many", plan];
        let made = cli.text(&create);
        assert_eq!(keys(&made), ["ENG-1", "ENG-2", "ENG-3"]);
        assert_eq!(cli.text(&create), made);
        assert_eq!(cli.text("issue list").lines().count(), 3);
        let whole = cli.text("issue get ENG-1");
        assert!(whole.contains("estimate: 8"), "{whole}");
        assert!(whole.contains("0 of 2 closed"), "{whole}");
    };
    Acme::start(owner).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_update_with_an_expected_value_happens_once(owner: PgPool) {
    let script = |cli: &Cli| {
        let start = "issue update ENG-1 --status 'In Progress' --expect status=Backlog";
        cli.text(start);
        assert!(cli.error(5, start).contains("In Progress"));
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn several_issues_take_a_manual_order(owner: PgPool) {
    let script = |cli: &Cli| {
        let order = cli.text("issue update ENG-3 ENG-1 --rank-after none");
        assert_eq!(keys(&order), ["ENG-3", "ENG-1"]);
        let ranked = cli.text("issue list --sort rank");
        assert_eq!(keys(&ranked), ["ENG-3", "ENG-1", "ENG-2"]);
    };
    let acme = Acme::with(owner, ["One", "Two", "Three"]).await;
    acme.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_category_stands_for_the_status_of_each_issue(owner: PgPool) {
    let script = |cli: &Cli| {
        let done = cli.text("issue update ENG-1 ENG-2 --category completed");
        assert_eq!(done, "ENG-1  Done  none  -  One\nENG-2  Done  none  -  Two");
        let open = cli.text("issue list --open");
        assert_eq!(open, "ENG-3  Backlog  none  -  Three");
    };
    let acme = Acme::with(owner, ["One", "Two", "Three"]).await;
    acme.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_description_from_stdin_stays_as_it_is(owner: PgPool) {
    let script = |cli: &Cli| {
        let text = "Run `make $TARGET` and \"wait\".\n\nThen look.\n";
        let update = cli.piped("issue update ENG-1 --description -", text);
        assert!(update.status.success(), "{}", stderr(&update));
        assert_eq!(cli.json("issue get ENG-1")["description"], text);
        let shown = " by caleb (agent test):\n  Run `make $TARGET` and \"wait\".\n\n  Then look.";
        let whole = cli.text("issue get ENG-1");
        assert!(whole.contains(shown), "{whole}");
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_part_of_a_description_is_replaced_once(owner: PgPool) {
    let script = |cli: &Cli| {
        let whole = "issue update ENG-1 --description '- first\n- second'";
        cli.text(whole);
        let part = "issue update ENG-1 --replace '- first' '- 1st'";
        cli.text(part);
        let shown = cli.text("issue get ENG-1");
        assert!(shown.ends_with("  - 1st\n  - second"), "{shown}");
        assert!(cli.error(5, part).contains("occurs 0 times"));
        assert_eq!(keys(&cli.text("issue versions ENG-1")), ["2"]);
        let replaced = cli.text("issue versions ENG-1 2");
        assert_eq!(replaced, "- first\n- second");
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_in_another_team_is_found_by_its_old_key(owner: PgPool) {
    let script = |cli: &Cli| {
        cli.text("team create OPS Operations");
        let moved = cli.text("issue update ENG-1 --team OPS");
        assert_eq!(keys(&moved), ["OPS-1"]);
        assert!(cli.text("issue get eng-1").starts_with("OPS-1  "));
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_deleted_issue_leaves_the_list_until_it_is_restored(owner: PgPool) {
    let script = |cli: &Cli| {
        assert_eq!(cli.text("issue delete ENG-1"), "Trashed issue ENG-1.");
        assert_eq!(keys(&cli.text("issue list")), ["ENG-2"]);
        cli.text("issue restore ENG-1");
        assert_eq!(cli.text("issue list").lines().count(), 2);
    };
    Acme::with(owner, ["One", "Two"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_filter_names_the_parts_of_an_issue(owner: PgPool) {
    let script = |cli: &Cli| {
        cli.text("label create bug");
        cli.text("issue update ENG-1 ENG-2 --add-label bug");
        cli.text("issue update ENG-1 --status 'In Review'");
        cli.text("link create ENG-2 https://github.com/acme/api/pull/7");
        cli.text("relation create ENG-2 blocked_by ENG-1");
        for (filter, found) in [
            ("-link:none label:bug", &["ENG-2"][..]),
            ("-label:bug status:Backlog", &["ENG-3"]),
            ("-link:none or blocking:yes", &["ENG-1", "ENG-2"]),
            ("'-(link:none or blocking:yes)'", &["ENG-2"]),
            ("'status:In Review'", &["ENG-1"]),
            ("priority:none 'two'", &["ENG-2"]),
        ] {
            let listed = cli.text(&format!("issue list {filter} --sort created"));
            assert_eq!(keys(&listed), found, "{filter}");
        }
        cli.text("link delete ENG-2 https://github.com/acme/api/pull/7");
        assert_eq!(cli.text("issue list -link:none"), "");
    };
    let acme = Acme::with(owner, ["One", "Two", "Three"]).await;
    acme.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_duplicate_is_closed_and_shown_on_both(owner: PgPool) {
    let script = |cli: &Cli| {
        let closed = cli.text("relation create ENG-2 duplicate_of ENG-1");
        assert_eq!(closed, "ENG-2  Canceled  none  -  Two");
        let whole = cli.text("issue get ENG-1");
        let line = "duplicated by: ENG-2  Canceled  Two";
        assert!(whole.contains(line), "{whole}");
    };
    Acme::with(owner, ["One", "Two"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_new_issue_can_wait_for_another(owner: PgPool) {
    let script = |cli: &Cli| {
        cli.text("issue create Next -T ENG --blocked-by ENG-1");
        let whole = cli.text("issue get ENG-2");
        assert!(whole.contains("blocked by: ENG-1"), "{whole}");
        let picked = cli.text("issue get ENG-2 --fields key,blockedBy");
        assert_eq!(picked, r#"{"key":"ENG-2","blockedBy":["ENG-1"]}"#);
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn one_command_reads_an_issue_with_all_its_parts(owner: PgPool) {
    let script = |cli: &Cli| {
        cli.text("label create bug");
        cli.text("issue update ENG-2 --add-label bug");
        cli.text("comment create ENG-2 -b 'It was the clock.'");
        cli.text("link create ENG-2 https://github.com/acme/api/pull/7 --title 'Fix it'");
        let related = cli.text("relation create ENG-2 blocked_by ENG-1");
        assert!(related.starts_with("ENG-2  Backlog"), "{related}");
        let whole = cli.text("issue get ENG-2");
        assert!(
            whole.starts_with("ENG-2  Backlog  none  -  Two  [bug]\n"),
            "{whole}"
        );
        let comments = cli.text("comment list ENG-2");
        for part in [
            "blocked by: ENG-1  Backlog  One",
            "link: https://github.com/acme/api/pull/7  Fix it",
            "\nread by a person: nobody\nfollowed by: ",
            comments.as_str(),
        ] {
            assert!(whole.contains(part), "{part:?} is not in\n{whole}");
        }
    };
    Acme::with(owner, ["One", "Two"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_url_of_a_page_names_its_issue(owner: PgPool) {
    let script = |cli: &Cli| {
        let url = format!("{}/acme/ENG-1?tab=x", cli.url);
        assert!(cli.text(&format!("issue get {url}")).starts_with("ENG-1  "));
    };
    Acme::with(owner, ["One"]).await.run(script).await;
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_number_of_another_tracker_needs_an_admin(owner: PgPool) {
    let acme = Acme::start(owner).await;
    let caleb = acme.caleb().await;
    let ann = caleb.invite(&acme.server, "ann@acme.test", "member").await;
    let member = acme.cli(&ann.token("claude", "agent").await);
    let script = move |admin: &Cli| {
        let create = "issue create -T ENG -t Moved --number 42";
        let refused = member.error(4, create);
        assert!(refused.contains("Only an admin"), "{refused}");
        assert_eq!(keys(&admin.text(create)), ["ENG-42"]);
        let next = admin.text("issue create -T ENG -t Next");
        assert_eq!(keys(&next)[0], "ENG-43");
        let taken = admin.error(5, "issue create -T ENG -t Another --number 42");
        assert!(taken.contains("ENG-42 is taken"), "{taken}");
    };
    acme.run(script).await;
}
