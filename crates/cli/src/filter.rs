//! The filter of a list: terms as the API has them, and flags for the common ones.

use std::ffi::OsString;

use clap::Args;
use topos_api::Ref;

use crate::input;

/// Sentinel prefix so clap does not parse negated filter terms as flags.
const MARK: char = '\u{1}';

#[derive(Clone, Debug)]
pub struct Term(String);

impl From<&str> for Term {
    fn from(argument: &str) -> Self {
        Self(argument.trim_start_matches(MARK).to_owned())
    }
}

// Do not use a doc comment here: clap would overwrite the help of commands that flatten this.
#[derive(Args, Default)]
pub struct Flags {
    /// Team key.
    #[arg(short = 'T', long, value_name = "KEY", value_delimiter = ',', value_parser = input::name)]
    team: Vec<Ref>,
    /// Username, email, me or none.
    #[arg(short, long, value_name = "USER", value_delimiter = ',', value_parser = input::name)]
    assignee: Vec<Ref>,
    /// Status, such as "In Review".
    #[arg(
        short, long, alias = "state", value_name = "NAME", value_delimiter = ',',
        value_parser = input::name
    )]
    status: Vec<Ref>,
    /// backlog, unstarted, started, completed or canceled.
    #[arg(
        long, aliases = ["state-group", "status-category"], value_name = "NAME",
        value_delimiter = ',', value_parser = input::name
    )]
    category: Vec<Ref>,
    /// Leave out completed and canceled.
    #[arg(long)]
    open: bool,
    /// urgent, high, medium, low or none.
    #[arg(short = 'r', long, value_name = "LEVEL", value_delimiter = ',', value_parser = input::name)]
    priority: Vec<Ref>,
    /// Label, or none.
    #[arg(long, alias = "labels", value_name = "NAME", value_delimiter = ',', value_parser = input::name)]
    label: Vec<Ref>,
    /// Project, or none.
    #[arg(short = 'P', long, value_name = "NAME", value_delimiter = ',', value_parser = input::name)]
    project: Vec<Ref>,
    /// Milestone, or none.
    #[arg(long, hide = true, value_delimiter = ',', value_parser = input::name)]
    milestone: Vec<Ref>,
    /// Number, active, next or none.
    #[arg(long, hide = true, value_delimiter = ',', value_parser = input::name)]
    cycle: Vec<Ref>,
    /// Parent issue.
    #[arg(long, hide = true, value_delimiter = ',', value_parser = input::issue)]
    parent: Vec<Ref>,
    /// Who made it.
    #[arg(long, hide = true, alias = "author", value_delimiter = ',', value_parser = input::name)]
    creator: Vec<Ref>,
}

/// Every flag and every term must match.
pub fn filter(terms: &[Term], flags: &Flags) -> Option<String> {
    let terms: Vec<_> = terms.iter().map(|Term(term)| quote(term)).collect();
    let mut all = terms.join(" ");
    let named = [
        ("team", &flags.team),
        ("assignee", &flags.assignee),
        ("status", &flags.status),
        ("category", &flags.category),
        ("priority", &flags.priority),
        ("label", &flags.label),
        ("project", &flags.project),
        ("milestone", &flags.milestone),
        ("cycle", &flags.cycle),
        ("parent", &flags.parent),
        ("creator", &flags.creator),
    ];
    let named = named.iter().filter(|(_, names)| !names.is_empty());
    let mut flags: Vec<_> = named
        .map(|(field, names)| term(field, names))
        .chain(
            flags
                .open
                .then(|| "-category:completed,canceled".to_owned()),
        )
        .collect();
    if !all.is_empty() {
        // `or` binds looser than the space between terms.
        if !flags.is_empty() && all.to_lowercase().contains(" or ") {
            all = format!("({all})");
        }
        flags.push(all);
    }
    Some(flags.join(" ")).filter(|filter| !filter.is_empty())
}

pub fn term(field: &str, names: &[Ref]) -> String {
    let quoted = |name: &Ref| {
        let name = name.as_str();
        let plain = |c: char| c.is_alphanumeric() || "-_.@".contains(c);
        if name.chars().all(plain) {
            name.to_owned()
        } else {
            format!("\"{}\"", name.replace('"', "\\\""))
        }
    };
    let names: Vec<_> = names.iter().map(quoted).collect();
    format!("{field}:{}", names.join(","))
}

/// Filter fields whose values can contain spaces.
const NAMED: [&str; 4] = ["status", "label", "project", "milestone"];

/// Restores quotes stripped by the shell from a single `field:value` term
/// (such as `status:"In Review"`).
fn quote(argument: &str) -> String {
    let positive = argument.strip_prefix('-').unwrap_or(argument);
    let with_spaces = positive.split_once(':').filter(|(field, names)| {
        NAMED.contains(field) && names.contains(' ') && !names.contains(['"', ':', '(', ')'])
    });
    let Some((_, names)) = with_spaces else {
        return argument.to_owned();
    };
    let field = argument.strip_suffix(names).unwrap_or_default();
    let quoted: Vec<_> = names.split(',').map(|name| format!("\"{name}\"")).collect();
    format!("{field}{}", quoted.join(","))
}

/// Prefixes negated filter terms (`-label:bug`, `-(...)`) with `MARK` on
/// `list` commands so clap does not parse them as short flags; `Term::from`
/// strips `MARK`.
pub fn mark_terms(arguments: Vec<OsString>) -> Vec<OsString> {
    if !arguments
        .iter()
        .any(|argument| argument == "list" || argument == "ls")
    {
        return arguments;
    }
    let mark = |argument: OsString| {
        let term = argument.to_str().and_then(|text| text.strip_prefix('-'));
        let name_end = term.and_then(|term| term.find(|c: char| !c.is_ascii_alphabetic()));
        match term.zip(name_end) {
            Some((term, end)) if term[end..].starts_with([':', '(']) => {
                format!("{MARK}-{term}").into()
            }
            _ => argument,
        }
    };
    arguments.into_iter().map(mark).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_gets_back_the_quotes_that_the_shell_took() {
        for (argument, term) in [
            ("status:In Review", r#"status:"In Review""#),
            ("-project:Login rewrite", r#"-project:"Login rewrite""#),
            ("status:Todo,In Review", r#"status:"Todo","In Review""#),
            ("status:Todo", "status:Todo"),
            // Multi-term filter strings are left unquoted.
            ("team:ENG login fails", "team:ENG login fails"),
            (
                r#"team:ENG status:"In Review""#,
                r#"team:ENG status:"In Review""#,
            ),
            ("status:Todo assignee:me", "status:Todo assignee:me"),
        ] {
            assert_eq!(quote(argument), term);
        }
    }

    #[test]
    fn flags_and_terms_are_one_filter() {
        let flags = Flags {
            team: vec!["ENG".into()],
            status: vec!["In Review".into(), "say \"hi\"".into()],
            open: true,
            ..Flags::default()
        };
        let any = [
            Term("label:bug".into()),
            Term("or".into()),
            Term("login".into()),
        ];
        assert_eq!(
            filter(&any, &flags).unwrap(),
            r#"team:ENG status:"In Review","say \"hi\"" -category:completed,canceled (label:bug or login)"#
        );
        assert_eq!(
            filter(&any, &Flags::default()).unwrap(),
            "label:bug or login"
        );
        assert_eq!(filter(&[], &Flags::default()), None);
    }
}
