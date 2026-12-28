//! From words to a command: the aliases that agents type, the shape of the help, and what to say
//! about a wrong command line.

use std::ffi::OsString;

use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{Command, CommandFactory as _, FromArgMatches as _};

use crate::Cli;
use crate::failure::{Failure, Flags};
use crate::filter::mark_terms;

/// Other words for a verb. They work, and the help shows one word for one action.
const VERBS: [(&str, &[&str]); 11] = [
    ("activity", &["history", "log"]),
    ("claim", &["start", "take", "pick"]),
    ("create", &["new", "add"]),
    ("create-many", &["batch", "bulk-create"]),
    ("delete", &["remove", "rm", "revoke", "trash"]),
    ("get", &["view", "show", "read", "download"]),
    ("list", &["ls"]),
    ("remove", &["delete", "rm"]),
    ("restore", &["undelete"]),
    ("update", &["edit", "set"]),
    ("upload", &["add", "create"]),
];

const NOUNS: [(&str, &[&str]); 14] = [
    ("comment", &["comments"]),
    ("cycle", &["cycles", "sprint", "sprints"]),
    ("file", &["files", "attachment", "attachments"]),
    ("inbox", &["notification", "notifications"]),
    ("issue", &["issues"]),
    ("label", &["labels"]),
    ("link", &["links"]),
    ("milestone", &["milestones"]),
    ("project", &["projects"]),
    ("relation", &["relations"]),
    ("status", &["statuses", "state", "states"]),
    ("team", &["teams"]),
    ("token", &["tokens"]),
    ("user", &["users", "member", "members"]),
];

/// Commands of other trackers, and what does the same here. `ID` becomes the issue that was named.
const ELSEWHERE: [(&[&str], &str); 12] = [
    (
        &["close", "done", "complete", "resolve", "finish"],
        "issue update ID --category completed",
    ),
    (&["cancel"], "issue update ID --category canceled"),
    (&["reopen"], "issue update ID --category unstarted"),
    (&["comment"], "comment create ID -b TEXT"),
    (&["comments"], "comment list ID"),
    (&["link"], "link create ID URL"),
    (
        &["relate", "relation", "block", "duplicate"],
        "relation create ID TYPE OTHER, with TYPE blocks, blocked_by, duplicate_of, \
         duplicated_by or related",
    ),
    (
        &["assign"],
        "issue update ID --assignee USER, or to work on it: toposctl issue claim ID",
    ),
    (
        &["move", "status", "state", "transition"],
        "issue update ID --status NAME",
    ),
    (&["label", "tag"], "issue update ID --add-label NAME"),
    (&["attach"], "comment create ID -b TEXT --attach FILE"),
    (
        &["child", "children", "sub-issue", "subissue"],
        "issue create --team KEY -t TITLE --parent ID",
    ),
];

/// The global flags that mean something to a command.
#[derive(Clone, Copy, PartialEq, Eq)]
enum GlobalFlags {
    Nothing,
    Json,
    /// A write that `--dry-run` cannot try.
    Key,
    Write,
}

fn global_flags(path: &[&str]) -> GlobalFlags {
    match path {
        ["mcp" | "skill"] => GlobalFlags::Nothing,
        ["auth", "login" | "logout"] | ["token", "create"] => GlobalFlags::Json,
        ["file", "upload"] => GlobalFlags::Key,
        [
            _,
            "claim" | "create" | "create-many" | "delete" | "follow" | "merge" | "read" | "remove"
            | "restore" | "unfollow" | "update",
        ] => GlobalFlags::Write,
        _ => GlobalFlags::Json,
    }
}

const fn footer(flags: GlobalFlags) -> &'static str {
    match flags {
        GlobalFlags::Nothing => "",
        GlobalFlags::Json => "Also: -j, --fields (toposctl --help)",
        GlobalFlags::Key => "Also: -j, --fields, --idempotency-key (toposctl --help)",
        GlobalFlags::Write => "Also: -j, --fields, --dry-run, --idempotency-key (toposctl --help)",
    }
}

/// The whole tree, with aliases and the short help.
pub fn tree() -> Command {
    let root = Cli::command()
        .override_help(include_str!("help.txt"))
        .term_width(0);
    root.mut_subcommands(|noun| {
        let name = noun.get_name().to_owned();
        let others = NOUNS.iter().find(|(noun, _)| *noun == name);
        let noun = noun.aliases(others.map_or(&[][..], |(_, others)| others));
        if !noun.has_subcommands() {
            return leaf(noun, &[&name]);
        }
        let verbs = noun.get_subcommands().filter(|verb| !verb.is_hide_set());
        let verbs: Vec<_> = verbs.map(summary).collect();
        let template = format!(
            "{{about}}\n\nUsage: {{usage}}\n\n{}\n\nFlags: toposctl {name} COMMAND --help",
            verbs.join("\n")
        );
        let noun = noun.disable_help_subcommand(true).term_width(0);
        let noun = noun.help_template(template);
        noun.mut_subcommands(|verb| {
            let word = verb.get_name().to_owned();
            let others = VERBS.iter().find(|(verb, _)| *verb == word);
            let verb = verb.aliases(others.map_or(&[][..], |(_, others)| others));
            leaf(verb, &[&name, &word])
        })
    })
}

/// A command and the first sentence of its help.
fn summary(command: &Command) -> String {
    let about = command.get_about().map(ToString::to_string);
    let about = about.unwrap_or_default();
    let first = about
        .split_once(". ")
        .map_or(about.as_str(), |(first, _)| first);
    format!("  {:<13}{first}", command.get_name())
}

fn leaf(command: Command, path: &[&str]) -> Command {
    let about = command.get_after_help().map(ToString::to_string);
    let footer = Some(footer(global_flags(path)).to_owned()).filter(|footer| !footer.is_empty());
    let after: Vec<_> = about.into_iter().chain(footer).collect();
    let has_flags = command.get_opts().any(|flag| !flag.is_hide_set());
    let template = if has_flags {
        "{about}\n\nUsage: {usage}\n\n{options}{after-help}"
    } else {
        "{about}\n\nUsage: {usage}{after-help}"
    };
    let command = command.term_width(0).help_template(template);
    command.after_help(after.join("\n"))
}

pub enum Stop {
    /// Help or the version was asked for.
    Print(String),
    Wrong(Box<Failure>),
}

impl From<Failure> for Stop {
    fn from(failure: Failure) -> Self {
        Self::Wrong(Box::new(failure))
    }
}

/// Reads the command line; with it the flags of the command, to name them in errors.
pub fn read(arguments: Vec<OsString>) -> Result<(Cli, Flags), Stop> {
    let root = tree();
    let arguments = mark_terms(whole(&root, arguments));
    let words: Vec<_> = arguments
        .iter()
        .skip(1)
        .filter_map(|word| word.to_str())
        .collect();
    let (path, command) = place(&root, &words);
    let matches = match root.clone().try_get_matches_from(&arguments) {
        Ok(matches) => matches,
        Err(error) => {
            return Err(match error.kind() {
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
                    Stop::Print(error.to_string())
                }
                _ if words.is_empty() => Stop::Print(include_str!("help.txt").to_owned()),
                _ => explain(&error, &path, command, &words).into(),
            });
        }
    };
    let mut cli = Cli::from_arg_matches(&matches)
        .map_err(|error| Failure::usage(first_line(&error.to_string())))?;
    let names = std::iter::successors(matches.subcommand(), |(_, verb)| verb.subcommand());
    cli.options.command = names.map(|(name, _)| name).collect::<Vec<_>>().join(".");
    if cli.options.dry_run && global_flags(&path) != GlobalFlags::Write {
        let why = format!("{} does not take --dry-run.", path.join(" "));
        return Err(Failure::usage(why).into());
    }
    Ok((cli, names_of_flags(command)))
}

/// `-j` asks for errors in JSON too, wherever it stands in a line that cannot be read.
pub fn asks_for_json(arguments: &[OsString]) -> bool {
    let words = arguments.iter().filter_map(|word| word.to_str());
    let mut words = words.take_while(|word| *word != "--");
    words.any(|word| matches!(word, "-j" | "--json" | "--fields") || word.starts_with("--fields="))
}

/// Puts in the noun that agents leave out: `show ENG-3` is `issue get ENG-3`, and `me` is
/// `auth status`.
fn whole(root: &Command, mut arguments: Vec<OsString>) -> Vec<OsString> {
    let mut skip = false;
    let first = arguments.iter().skip(1).position(|word| {
        let is_value =
            std::mem::replace(&mut skip, word == "--fields" || word == "--idempotency-key");
        !is_value && !word.to_string_lossy().starts_with('-')
    });
    let Some((at, word)) = first.and_then(|at| {
        let word = arguments.get(at + 1)?.to_str()?;
        Some((at + 1, word.to_owned()))
    }) else {
        return arguments;
    };
    // `view` is a noun here, and other trackers read an issue with it.
    let next = arguments.get(at + 1).and_then(|next| next.to_str());
    if word == "view" && next.is_some_and(|next| crate::input::issue(next).is_ok()) {
        arguments.insert(at, "issue".into());
        return arguments;
    }
    // The one command about issues that is no verb of `issue`.
    if matches!(word.as_str(), "issue" | "issues") && next == Some("search") {
        arguments.remove(at);
        return arguments;
    }
    if word == "help" || root.find_subcommand(&word).is_some() {
        return arguments;
    }
    let issue = root.find_subcommand("issue");
    match word.as_str() {
        "login" | "logout" => arguments.insert(at, "auth".into()),
        "me" | "whoami" => {
            arguments[at] = "status".into();
            arguments.insert(at, "auth".into());
        }
        word if issue.is_some_and(|issue| issue.find_subcommand(word).is_some()) => {
            arguments.insert(at, "issue".into());
        }
        _ => {}
    }
    arguments
}

/// The command that the words lead to, as far as they do.
fn place<'a>(root: &'a Command, words: &[&str]) -> (Vec<&'a str>, &'a Command) {
    let (mut path, mut command) = (Vec::new(), root);
    for word in words.iter().filter(|word| !word.starts_with('-')) {
        if let Some(next) = command.find_subcommand(word) {
            path.push(next.get_name());
            command = next;
        }
    }
    (path, command)
}

fn long_flags(command: &Command) -> Vec<String> {
    let flags = command.get_opts().filter_map(clap::Arg::get_long);
    flags.chain(["fields"]).map(str::to_owned).collect()
}

/// Every name of a flag with the one that the help shows. A flag has the name of its API field as
/// an alias when it is another, so that an error of the server leads to it.
fn names_of_flags(command: &Command) -> Flags {
    let mut names = Flags::new();
    for flag in command.get_opts() {
        let Some(shown) = flag.get_long() else {
            continue;
        };
        let others = flag.get_all_aliases().unwrap_or_default();
        for name in std::iter::once(shown).chain(others) {
            names.insert(name.to_owned(), shown.to_owned());
        }
    }
    names
}

fn explain(error: &clap::Error, path: &[&str], command: &Command, words: &[&str]) -> Failure {
    let get = |kind| match error.get(kind) {
        Some(ContextValue::String(text)) => text.clone(),
        Some(ContextValue::Strings(texts)) => texts.join(", "),
        Some(ContextValue::StyledStr(text)) => text.to_string(),
        _ => String::new(),
    };
    let name = path.join(" ");
    let argument = get(ContextKind::InvalidArg);
    let usage = get(ContextKind::Usage);
    // Of `--due <DATE>` the flag.
    let flag = argument.split([' ', '=']).next().unwrap_or_default();
    let mut about = Some(usage).filter(|usage| !usage.is_empty());
    let mut candidates = Vec::new();
    let message = match error.kind() {
        ErrorKind::UnknownArgument if argument.starts_with('-') => {
            let near = get(ContextKind::SuggestedArg);
            let near = near.split([' ', '=']).next().unwrap_or_default();
            let near = canonical(command, near.trim_start_matches('-'));
            let near = near.map_or_else(String::new, |near| format!(" Did you mean --{near}?"));
            let flags = long_flags(command).into_iter();
            candidates = flags.map(|flag| format!("--{flag}")).collect();
            about = Some(format!("Flags: {}", all_flags(command)));
            format!("{name} has no flag {flag}.{near}")
        }
        ErrorKind::UnknownArgument => {
            format!("{name}: \"{argument}\" is one word too many. Put text with spaces in quotes.")
        }
        ErrorKind::InvalidSubcommand
        | ErrorKind::MissingSubcommand
        | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => {
            let word = get(ContextKind::InvalidSubcommand);
            return no_command(path, command, &word, words);
        }
        ErrorKind::MissingRequiredArgument => format!("{name} needs {argument}."),
        ErrorKind::ArgumentConflict => {
            let other = get(ContextKind::PriorArg);
            format!("{argument} does not go with {other}.")
        }
        ErrorKind::ValueValidation | ErrorKind::InvalidValue => {
            about = None;
            let value = get(ContextKind::InvalidValue);
            let why = std::error::Error::source(error).map(ToString::to_string);
            wrong_value(flag, &value, why)
        }
        _ => first_line(&error.to_string()),
    };
    let failure = Failure::usage(message).with_candidates(candidates);
    failure.with_hint(about)
}

/// The flag that the help shows, for one of its names.
fn canonical<'a>(command: &'a Command, name: &str) -> Option<&'a str> {
    let mut flags = command.get_opts().filter(|flag| !flag.is_hide_set());
    let flag = flags.find(|flag| {
        let others = flag.get_all_aliases().unwrap_or_default();
        flag.get_long() == Some(name) || others.contains(&name)
    });
    flag?.get_long()
}

/// `--due "tomorrow" is not YYYY-MM-DD.`
fn wrong_value(flag: &str, value: &str, why: Option<String>) -> String {
    let is_flag = flag.starts_with('-');
    let Some(why) = why.filter(|_| !value.is_empty() || !is_flag) else {
        return format!("{flag} needs a value.");
    };
    let why = why.trim_end_matches('.');
    if ["is ", "has ", "cannot "]
        .iter()
        .any(|word| why.starts_with(word))
    {
        let short: String = value.chars().take(80).collect();
        let flag = if is_flag {
            format!("{flag} ")
        } else {
            String::new()
        };
        format!("{flag}\"{short}\" {why}.")
    } else if is_flag {
        format!("{flag}: {why}.")
    } else {
        format!("{why}.")
    }
}

fn no_command(path: &[&str], command: &Command, word: &str, words: &[&str]) -> Failure {
    let shown = command.get_subcommands().filter(|verb| !verb.is_hide_set());
    let names: Vec<_> = shown.map(|verb| verb.get_name().to_owned()).collect();
    let all = Some(format!("Commands: {}", names.join(" ")));
    let name = if path.is_empty() {
        "toposctl".to_owned()
    } else {
        path.join(" ")
    };
    if word.is_empty() {
        let failure = Failure::usage(format!("{name} needs a command."));
        return failure.with_candidates(names).with_hint(all);
    }
    let message = format!("{name} has no command \"{word}\".");
    let mut elsewhere = ELSEWHERE.iter().filter(|_| matches!(path, [] | ["issue"]));
    if let Some((_, here)) = elsewhere.find(|(theirs, _)| theirs.contains(&word)) {
        let issue = words.iter().find(|word| crate::input::issue(word).is_ok());
        let here = here.replace("ID", issue.unwrap_or(&"ID"));
        return Failure::usage(format!("{message} Run: toposctl {here}"));
    }
    let failure = Failure::usage(message).with_candidates(names);
    failure.with_hint(all)
}

fn all_flags(command: &Command) -> String {
    let flags = command.get_opts().filter(|flag| !flag.is_hide_set());
    let flags = flags.filter_map(|flag| {
        let long = flag.get_long()?;
        Some(match flag.get_short() {
            Some(short) => format!("-{short}/--{long}"),
            None => format!("--{long}"),
        })
    });
    flags
        .chain(["-j".to_owned(), "--fields".to_owned()])
        .collect::<Vec<_>>()
        .join(" ")
}

/// Of an error of clap that has no words of its own here.
fn first_line(text: &str) -> String {
    let text = text.strip_prefix("error: ").unwrap_or(text);
    text.lines().next().unwrap_or_default().to_owned()
}

#[cfg(test)]
mod tests;
