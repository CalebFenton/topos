use strum::VariantArray as _;

use super::Filter;
use super::parse::FIELDS;
use crate::problem::name_of;
use crate::{Category, Names, Priority};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    /// Inserted token, such as `status:` or `"In Review"`.
    pub word: String,
    /// Full filter string with `word` applied.
    pub text: String,
}

#[derive(Clone, Copy, Default)]
struct Last {
    start: usize,
    colon: Option<usize>,
    value: usize,
}

impl Filter {
    /// Completes the trailing field name or value, prefix matches first. Returns empty if exact.
    pub fn complete(text: &str, names: &Names) -> Vec<Completion> {
        let last = last_word(text);
        let (from, choices) = if let Some(colon) = last.colon {
            (last.value, values(&text[last.start..colon], names))
        } else {
            let word = text[last.start..].to_lowercase();
            let fields = FIELDS.iter().filter(|field| field.starts_with(&word));
            (
                last.start,
                fields.map(|field| format!("{field}:")).collect(),
            )
        };
        let written = text[from..].trim_matches('"').to_lowercase();
        let mut found: Vec<_> = choices
            .into_iter()
            .filter(|choice| choice.to_lowercase().contains(&written))
            .collect();
        if found.iter().any(|choice| choice.to_lowercase() == written) {
            return Vec::new();
        }
        found.sort_by_key(|choice| !choice.to_lowercase().starts_with(&written));
        let whole = found.into_iter().map(|choice| {
            let word = match last.colon {
                Some(_) => quoted(choice),
                None => choice,
            };
            let text = format!("{}{word}", &text[..from]);
            Completion { word, text }
        });
        whole.collect()
    }
}

fn last_word(text: &str) -> Last {
    let mut last = Last::default();
    let mut in_quotes = false;
    let mut before = ' ';
    for (at, c) in text.char_indices() {
        let next = at + c.len_utf8();
        match c {
            '"' if before != '\\' => in_quotes = !in_quotes,
            _ if in_quotes => {}
            c if c.is_whitespace() || c == '(' => {
                last = Last {
                    start: next,
                    colon: None,
                    value: next,
                };
            }
            '-' if at == last.start => last.start = next,
            ':' if last.colon.is_none() => {
                last.colon = Some(at);
                last.value = next;
            }
            ',' if last.colon.is_some() => last.value = next,
            _ => {}
        }
        before = c;
    }
    last
}

fn values(field: &str, names: &Names) -> Vec<String> {
    let people = || {
        let active = names.users.iter().filter(|user| user.active);
        active.map(|user| user.username.clone())
    };
    let words = |words: &[&str]| -> Vec<String> {
        let words = words.iter();
        words.map(|&word| word.to_owned()).collect()
    };
    match field.to_lowercase().as_str() {
        "team" => names.teams.iter().map(|team| team.key.clone()).collect(),
        "status" => {
            let statuses = names.teams.iter().flat_map(|team| &team.statuses);
            let mut found: Vec<String> = Vec::new();
            for status in statuses {
                if !found.contains(&status.name) {
                    found.push(status.name.clone());
                }
            }
            found
        }
        "category" => Category::VARIANTS.iter().map(name_of).collect(),
        "priority" => Priority::VARIANTS.iter().map(name_of).collect(),
        "assignee" => words(&["me", "none"]).into_iter().chain(people()).collect(),
        "creator" => words(&["me"]).into_iter().chain(people()).collect(),
        "label" => {
            let labels = names.labels.iter().map(|label| label.name.clone());
            words(&["none"]).into_iter().chain(labels).collect()
        }
        "project" => {
            let projects = names.projects.iter().map(|project| project.name.clone());
            words(&["none"]).into_iter().chain(projects).collect()
        }
        "milestone" => {
            let all = names.projects.iter().flat_map(|one| &one.milestones);
            let mut found = words(&["none"]);
            for milestone in all {
                if !found.contains(&milestone.name) {
                    found.push(milestone.name.clone());
                }
            }
            found
        }
        "cycle" => words(&["active", "next", "none"]),
        "read" | "blocked" | "blocking" => words(&["yes", "no"]),
        "by" => words(&["agent", "person"]),
        "parent" | "link" | "estimate" => words(&["none"]),
        "due" => words(&["today", "<today", "<=+7d", "none"]),
        "created" | "updated" | "completed" | "closed" => words(&["today", ">-7d", "<-30d"]),
        _ => Vec::new(),
    }
}

/// Wraps `value` in filter quotes if it contains syntax characters.
pub fn quoted(value: String) -> String {
    if value.contains(|c: char| c.is_whitespace() || ",:\"()".contains(c)) {
        format!("\"{}\"", value.replace('"', "\\\""))
    } else {
        value
    }
}
