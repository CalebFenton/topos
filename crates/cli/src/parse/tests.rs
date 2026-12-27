use super::*;
use crate::failure::Kind;

/// About 500 tokens for the root, which lists everything, and 450 for the others: agents read a
/// screen for each command that they do not know. A token of `o200k_base` is 3.7 to 4.1 bytes here.
const ROOT: usize = 1930;
const SCREEN: usize = 1660;

/// Minimal shell-style word splitter for command lines.
fn words(line: &str) -> Vec<OsString> {
    let (mut words, mut word, mut quote) = (Vec::new(), None::<String>, None);
    for c in line.chars() {
        match (quote, c) {
            (Some(open), c) if c == open => quote = None,
            (None, '\'' | '"') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None, ' ') => words.extend(word.take()),
            (None, '#' | '<' | '>' | '|') if word.is_none() => break,
            (_, c) => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words.into_iter().map(Into::into).collect()
}

fn wrong(line: &str) -> Option<Failure> {
    match read(words(line)) {
        Err(Stop::Wrong(failure)) => Some(*failure),
        _ => None,
    }
}

fn leaves() -> Vec<(String, Command)> {
    let mut root = tree();
    root.build();
    let mut all = Vec::new();
    let mut left = vec![(String::from("toposctl"), root)];
    while let Some((path, command)) = left.pop() {
        for next in command
            .get_subcommands()
            .filter(|next| next.get_name() != "help")
        {
            left.push((format!("{path} {}", next.get_name()), next.clone()));
        }
        all.push((path, command));
    }
    all
}

/// Every line of the skill file and of a help screen that is a command.
#[test]
fn the_commands_of_the_skill_file_and_of_the_help_exist() {
    let mut texts = vec![include_str!("../skill.md").to_owned()];
    texts.extend(
        leaves()
            .into_iter()
            .map(|(_, mut one)| one.render_help().to_string()),
    );
    let lines = texts
        .iter()
        .flat_map(|text| text.lines())
        .map(str::trim_start);
    let lines: Vec<_> = lines.filter(|line| line.starts_with("toposctl ")).collect();
    assert!(lines.len() > 40, "{}", lines.len());
    for line in lines {
        // The parser reads these files; and not the stdin of the test.
        let line = line.replace(" URL", " https://x.test");
        let known = [
            "shot.png",
            "run.log",
            "result.md",
            "note.md",
            "draft.md",
            "- ",
        ];
        let line = known.iter().fold(format!("{line} "), |line, file| {
            let there = if *file == "- " {
                "Cargo.toml "
            } else {
                "Cargo.toml"
            };
            line.replace(&format!(" {file}"), &format!(" {there}"))
        });
        if line.contains("KEY=VALUE") || line.contains("COMMAND") {
            continue;
        }
        let failure = wrong(&line);
        assert!(failure.is_none(), "{line}: {failure:?}");
    }
}

#[test]
fn a_new_field_of_the_filter_is_where_agents_read_of_it() {
    let document = topos_server::document();
    let list = &document["paths"]["/api/v1/issues"]["get"]["parameters"];
    let mut list = list.as_array().unwrap().iter();
    let filter = list.find(|parameter| parameter["name"] == "filter");
    let about = filter.unwrap()["description"].as_str().unwrap().to_owned();
    let help = leaves()
        .into_iter()
        .find(|(path, _)| path == "toposctl issue list");
    let help = help.unwrap().1.render_help().to_string();
    for text in [about, help] {
        let words: Vec<_> = text.split(|c: char| !c.is_alphanumeric()).collect();
        for field in topos_api::filter::FIELDS {
            assert!(words.contains(field), "`{field}` is not in: {text}");
        }
    }
}

#[test]
fn every_command_and_argument_has_help_and_no_screen_is_long() {
    tree().debug_assert();
    for (path, mut command) in leaves() {
        let screen = command.render_help().to_string();
        let most = if path == "toposctl" { ROOT } else { SCREEN };
        assert!(
            screen.len() <= most,
            "{path}: {} bytes\n{screen}",
            screen.len()
        );
        assert!(
            command.get_about().is_some() || path == "toposctl",
            "{path}"
        );
        let mut arguments = command.get_arguments();
        let bare = arguments.find(|argument| argument.get_help().is_none());
        assert!(bare.is_none(), "{path}: {bare:?}");
    }
}

#[test]
fn the_root_help_names_every_command() {
    let help = include_str!("../help.txt");
    let (_, help) = help.split_once("All commands:").unwrap();
    for noun in tree().get_subcommands() {
        let line = help.lines().find(|line| {
            let mut words = line.split([' ', ',']).filter(|word| !word.is_empty());
            line.starts_with("  ") && words.any(|word| word == noun.get_name())
        });
        let line = line.unwrap_or_else(|| panic!("{} is not there", noun.get_name()));
        for verb in noun.get_subcommands().filter(|verb| !verb.is_hide_set()) {
            let is_there = line.split([' ', ':']).any(|word| word == verb.get_name());
            assert!(is_there, "{} {}", noun.get_name(), verb.get_name());
        }
    }
}

#[test]
fn what_agents_type_works() {
    for line in [
        "topos show ENG-3",
        "topos view ENG-3 --comments",
        "topos list --team ENG",
        "topos start ENG-3",
        "topos -j show ENG-3",
        "topos --fields key,title list",
        "topos issue new Title --team ENG",
        "topos issue create -t Title -T ENG --labels bug,ui -b Text",
        "topos issues ls -label:bug",
        "topos issue search login fails",
        "topos issue search login --team ENG",
        "topos issue update ENG-1 --state Done",
        "topos comment add ENG-1 text",
        "topos relation add ENG-1 blocked-by ENG-2 ENG-3",
        "topos members list",
        "topos whoami",
        "topos me",
        "topos logout",
    ] {
        let failure = wrong(line);
        assert!(failure.is_none(), "{line}: {failure:?}");
    }
}

#[test]
fn a_command_of_another_tracker_gets_the_one_of_this() {
    for (line, there) in [
        (
            "t issue close ENG-1",
            "toposctl issue update ENG-1 --category completed",
        ),
        (
            "t close ENG-1",
            "toposctl issue update ENG-1 --category completed",
        ),
        (
            "t issue comment ENG-1 hi",
            "toposctl comment create ENG-1 -b TEXT",
        ),
        (
            "t issue link ENG-1 https://x.y",
            "toposctl link create ENG-1 URL",
        ),
        (
            "t issue relate ENG-1 ENG-2",
            "toposctl relation create ENG-1 TYPE OTHER",
        ),
    ] {
        let failure = wrong(line).expect(line);
        let text = format!("{failure:?}");
        assert!(
            failure.is(Kind::Usage) && text.contains(there),
            "{line}: {text}"
        );
    }
}

#[test]
fn a_wrong_line_says_what_is_right() {
    for (line, message) in [
        (
            "t issue update ENG-1 --stat x",
            "issue update has no flag --stat. Did you mean --status?",
        ),
        (
            "t issue update ENG-1 --due tomorrow",
            "--due \"tomorrow\" is not YYYY-MM-DD.",
        ),
        (
            "t issue update ENG-1 -r hi",
            "--priority \"hi\" is not one of urgent, high, medium, low, none.",
        ),
        (
            "t issue update ENG-1 --status ''",
            "--status needs a value.",
        ),
        (
            "t issue get foo",
            "\"foo\" is not an issue key such as ENG-12, or the issue's URL.",
        ),
        (
            "t issue create",
            "issue create needs --team <KEY>, <TITLE>.",
        ),
        (
            "t issue list --dry-run",
            "issue list does not take --dry-run.",
        ),
        (
            "t file upload Cargo.toml --dry-run",
            "file upload does not take --dry-run.",
        ),
        ("t issue", "issue needs a command."),
        ("t frob", "toposctl has no command \"frob\"."),
    ] {
        let failure = wrong(line).expect(line);
        let shown = serde_json::json!(failure);
        assert_eq!(shown["message"], message, "{line}");
        assert_eq!(shown["exit_code"], 2, "{line}");
    }
}
