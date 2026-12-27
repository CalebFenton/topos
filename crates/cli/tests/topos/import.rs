use std::path::PathBuf;

use sqlx::PgPool;

use crate::{Cli, world};

fn issue_from_elsewhere(number: u32, parent: Option<u32>) -> String {
    let mut line = serde_json::json!({ "issues": [{
        "issue": { "id": format!("0193a7c2-0000-7000-8000-{number:012}"), "team": "OLD",
                   "title": format!("Number {number}"), "assignee": "Ann@Old.example" },
        "number": number, "rank": number, "created_at": "2024-01-01T00:00:00Z",
        "updated_at": "2024-01-01T00:00:00Z",
        "author": { "user": "bob@old.example", "client": "linear" }
    }] });
    if let Some(parent) = parent {
        line["issues"][0]["issue"]["parent"] = format!("OLD-{parent}").into();
    }
    line.to_string()
}

#[sqlx::test(migrator = "topos_store::MIGRATOR")]
async fn a_file_becomes_a_workspace_and_a_file_again(owner: PgPool) {
    let server = world::Server::start(owner).await;
    let cli = |token: String| Cli {
        login: "/nonexistent".into(),
        url: server.url.clone(),
        token,
    };
    let from = cli(server.in_person("from", "caleb").await.token);
    let to = cli(server.in_person("copy", "ben").await.token);
    let script = move || {
        // Exceeds the 250-object batch limit and places children before parent and team.
        let issues = (1..600).map(|number| issue_from_elsewhere(number, Some(600)));
        let mut lines: Vec<_> = issues.collect();
        lines.push(issue_from_elsewhere(600, None));
        lines.push(r#"{"teams":[{"key":"OLD","name":"Old"}]}"#.to_owned());
        for (name, email) in [("Ann", "ann@old.example"), ("Bob", "bob@old.example")] {
            let user = serde_json::json!({ "users": [{ "email": email, "name": name }] });
            lines.push(user.to_string());
        }
        let file = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("import-{}.jsonl", std::process::id()));
        let path = file.to_str().unwrap();
        std::fs::write(&file, lines.join("\n")).unwrap();
        let import = ["import", path, "--as", "ann@old.example=caleb"];
        let done = from.text(&import);
        assert_eq!(done.lines().next(), Some("602 created, 0 here already"));
        assert_eq!(from.text(&import), "0 created, 602 here already");
        let one = from.text(&["issue", "view", "OLD-7", "--json"]);
        let one: serde_json::Value = serde_json::from_str(&one).unwrap();
        assert_eq!(one["assignee"], "caleb");
        assert_eq!(one["created_by"]["user"], "bob");
        assert_eq!(one["parent"], "OLD-600");

        let exported = from.text(&["export"]);
        std::fs::write(&file, &exported).unwrap();
        let done = to.text(&["import", path]);
        assert_eq!(done.lines().next(), Some("603 created, 0 here already"));
        let again = to.text(&["export"]);
        let lost = exported.lines().find(|line| !again.contains(line));
        assert_eq!(lost, None);

        std::fs::write(&file, issue_from_elsewhere(601, Some(999))).unwrap();
        let refused = to.run(&["import", path]);
        let errors = String::from_utf8(refused.stderr).unwrap();
        assert!(errors.contains("issues[OLD-601].issue.parent"), "{errors}");
        std::fs::remove_file(&file).unwrap();
    };
    tokio::task::spawn_blocking(script).await.unwrap();
}
