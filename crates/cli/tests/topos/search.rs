use crate::Cli;

pub fn searches_before_it_files(cli: &Cli) {
    let file = |title: &str, description: &str| {
        let create = ["issue", "create", title, "--team", "ENG", "--description"];
        let line = cli.text(&[&create[..], &[description]].concat());
        line.split_whitespace().next().unwrap().to_owned()
    };
    let upload = file(
        "Uploads stop halfway",
        "The proxy answers EPIPE after 30 s.",
    );
    let dark = file("Dark colors", "White hurts at night.");
    let found = cli.text(&["search", "epipe"]);
    assert_eq!(
        found.lines().take(2).collect::<Vec<_>>(),
        [
            format!("{upload}  Backlog  Uploads stop halfway").as_str(),
            "    in the description: The proxy answers EPIPE after 30 s."
        ]
    );
    let found = cli.text(&["search", "dark"]);
    let why = "    in the title; description: White hurts at night.";
    assert_eq!(found.lines().nth(1), Some(why));
    cli.text(&["comment", "create", &dark, "The logo needs a zebra too"]);
    let found = cli.text(&["search", "zebra", "colors", "--limit", "1"]);
    assert!(found.starts_with(&dark), "{found}");
    assert!(found.contains("in a comment: The logo needs a zebra too"));

    let nearest_is_upload = |arguments: &[&str]| {
        // Poll until the background embedder finishes indexing the new issues.
        for _ in 0..crate::world::TRIES {
            let found = cli.text(arguments);
            if found.contains("similar 0.") && found.starts_with(&upload) {
                return;
            }
            std::thread::sleep(crate::world::LOOK);
        }
        panic!("{upload} is not the nearest after two minutes");
    };
    let draft = "Sending a big file breaks off in the middle";
    nearest_is_upload(&["search", draft, "--limit", "1"]);
    let copy = file(draft, "");
    nearest_is_upload(&["issue", "similar", &copy, "--limit", "1"]);
}
