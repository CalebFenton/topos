use sqlx::PgPool;

use crate::{Cli, world};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nand what follows";

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_agent_attaches_and_reads_files(owner: PgPool) {
    let server = world::Server::start(owner).await;
    let agent = server.workspace("acme", "caleb").await;
    let dir = world::FilesDir::new();
    std::fs::create_dir_all(&dir.0).unwrap();
    let cli = Cli {
        login: "/nonexistent".into(),
        url: server.url.clone(),
        token: agent.token,
    };
    let script = move || {
        let path = |name: &str| dir.0.join(name).to_str().unwrap().to_owned();
        let (shot, log) = (path("shot.png"), path("run.log"));
        std::fs::write(&shot, PNG).unwrap();
        std::fs::write(&log, "\u{1b}[31mpanicked\n").unwrap();
        cli.text(&["call", "create_team", "key=ENG", "name=Engineering"]);
        attaches(&cli, &shot, &log);
        creates_once_with_a_file(&cli, &shot);
        adds_to_a_description(&cli, &shot, &log);
        refuses_before_it_sends(&cli, &path("none.log"), &path("large.log"));
    };
    tokio::task::spawn_blocking(script).await.unwrap();
}

fn files(cli: &Cli, issue: &str) -> Vec<(String, String)> {
    let view = cli.text(&["issue", "view", issue]);
    let files = view.lines().filter_map(|line| line.strip_prefix("file: "));
    let words = files.map(|line| line.split_whitespace());
    let pair = words.map(|mut words| (words.next().unwrap(), words.next().unwrap()));
    pair.map(|(id, name)| (id.to_owned(), name.to_owned()))
        .collect()
}

fn attaches(cli: &Cli, shot: &str, log: &str) {
    cli.text(&["issue", "create", "It fails", "--team", "ENG"]);
    let text = format!("The page is empty: ![the page]({shot})");
    let create = ["comment", "create", "ENG-1", &text];
    let create = [&create[..], &["--attach", shot, "--attach", log]].concat();
    cli.text(&create);
    let found = files(cli, "ENG-1");
    let names: Vec<_> = found.iter().map(|(_, name)| name.as_str()).collect();
    assert_eq!(names, ["shot.png", "run.log"]);
    let trail = cli.text(&["comment", "list", "ENG-1"]);
    let picture = format!("The page is empty: ![the page](/files/{})", found[0].0);
    assert!(trail.contains(&picture), "{trail}");
    assert!(trail.contains(&format!("[run.log](/files/{})", found[1].0)));

    // Piped stdout preserves raw file bytes without TTY control-char stripping.
    let link = format!("/files/{}", found[1].0);
    let read = cli.run(&["file", "view", &link]);
    assert_eq!(read.stdout, b"\x1b[31mpanicked\n");
    let read = cli.run(&["file", "view", &found[0].0]);
    assert_eq!((read.status.code(), read.stdout.len()), (Some(2), 0));
    let saved = format!("{shot}.saved");
    cli.text(&["file", "view", &found[0].0, "-o", &saved]);
    assert_eq!(std::fs::read(&saved).unwrap(), PNG);

    let again = [&create[..], &["--idempotency-key", "k"]].concat();
    assert_eq!(cli.text(&again), cli.text(&again));
    assert_eq!(files(cli, "ENG-1").len(), 4);

    cli.text(&["comment", "create", "ENG-1", "--attach", log]);
    let last = files(cli, "ENG-1").pop().unwrap().0;
    cli.text(&["file", "delete", &last]);
    assert_eq!(files(cli, "ENG-1").len(), 4);
    let gone = cli.run(&["file", "view", &last]);
    assert_eq!(gone.status.code(), Some(3));
}

fn creates_once_with_a_file(cli: &Cli, shot: &str) {
    let create = ["issue", "create", "With a file", "--team", "ENG"];
    let create = [&create[..], &["--attach", shot]].concat();
    let line = "ENG-2  Backlog  none  -  With a file";
    assert!(cli.text(&create).starts_with(line));
    assert_eq!(cli.text(&create), line);
    assert_eq!(files(cli, "ENG-2").len(), 1);
    std::fs::write(shot, [PNG, b"!"].concat()).unwrap();
    assert!(cli.text(&create).starts_with("ENG-3 "));
}

fn adds_to_a_description(cli: &Cli, shot: &str, log: &str) {
    let edit = ["issue", "edit", "ENG-3", "--status", "Todo"];
    cli.text(&[&edit[..], &["--attach", log]].concat());
    let names: Vec<_> = files(cli, "ENG-3").into_iter().map(|(_, n)| n).collect();
    assert_eq!(names, ["shot.png", "run.log"]);
    let view = cli.text(&["issue", "view", "ENG-3"]);
    assert!(view.starts_with("ENG-3  Todo"), "{view}");
    assert!(view.contains("![shot.png]") && view.contains("[run.log]"));
    let two = cli.run(&["issue", "edit", "ENG-2", "ENG-3", "--attach", shot]);
    assert_eq!(two.status.code(), Some(2));

    let markdown = cli.text(&["file", "add", shot, log]);
    assert_eq!(markdown.lines().count(), 2);
    assert!(markdown.starts_with("![shot.png](/files/"), "{markdown}");
}

fn refuses_before_it_sends(cli: &Cli, none: &str, large: &str) {
    let before = cli.text(&["changes", "--after", "0"]);
    let file = std::fs::File::create(large).unwrap();
    file.set_len(topos_api::File::MOST + 1).unwrap();
    for path in [none, large] {
        let wrong = cli.run(&["comment", "create", "ENG-1", "See", "--attach", path]);
        assert_eq!(wrong.status.code(), Some(2), "{path}");
    }
    assert_eq!(cli.text(&["changes", "--after", "0"]), before);
    file.set_len(topos_api::File::MOST).unwrap();
    cli.text(&[
        "comment",
        "create",
        "ENG-1",
        "At the limit",
        "--attach",
        large,
    ]);
}
