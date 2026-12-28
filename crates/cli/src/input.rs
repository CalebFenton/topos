//! Parsers of flags and arguments. An error that starts with a small letter goes on from the
//! value: `--due "tomorrow" is not YYYY-MM-DD.`

use std::io::Read as _;

use clap::Args;
use jiff::civil::Date;
use serde_json::{Map, Value};
use topos_api::{Expect, Field, Markdown, Ref, TextEdit};

use crate::failure::Failure;

#[derive(Args)]
pub struct Expected {
    /// Only if this is so now, else exit 5; repeatable.
    #[arg(long, value_name = "FIELD=VALUE", value_parser = pair)]
    expect: Vec<(String, Value)>,
}

impl From<Expected> for Expect {
    fn from(expected: Expected) -> Self {
        Self(Map::from_iter(expected.expect))
    }
}

fn pair(text: &str) -> Result<(String, Value), String> {
    let (field, value) = text.split_once('=').ok_or("is not FIELD=VALUE")?;
    let value = match value {
        // The one field that has a value of this name.
        "none" if field != "priority" => Value::Null,
        value => serde_json::from_str(value).unwrap_or_else(|_| value.into()),
    };
    Ok((field.to_owned(), value))
}

#[derive(Clone, Debug)]
pub struct OrNone<T>(pub Option<T>);

pub fn or_none<T>(
    read: fn(&str) -> Result<T, String>,
) -> impl Fn(&str) -> Result<OrNone<T>, String> + Clone {
    move |text| {
        if text.eq_ignore_ascii_case("none") {
            return Ok(OrNone(None));
        }
        read(text).map(|value| OrNone(Some(value)))
    }
}

pub fn field<T>(option: Option<OrNone<T>>) -> Field<Option<T>> {
    Field(option.map(|OrNone(value)| value))
}

/// A name or an id. An empty one is an unset variable of the shell.
pub fn name(text: &str) -> Result<Ref, String> {
    match text.trim() {
        "" => Err("The value is empty.".to_owned()),
        text => Ok(text.into()),
    }
}

/// An issue's key, its id, or the address of its page.
pub fn issue(text: &str) -> Result<Ref, String> {
    let page = text.split(['?', '#']).next().unwrap_or_default();
    let mut parts = page.rsplit('/').filter(|_| text.contains("://"));
    let is_key = |text: &str| {
        let key = Ref::from(text).issue_key();
        key.is_some_and(|(team, _)| team.chars().all(|c| c.is_ascii_alphanumeric()))
    };
    let issue = parts.find(|part| is_key(part)).unwrap_or(text.trim());
    let is_issue = is_key(issue);
    let issue = Ref::from(issue);
    if is_issue || issue.id().is_some() {
        Ok(issue)
    } else {
        Err("is not an issue key such as ENG-12, or the issue's URL".to_owned())
    }
}

pub fn date(text: &str) -> Result<Date, String> {
    text.parse().map_err(|_| "is not YYYY-MM-DD".to_owned())
}

pub fn number<T: std::str::FromStr>(text: &str) -> Result<T, String> {
    text.parse().map_err(|_| "is not a whole number".to_owned())
}

/// One of the names of an enum.
pub fn word<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, String> {
    T::deserialize(Value::from(text.to_lowercase().replace(' ', "_"))).map_err(|error| {
        // serde: unknown variant `hi`, expected one of `urgent`, `high`
        let error = error.to_string();
        let names = error.split_once("expected ").map_or("", |(_, names)| names);
        format!("is not {}", names.replace('`', ""))
    })
}

pub fn some<T>(values: Vec<T>) -> Field<Vec<T>> {
    Field(Some(values).filter(|values| !values.is_empty()))
}

/// Text of an argument; `-` is stdin.
pub fn text(argument: &str) -> Result<String, String> {
    if argument == "-" {
        file("-")
    } else {
        Ok(argument.to_owned())
    }
}

/// Text of a file; `-` is stdin. An empty one is a pipe that failed.
pub fn file(path: &str) -> Result<String, String> {
    let mut text = String::new();
    let read = if path == "-" {
        std::io::stdin().read_to_string(&mut text).map(drop)
    } else {
        std::fs::read_to_string(path).map(|read| text = read)
    };
    read.map_err(|error| format!("cannot be read: {error}"))?;
    match (text.trim(), path) {
        ("", "-") => Err("stdin was empty".to_owned()),
        ("", _) => Err("is empty".to_owned()),
        _ => Ok(text),
    }
}

// Do not use a doc comment here: clap would overwrite the help of commands that flatten this.
#[derive(Args)]
pub struct Description {
    /// Markdown; "" clears it.
    // Markdown can start with `-` (list items).
    #[arg(
        short, long, short_alias = 'b', alias = "body", value_name = "TEXT",
        value_parser = text, allow_hyphen_values = true
    )]
    description: Option<String>,
    /// Markdown from a file; - reads stdin.
    #[arg(
        long, alias = "body-file", value_name = "FILE", value_parser = file,
        conflicts_with = "description"
    )]
    description_file: Option<String>,
}

impl Description {
    pub fn text(self) -> Option<String> {
        self.description.or(self.description_file)
    }
}

// Do not use a doc comment here: clap would overwrite the help of commands that flatten this.
#[derive(Args)]
pub struct Rewrite {
    #[command(flatten)]
    pub description: Description,
    /// The version that you read; needed to replace it all.
    #[arg(long, value_name = "N", value_parser = number::<i32>)]
    pub description_version: Option<i32>,
    /// Change one part of the description; repeatable.
    #[arg(
        long, alias = "description-edits", num_args = 2, value_names = ["OLD", "NEW"],
        allow_hyphen_values = true
    )]
    pub replace: Vec<String>,
}

pub fn markdown(text: Option<String>) -> Field<Option<Markdown>> {
    Field(text.map(|text| Some(Markdown(text)).filter(|text| !text.0.is_empty())))
}

pub fn edits(replace: Vec<String>) -> Field<Vec<TextEdit>> {
    let mut texts = replace.into_iter();
    let mut edits = Vec::new();
    while let (Some(old), Some(new)) = (texts.next(), texts.next()) {
        edits.push(TextEdit { old, new });
    }
    some(edits)
}

pub fn json(argument: &str) -> Result<Value, String> {
    let argument = if argument.trim_start().starts_with(['[', '{']) {
        argument.to_owned()
    } else {
        file(argument)?
    };
    serde_json::from_str(&argument).map_err(|error| format!("is not JSON: {error}"))
}

/// Refuses an update that only says what it expects: it would look done.
pub fn changes(patch: &impl serde::Serialize, such_as: &str) -> Result<(), Failure> {
    let patch = serde_json::json!(patch);
    let mut names = patch.as_object().into_iter().flat_map(Map::keys);
    if names.any(|name| !matches!(name.as_str(), "expect" | "descriptionVersion")) {
        return Ok(());
    }
    let why = format!("Nothing to change. Give a flag such as {such_as}.");
    Err(Failure::usage(why))
}

// Do not use a doc comment here: clap would overwrite the help of commands that flatten this.
#[derive(Args)]
pub struct Confirm {
    /// Needed, because nothing brings it back.
    #[arg(short, long)]
    pub yes: bool,
}

impl Confirm {
    /// A dry run needs no `--yes`.
    pub fn check(&self, dry_run: bool, what: impl std::fmt::Display) -> Result<(), Failure> {
        if self.yes || dry_run {
            return Ok(());
        }
        Err(Failure::usage(format!(
            "{what} Nothing brings it back. Pass --yes only if you were asked to do this."
        )))
    }
}

#[cfg(test)]
mod tests {
    use topos_api::Priority;

    use super::*;

    #[test]
    fn an_issue_is_a_key_an_id_or_its_page() {
        let id = "0193a7c2-9d14-7c55-8e21-4f0b6a7c8d9e";
        for (text, wanted) in [
            ("ENG-12", "ENG-12"),
            (" eng-12 ", "eng-12"),
            (id, id),
            ("https://topos.test/acme/ENG-12", "ENG-12"),
            ("http://h:7310/acme/issue/ENG-12/?tab=1#c", "ENG-12"),
        ] {
            assert_eq!(issue(text).unwrap().as_str(), wanted, "{text}");
        }
        for text in [
            "",
            "foo",
            "12",
            "https://topos.test/acme",
            "https://h/a?x=ENG-1",
        ] {
            assert!(issue(text).is_err(), "{text}");
        }
    }

    #[test]
    fn a_wrong_word_gets_the_right_ones() {
        let wrong = word::<Priority>("hi").unwrap_err();
        assert_eq!(wrong, "is not one of urgent, high, medium, low, none");
        assert_eq!(word::<Priority>("High"), Ok(Priority::High));
    }

    #[test]
    fn an_expected_none_is_null_and_not_a_word() {
        assert_eq!(pair("assignee=none").unwrap().1, Value::Null);
        assert_eq!(pair("priority=none").unwrap().1, "none");
        assert_eq!(pair("estimate=3").unwrap().1, 3);
        assert_eq!(pair("status=In Review").unwrap().1, "In Review");
    }
}
