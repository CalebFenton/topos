mod claim;
mod dry_run;
mod failures;
mod file;
mod login;
mod mcp;
mod nouns;
mod planning;
mod search;
mod similar;
#[path = "../../../server/tests/it/world.rs"]
#[expect(dead_code, reason = "the server's own tests use the rest")]
mod world;

use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use sqlx::PgPool;

struct Cli {
    /// The file of the saved login.
    login: PathBuf,
    url: String,
    token: String,
}

impl Cli {
    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(std::env::var("CARGO_BIN_EXE_toposctl").unwrap());
        command
            .args(arguments)
            .env("TOPOS_CONFIG", &self.login)
            .env("TOPOS_URL", &self.url)
            .env("TOPOS_TOKEN", &self.token);
        command
    }

    fn run(&self, arguments: &[&str]) -> Output {
        self.command(arguments).output().unwrap()
    }

    #[track_caller]
    fn text(&self, arguments: &[&str]) -> String {
        let output = self.run(arguments);
        let errors = String::from_utf8(output.stderr).unwrap();
        assert!(output.status.success(), "toposctl {arguments:?}: {errors}");
        String::from_utf8(output.stdout)
            .unwrap()
            .trim_end()
            .to_owned()
    }
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_agent_works_with_nothing_but_topos(owner: PgPool) {
    let server = world::Server::start(owner).await;
    server.read_issues();
    let agent = server.workspace("acme", "caleb").await;
    let cli = Cli {
        login: "/nonexistent".into(),
        url: server.url.clone(),
        token: agent.token,
    };
    let script = move || {
        creates_once(&cli);
        claims_and_finishes(&cli);
        keeps_text_as_it_is(&cli);
        search::searches_before_it_files(&cli);
        calls_what_has_no_command(&cli);
        plans_and_ranks(&cli);
        rewrites_a_part(&cli);
        moves_and_trashes(&cli);
    };
    tokio::task::spawn_blocking(script).await.unwrap();
}

fn creates_once(cli: &Cli) {
    cli.text(&["call", "create_team", "key=eng", "name=Engineering"]);
    let create = [
        "issue",
        "create",
        "Fix the login",
        "--team",
        "ENG",
        "--priority",
        "high",
    ];
    assert_eq!(cli.text(&create), "ENG-1  Backlog  high  -  Fix the login");
    cli.text(&["issue", "edit", "ENG-1", "--status", "Todo"]);
    let again = cli.run(&create);
    assert_eq!(
        String::from_utf8(again.stdout).unwrap().trim_end(),
        "ENG-1  Todo  high  -  Fix the login"
    );
    assert!(String::from_utf8(again.stderr).unwrap().contains("--new"));
    let mut another = create.to_vec();
    another.push("--new");
    assert!(cli.text(&another).starts_with("ENG-2 "));

    let found = cli.text(&[
        "issue",
        "list",
        "priority:high",
        "login",
        "--sort",
        "created",
    ]);
    assert_eq!(found.lines().count(), 2);
}

fn claims_and_finishes(cli: &Cli) {
    let next = cli.text(&["changes", "--after", "0", "--limit", "200"]);
    let next = next
        .lines()
        .last()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .to_owned();

    let claim = [
        "issue",
        "edit",
        "ENG-1",
        "--status",
        "In Progress",
        "--expect",
        "status=Todo",
    ];
    cli.text(&claim);
    let lost = cli.run(&claim);
    assert_eq!(lost.status.code(), Some(5));
    assert!(
        String::from_utf8(lost.stderr)
            .unwrap()
            .contains("In Progress")
    );
    assert_eq!(cli.text(&["inbox", "list"]), "");
    cli.text(&["issue", "edit", "ENG-1", "--assignee", "me"]);
    cli.text(&["issue", "edit", "eng-1", "--status", "done"]);
    assert_eq!(
        cli.text(&["issue", "list", "category:completed", "--fields", "key"]),
        r#"{"items":[{"key":"ENG-1"}],"head":16}"#
    );
    let since = cli.text(&["changes", "--after", &next]);
    assert_eq!(since.lines().count(), 4, "{since}");
    assert!(
        since.contains(r#"status: "In Progress" -> "Done""#),
        "{since}"
    );
    let inbox = cli.text(&["inbox", "list"]);
    assert!(inbox.starts_with("ENG-1  Fix the login\n"), "{inbox}");
    assert!(inbox.ends_with(" assigned it to you"), "{inbox}");
    assert_eq!(cli.run(&["inbox", "read"]).status.code(), Some(4));
    let view = cli.text(&["issue", "view", "ENG-1"]);
    assert!(view.contains("\nread by a person: nobody\nfollowed by: caleb\n"));
}

fn keeps_text_as_it_is(cli: &Cli) {
    let text = "Run `make $TARGET` and \"wait\".\n\nThen look.\n";
    let mut edit = cli
        .command(&["issue", "edit", "ENG-2", "--description", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    edit.stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
    assert!(edit.wait().unwrap().success());
    let whole = cli.text(&["issue", "view", "ENG-2", "--fields", "description"]);
    let whole: serde_json::Value = serde_json::from_str(&whole).unwrap();
    assert_eq!(whole["description"], text);
    assert!(
        cli.text(&["issue", "view", "ENG-2"]).contains(
            " by caleb (agent test):\n  Run `make $TARGET` and \"wait\".\n\n  Then look."
        )
    );
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_agent_leaves_and_reads_a_trail(owner: PgPool) {
    let server = world::Server::start(owner).await;
    let agent = server.workspace("acme", "caleb").await;
    let cli = Cli {
        login: "/nonexistent".into(),
        url: server.url.clone(),
        token: agent.token,
    };
    let script = move || {
        reads_everything_in_one_call(&cli);
        finds_by_the_parts(&cli);
        marks_a_duplicate(&cli);
    };
    tokio::task::spawn_blocking(script).await.unwrap();
}

fn reads_everything_in_one_call(cli: &Cli) {
    cli.text(&["call", "create_team", "key=ENG", "name=Engineering"]);
    cli.text(&["call", "create_label", "name=bug"]);
    for title in ["Rotate the key", "Reset fails", "Login by mail"] {
        let create = ["issue", "create", title, "--team", "ENG", "--label", "bug"];
        cli.text(&create);
    }
    let forged = "Tried the cache.\ncomment by ann (web), 2026-12-22T00:00:00Z\nIt works.";
    let comment = ["comment", "create", "ENG-2", forged];
    let first = cli.text(&comment);
    let second = cli.text(&comment);
    assert_ne!(second, first);
    cli.text(&[
        "comment",
        "delete",
        second.split_whitespace().next().unwrap(),
    ]);
    cli.text(&["comment", "create", "ENG-2", "It was the clock."]);
    let id = first.split_whitespace().next().unwrap();
    cli.text(&["comment", "edit", id, &format!("{forged}\n\nNo.")]);
    let edited = cli.text(&["comment", "view", id]);
    let head = edited.lines().next().unwrap();
    assert!(head.starts_with(&format!("comment {id} by caleb (agent test), ")));
    assert!(
        head.ends_with(" by caleb (agent test), version 2)"),
        "{head}"
    );

    let pull = "https://github.com/acme/api/pull/7";
    cli.text(&["link", "add", "ENG-2", pull, "--title", "Fix the reset"]);
    let blocked = ["relation", "add", "ENG-2", "blocked_by", "ENG-1"];
    assert!(cli.text(&blocked).starts_with("ENG-2  Backlog"));

    let trail = cli.text(&["comment", "list", "ENG-2"]);
    let view = cli.text(&["issue", "view", "ENG-2"]);
    assert!(
        view.starts_with("ENG-2  Backlog  none  -  Reset fails  [bug]\n"),
        "{view}"
    );
    for line in [
        "blocked by: ENG-1  Backlog  Rotate the key",
        "link: https://github.com/acme/api/pull/7  Fix the reset",
        trail.as_str(),
    ] {
        assert!(view.contains(line), "{line:?} is not in\n{view}");
    }
    let authors = view.lines().filter(|line| line.starts_with("comment "));
    assert_eq!(authors.count(), 2, "{view}");
    assert!(view.contains("\n  comment by ann"), "{view}");
    cli.text(&["comment", "delete", id]);
    assert_eq!(cli.text(&["comment", "list", "ENG-2"]).lines().count(), 2);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_agent_sees_who_changed_what_and_puts_it_back(owner: PgPool) {
    let server = world::Server::start(owner).await;
    server.acme().await;
    let caleb = server.sign_in("caleb@acme.test").await.open("acme");
    for (title, text) in [("Stays", "Kept."), ("Goes", "First.")] {
        let new = serde_json::json!({ "team": "ENG", "title": title, "description": text });
        caleb.post("/issues", new).await;
    }
    let file = caleb.token("laptop", "person").await;
    let file = file.upload("run.log", b"line one").await.unwrap();
    let body = format!("My words. {}", file.markdown);
    let comment = caleb.post(
        "/issues/ENG-1/comments",
        serde_json::json!({ "body": body }),
    );
    let comment = comment.await["id"].as_str().unwrap().to_owned();
    let cli = Cli {
        login: "/nonexistent".into(),
        url: server.url.clone(),
        token: caleb.token("claude", "agent").await.token,
    };
    let file = file.id.to_string();
    let script = move || {
        puts_back_a_comment_and_a_file(&cli, &comment, &body, &file);
        reads_the_texts_of_a_merged_issue(&cli);
        let changes = cli.text(&[
            "changes", "--after", "0", "--issue", "ENG-1", "--limit", "200",
        ]);
        for line in [
            format!(" caleb (agent claude) trash comment {comment} on ENG-1; trashed_at: null -> "),
            format!(" caleb (agent claude) restore file {file} run.log on ENG-1; trashed_at: "),
            " caleb (web) create issue ENG-1".to_owned(),
        ] {
            assert!(changes.contains(&line), "{line:?} is not in\n{changes}");
        }
        cli.text(&["issue", "delete", "ENG-1"]);
        let inbox = cli.text(&["inbox", "list"]);
        let trashed = "ENG-1  Stays  (in the trash)\n";
        assert!(inbox.starts_with(trashed), "{inbox}");
        assert!(
            inbox
                .lines()
                .nth(1)
                .unwrap()
                .ends_with(" caleb (agent claude) moved it to the trash")
        );
        let view = cli.text(&["issue", "view", "ENG-1"]);
        assert!(
            view.contains(" caleb (agent claude) moved the issue to the trash\n"),
            "{view}"
        );
    };
    tokio::task::spawn_blocking(script).await.unwrap();
}

fn puts_back_a_comment_and_a_file(cli: &Cli, comment: &str, body: &str, file: &str) {
    let view = || cli.text(&["issue", "view", "ENG-1"]);
    assert!(!view().contains("\ntrail: "), "nobody edited anything");
    cli.text(&["comment", "edit", comment, "Its words."]);
    let shown = view();
    let line = format!("comment {comment} by caleb (web), ");
    let head = shown
        .lines()
        .find(|shown| shown.starts_with(&line))
        .unwrap();
    assert!(
        head.ends_with(" by caleb (agent claude), version 2)"),
        "{head}"
    );
    let done = |what: &str| {
        let shown = view();
        let mut trail = shown.lines().filter(|line| line.starts_with("trail: "));
        let last = trail.next_back().unwrap().to_owned();
        assert!(
            last.ends_with(&format!(" caleb (agent claude) {what}")),
            "{last}"
        );
        shown
    };
    done(&format!("edited comment {comment}, version 1 -> 2"));
    let versions = cli.text(&["comment", "versions", comment]);
    assert!(
        versions.starts_with("1  ") && versions.ends_with(" by caleb (web)"),
        "{versions}"
    );
    assert_eq!(cli.text(&["comment", "versions", comment, "1"]), body);
    cli.text(&["comment", "edit", comment, body]);

    cli.text(&["comment", "delete", comment]);
    let shown = done(&format!("deleted comment {comment}"));
    assert!(!shown.contains("My words."), "{shown}");
    let trashed = cli.text(&["comment", "view", comment]);
    assert!(
        trashed.contains("  (in the trash)\n  My words."),
        "{trashed}"
    );
    cli.text(&["comment", "restore", comment]);
    assert!(done(&format!("restored comment {comment}")).contains("My words."));

    cli.text(&["file", "delete", file]);
    done(&format!("deleted file {file} run.log"));
    let gone = cli.run(&["file", "view", file]);
    let errors = String::from_utf8(gone.stderr).unwrap();
    assert!(errors.contains("is in the trash"), "{errors}");
    cli.text(&["file", "restore", &format!("/files/{file}")]);
    done(&format!("restored file {file} run.log"));
    assert_eq!(cli.text(&["file", "view", file]), "line one");
}

fn reads_the_texts_of_a_merged_issue(cli: &Cli) {
    let edit = [
        "issue",
        "edit",
        "ENG-2",
        "--title",
        "Gone",
        "--replace",
        "First",
        "Second",
    ];
    cli.text(&edit);
    cli.text(&["issue", "merge", "ENG-2", "--into", "ENG-1", "--yes"]);
    let versions = cli.text(&["issue", "versions", "ENG-1"]);
    let numbers = versions
        .lines()
        .map(|line| line.split("  ").take(2).collect::<Vec<_>>());
    assert_eq!(
        numbers.collect::<Vec<_>>(),
        [["ENG-2", "2"], ["ENG-2", "1"]]
    );
    assert_eq!(cli.text(&["issue", "versions", "ENG-2", "1"]), "First.");
    let view = cli.text(&["issue", "view", "ENG-1"]);
    for line in [
        r#"edited the title of ENG-2: "Goes" -> "Gone"; edited the description of ENG-2, version 1 -> 2"#,
        "merged ENG-2 into this issue",
    ] {
        assert!(
            view.contains(&format!(" caleb (agent claude) {line}\n")),
            "{view}"
        );
    }
}

fn finds_by_the_parts(cli: &Cli) {
    let find = |filter: &[&str]| {
        let mut list = vec!["issue", "list"];
        list.extend(filter);
        list.extend(["--sort", "created"]);
        let found = cli.text(&list);
        let keys = found.lines().map(|line| line.split("  ").next().unwrap());
        keys.collect::<Vec<_>>().join(" ")
    };
    assert_eq!(find(&["-link:none", "label:bug"]), "ENG-2");
    cli.text(&["issue", "edit", "ENG-3", "--remove-label", "bug"]);
    assert_eq!(find(&["-label:bug", "status:Backlog"]), "ENG-3");
    assert_eq!(find(&["-link:none", "or", "blocking:yes"]), "ENG-1 ENG-2");
    assert_eq!(find(&["-(link:none or blocking:yes)"]), "ENG-2");
    cli.text(&["issue", "edit", "ENG-1", "--status", "In Review"]);
    assert_eq!(find(&["status:In Review"]), "ENG-1");
    cli.text(&[
        "link",
        "remove",
        "ENG-2",
        "https://github.com/acme/api/pull/7",
    ]);
    assert_eq!(find(&["-link:none"]), "");
}

fn marks_a_duplicate(cli: &Cli) {
    let closed = cli.text(&["relation", "add", "ENG-3", "duplicate_of", "ENG-2"]);
    assert_eq!(closed, "ENG-3  Canceled  none  -  Login by mail");
    let view = cli.text(&["issue", "view", "ENG-2"]);
    let line = "duplicated by: ENG-3  Canceled  Login by mail";
    assert!(view.contains(line), "{view}");
    let new = [
        "issue",
        "create",
        "Next",
        "--team",
        "ENG",
        "--blocked-by",
        "ENG-2",
    ];
    cli.text(&new);
    assert!(
        cli.text(&["issue", "view", "ENG-4"])
            .contains("blocked by: ENG-2")
    );
    let json = cli.text(&["issue", "view", "ENG-4", "--fields", "key,blocked_by"]);
    assert_eq!(json, r#"{"key":"ENG-4","blocked_by":["ENG-2"]}"#);
}

fn calls_what_has_no_command(cli: &Cli) {
    let errors = |arguments: &[&str], code: i32| {
        let output = cli.run(arguments);
        assert_eq!(output.status.code(), Some(code), "{arguments:?}");
        String::from_utf8(output.stderr).unwrap()
    };
    let all = cli.text(&["call", "--list"]);
    assert_eq!(cli.text(&["call"]), all);
    assert!(all.contains("\ncreate_label  Create a label\n"), "{all}");
    assert!(!all.contains("\ncreate_invitations "), "{all}");
    assert!(cli.text(&["call", "--help"]).contains("--list"));
    let about = cli.text(&["call", "create_status", "--help"]);
    assert!(about.contains("\n  category=  Needed. One of backlog, "));
    let example = "\nexample: toposctl call create_status team=ENG name=Blocked category=started";
    assert!(about.ends_with(example), "{about}");
    let about = cli.text(&["call", "list_changes", "--help"]);
    assert!(
        about.ends_with("\nexample: toposctl call list_changes after=0"),
        "{about}"
    );

    cli.text(&["call", "create_label", "name=404", "color=#d97706"]);
    cli.text(&["call", "create_label", "name=a b"]);
    let labels = ["add_labels=404", "add_labels=a b"];
    let edit = ["call", "update_issue", "issue=ENG-1", "fields=key,labels"];
    assert_eq!(
        cli.text(&[&edit[..], &labels].concat()),
        r#"{"key":"ENG-1","labels":["404","a b"]}"#
    );
    // The same JSON as the command prints.
    let read = [
        "call",
        "get_issue",
        "issue=ENG-1",
        "fields=key,parent,blocks",
    ];
    assert_eq!(cli.text(&read), r#"{"key":"ENG-1","blocks":[]}"#);

    let delete = ["call", "delete_label", "label=a b"];
    assert!(errors(&delete, 2).contains("--yes"));
    let delete = [&delete[..], &["--yes"]].concat();
    assert_eq!(cli.text(&delete), r#"{"done":true}"#);

    let unknown = errors(&["call", "make_label"], 3);
    assert!(unknown.contains(" Available: create_label, "), "{unknown}");
    let guessed = errors(&["call", "create_label", "title=x"], 2);
    assert!(
        guessed.contains("\n  name=  Needed. ") && guessed.contains("title: "),
        "{guessed}"
    );
    errors(&["call", "create_label", "name"], 2);
}

fn keys(text: &str) -> Vec<&str> {
    let words = text
        .lines()
        .filter_map(|line| line.split_whitespace().next());
    words.collect()
}

fn plans_and_ranks(cli: &Cli) {
    cli.text(&["call", "create_team", "key=PLAN", "name=Planning"]);
    let plan = r#"[{ "ref": "top", "team": "PLAN", "title": "Top", "estimate": 8 },
                   { "team": "PLAN", "title": "Second", "parent": "ref:top" },
                   { "team": "PLAN", "title": "Third", "parent": "ref:top" }]"#;
    let create = ["issue", "create-many", plan];
    let made = cli.text(&create);
    assert_eq!(keys(&made), ["PLAN-1", "PLAN-2", "PLAN-3"]);
    assert_eq!(cli.text(&create), made);
    let ranked = ["issue", "list", "team:PLAN", "--sort", "rank"];
    assert_eq!(cli.text(&ranked).lines().count(), 3);
    let whole = cli.text(&["issue", "view", "PLAN-1"]);
    assert!(
        whole.contains("estimate: 8") && whole.contains("0 of 2 closed"),
        "{whole}"
    );

    let order = ["issue", "edit", "PLAN-3", "PLAN-1", "--rank-after", "none"];
    assert_eq!(keys(&cli.text(&order)), ["PLAN-3", "PLAN-1"]);
    assert_eq!(keys(&cli.text(&ranked)), ["PLAN-3", "PLAN-1", "PLAN-2"]);
}

fn rewrites_a_part(cli: &Cli) {
    let edit = [
        "issue",
        "edit",
        "PLAN-1",
        "--description",
        "- first\n- second",
    ];
    cli.text(&edit);
    let part = ["issue", "edit", "PLAN-1", "--replace", "- first", "- 1st"];
    cli.text(&part);
    assert!(
        cli.text(&["issue", "view", "PLAN-1"])
            .ends_with("  - 1st\n  - second")
    );
    let gone = cli.run(&part);
    let errors = String::from_utf8(gone.stderr).unwrap();
    assert!(errors.contains("occurs 0 times"), "{errors}");
    assert_eq!(keys(&cli.text(&["issue", "versions", "PLAN-1"])), ["2"]);
    let old = cli.text(&["issue", "versions", "PLAN-1", "2"]);
    assert_eq!(old, "- first\n- second");
}

fn moves_and_trashes(cli: &Cli) {
    let moved = cli.text(&["issue", "edit", "PLAN-2", "--team", "ENG"]);
    let new = keys(&moved)[0].to_owned();
    assert!(new.starts_with("ENG-"));
    assert_eq!(keys(&cli.text(&["issue", "view", "plan-2"]))[0], new);

    cli.text(&["issue", "delete", "PLAN-1"]);
    let listed = ["issue", "list", "team:PLAN"];
    assert_eq!(keys(&cli.text(&listed)), ["PLAN-3"]);
    // The same command again shows what it made before, which is in the trash.
    let create = ["issue", "create", "Short", "--team", "PLAN"];
    let made = cli.text(&create);
    cli.text(&["issue", "delete", keys(&made)[0]]);
    let line = made.lines().next().unwrap();
    assert_eq!(cli.text(&create), format!("{line}  (in the trash)"));
    cli.text(&["issue", "restore", "PLAN-1"]);
    assert_eq!(cli.text(&listed).lines().count(), 2);

    let merge = ["issue", "merge", "PLAN-3", "--into", "PLAN-1", "-y"];
    assert_eq!(keys(&cli.text(&merge)), ["PLAN-1"]);
}
