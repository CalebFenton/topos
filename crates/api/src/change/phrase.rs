//! What a change did, in words: for the trail of an issue in the browser and in `toposctl`.

use std::fmt;

use super::{Change, ObjectKind, Op};
use crate::IssueId;
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub enum Phrase {
    Said(String),
    /// Apart, so that two renames in a row can read as one.
    Renamed {
        from: String,
        to: String,
        /// The key of the merged issue that had the title.
        of: Option<String>,
    },
}

impl fmt::Display for Phrase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Said(words) => f.write_str(words),
            Self::Renamed { from, to, of } => {
                write!(f, "renamed from “{from}” to “{to}”")?;
                match of {
                    Some(of) => write!(f, " ({of})"),
                    None => Ok(()),
                }
            }
        }
    }
}

impl Phrase {
    /// Takes in `next`, which says what the same person did right after this. False when both have
    /// to be read.
    pub fn takes_in(&mut self, next: &Self) -> bool {
        match (&mut *self, next) {
            (
                Self::Renamed { from, to, of },
                Self::Renamed {
                    from: then,
                    to: last,
                    of: other,
                },
            ) if of == other && to == then && from != last => {
                to.clone_from(last);
                true
            }
            (Self::Said(words), Self::Said(then)) => words == then,
            _ => false,
        }
    }
}

/// History includes entries from issues merged into `issue`; those are tagged
/// with the merged issue's key.
pub fn phrases(issue: IssueId, change: &Change) -> Vec<Phrase> {
    let is_edit = !matches!(change.op, Op::Create | Op::Trash | Op::Restore);
    let is_other = change.object == ObjectKind::Issue && change.id != issue.0;
    let other = is_other.then(|| change.handle.as_deref().unwrap_or("another issue"));
    if let Some(other) = other
        && change.op == Op::Delete
    {
        return vec![Phrase::Said(format!("merged {other}"))];
    }
    let say = |words: String| {
        Phrase::Said(match other {
            Some(other) => format!("{words} ({other})"),
            None => words,
        })
    };
    if change.object != ObjectKind::Issue || !is_edit {
        return sentences(change).into_iter().map(say).collect();
    }
    let changed = change.changed.iter();
    let phrases = changed.flat_map(|(field, value)| {
        let (from, to) = (&value["from"], &value["to"]);
        if field == "title" {
            return vec![Phrase::Renamed {
                from: words(from),
                to: words(to),
                of: other.map(str::to_owned),
            }];
        }
        said(field, from, to).into_iter().map(say).collect()
    });
    phrases.collect()
}

fn sentences(change: &Change) -> Vec<String> {
    match (change.object, change.op) {
        (ObjectKind::Issue, Op::Create) => vec!["created issue".to_owned()],
        (ObjectKind::Issue, Op::Trash) => vec!["moved to trash".to_owned()],
        (ObjectKind::Issue, Op::Restore) => vec!["restored from trash".to_owned()],
        (ObjectKind::Link, Op::Create) => vec![format!("added link {}", side(change, "to", "url"))],
        (ObjectKind::Link, Op::Delete) => {
            vec![format!("removed link {}", side(change, "from", "url"))]
        }
        (ObjectKind::Link, Op::Update) => {
            let state = change.changed.get("pullRequest");
            state
                .map(|state| pulled(&state["from"], &state["to"]))
                .into_iter()
                .collect()
        }
        (ObjectKind::File, Op::Trash | Op::Delete) => {
            let name = file_name(change);
            vec![if change.changed.is_empty() {
                format!("permanently deleted file {name}")
            } else {
                format!("deleted file {name}")
            }]
        }
        (ObjectKind::File, Op::Restore) => {
            vec![format!("restored file {}", file_name(change))]
        }
        // A new comment is a card in the trail.
        (ObjectKind::Comment, Op::Update) if change.changed.contains_key("version") => {
            vec!["edited comment".to_owned()]
        }
        // Topos logs no fields of what it erases 30 days after somebody deleted it.
        (ObjectKind::Comment, Op::Delete) if change.changed.is_empty() => {
            vec!["permanently deleted comment".to_owned()]
        }
        (ObjectKind::Comment, Op::Trash | Op::Delete) => vec!["deleted comment".to_owned()],
        (ObjectKind::Comment, Op::Restore) => vec!["restored comment".to_owned()],
        _ => Vec::new(),
    }
}

/// A row from before files had a trash has the name in its fields.
fn file_name(change: &Change) -> String {
    let handle = change.handle.clone();
    handle.unwrap_or_else(|| side(change, "from", "name"))
}

fn pulled(from: &Value, to: &Value) -> String {
    let what = match (from.as_str(), to.as_str()) {
        (_, Some("merged")) => "merged",
        (_, Some("closed")) => "closed",
        (_, Some("draft")) => "marked as draft",
        (Some("draft"), Some("open")) => "marked ready for review",
        (Some(_), Some("open")) => "reopened",
        (_, state) => state.unwrap_or("unknown"),
    };
    format!("pull request {what}")
}

fn side(change: &Change, side: &str, field: &str) -> String {
    let value = change.changed.get(field).map(|value| &value[side]);
    words(value.unwrap_or(&Value::Null))
}

fn said(field: &str, from: &Value, to: &Value) -> Vec<String> {
    let (came, went) = match field {
        "labels" => ("added label", "removed label"),
        "blocks" => ("marked as blocking", "removed blocking"),
        "blockedBy" => ("marked as blocked by", "removed blocker"),
        "related" => ("linked related issue", "unlinked related issue"),
        "duplicatedBy" => ("marked duplicate", "removed duplicate"),
        _ => return phrase(field, from, to).into_iter().collect(),
    };
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let (from, to) = (list(from), list(to));
    let new = |some: &[Value], other: &[Value], how: &str| {
        let new: Vec<_> = some
            .iter()
            .filter(|one| !other.contains(one))
            .cloned()
            .collect();
        (!new.is_empty()).then(|| format!("{how} {}", words(&Value::Array(new))))
    };
    [new(&to, &from, came), new(&from, &to, went)]
        .into_iter()
        .flatten()
        .collect()
}

fn phrase(field: &str, from: &Value, to: &Value) -> Option<String> {
    let (old, new) = (words(from), words(to));
    Some(match field {
        // Derived from status or team, or internal rank numbers with no user-facing meaning.
        "category" | "startedAt" | "completedAt" | "canceledAt" | "key" | "rank" => return None,
        "descriptionVersion" => "updated description".to_owned(),
        "read" if to.is_null() => "cleared read mark".to_owned(),
        // Suppressed because the edit that invalidated the read mark is logged alongside it.
        "read" if to["current"] == false => return None,
        "read" => "marked read".to_owned(),
        "status" => format!("changed status from {old} to {new}"),
        "team" => format!("moved from team {old} to {new}"),
        "assignee" if to.is_null() => format!("unassigned {old}"),
        "assignee" => format!("assigned to {new}"),
        "priority" => format!("changed priority from {old} to {new}"),
        "duplicateOf" if to.is_null() => format!("removed duplicate of {old}"),
        "duplicateOf" => format!("marked as duplicate of {new}"),
        "parent" if to.is_null() => format!("removed parent {old}"),
        "parent" => format!("set parent to {new}"),
        field => {
            let field = spaced(field);
            match (from.is_null(), to.is_null()) {
                (_, true) => format!("cleared {field} ({old})"),
                (true, false) => format!("set {field} to {new}"),
                (false, false) => format!("changed {field} from {old} to {new}"),
            }
        }
    })
}

/// `dueDate` as `due date`.
fn spaced(field: &str) -> String {
    let mut spaced = String::with_capacity(field.len() + 2);
    for letter in field.chars() {
        if letter.is_ascii_uppercase() {
            spaced.push(' ');
        }
        spaced.push(letter.to_ascii_lowercase());
    }
    spaced
}

fn words(value: &Value) -> String {
    match value {
        Value::Null => "none".to_owned(),
        Value::String(text) => text.clone(),
        Value::Array(values) if values.is_empty() => "none".to_owned(),
        Value::Array(values) => values.iter().map(words).collect::<Vec<_>>().join(", "),
        Value::Bool(_) | Value::Number(_) | Value::Object(_) => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const ISSUE: &str = "0193a7c2-5b1e-7d3a-9f44-2b6c1e8a7f10";

    fn read(op: &str, changed: &Value) -> String {
        read_of(ISSUE, op, changed)
    }

    fn read_of(issue: &str, op: &str, changed: &Value) -> String {
        let change = json!({
            "seq": 1, "at": "2026-12-22T12:00:00Z", "op": op, "object": "issue",
            "actor": { "user": "ann", "agent": false, "client": "web" },
            "id": issue, "handle": "ENG-1", "issue": "ENG-1",
            "changed": changed,
        });
        let page = IssueId(ISSUE.parse().unwrap());
        joined(&phrases(page, &serde_json::from_value(change).unwrap()))
    }

    fn joined(phrases: &[Phrase]) -> String {
        let phrases: Vec<_> = phrases.iter().map(Phrase::to_string).collect();
        phrases.join(", ")
    }

    #[test]
    fn what_happened_to_a_merged_issue_names_it() {
        let read = |op, changed| read_of("0193a7c2-5b1e-7d3a-9f44-2b6c1e8a7f11", op, &changed);
        let title = json!({ "title": { "from": null, "to": "x" } });
        assert_eq!(read("create", title), "created issue (ENG-1)");
        let gone =
            json!({ "title": { "from": "x", "to": null }, "id": { "from": "0", "to": null } });
        assert_eq!(read("delete", gone), "merged ENG-1");
        let renamed = json!({ "title": { "from": "x", "to": "y" } });
        assert_eq!(read("update", renamed), "renamed from “x” to “y” (ENG-1)");
    }

    #[test]
    fn an_edit_and_a_removal_of_a_part_are_lines() {
        let read = |object: &str, op: &str, handle: Value, changed: Value| {
            let change = json!({
                "seq": 1, "at": "2026-12-22T12:00:00Z", "op": op, "object": object,
                "actor": { "user": "ann", "agent": true, "client": "claude" },
                "id": "0193a7c2-5b1e-7d3a-9f44-2b6c1e8a7f11", "handle": handle, "issue": "ENG-1",
                "changed": changed,
            });
            let page = IssueId(ISSUE.parse().unwrap());
            joined(&phrases(page, &serde_json::from_value(change).unwrap()))
        };
        let version = json!({ "version": { "from": 1, "to": 2 } });
        let moved = json!({ "issue": { "from": "ENG-2", "to": "ENG-1" } });
        let trashed = json!({ "trashedAt": { "from": null, "to": "2026-12-22T12:00:00Z" } });
        let none = || json!(null);
        assert_eq!(read("comment", "update", none(), version), "edited comment");
        assert_eq!(read("comment", "update", none(), moved), "");
        assert_eq!(
            read("comment", "trash", none(), trashed.clone()),
            "deleted comment"
        );
        assert_eq!(
            read("comment", "delete", none(), json!({})),
            "permanently deleted comment"
        );
        assert_eq!(
            read("file", "trash", json!("a.png"), trashed),
            "deleted file a.png"
        );
        let before_the_trash = json!({ "name": { "from": "a.png", "to": null } });
        assert_eq!(
            read("file", "delete", none(), before_the_trash),
            "deleted file a.png"
        );
    }

    #[test]
    fn a_mark_shows_when_a_person_sets_it() {
        let mark = |current| json!({ "user": "ann", "version": 1, "current": current });
        let set = json!({ "read": { "from": null, "to": mark(true) } });
        assert_eq!(read("update", &set), "marked read");
        let old = json!({ "read": { "from": mark(true), "to": mark(false) },
                          "title": { "from": "x", "to": "y" } });
        assert_eq!(read("update", &old), "renamed from “x” to “y”");
    }

    #[test]
    fn a_change_reads_as_a_sentence() {
        let done = json!({
            "status": { "from": "Todo", "to": "Done" },
            "category": { "from": "unstarted", "to": "completed" },
            "completedAt": { "from": null, "to": "2026-12-22T12:00:00Z" },
            "assignee": { "from": null, "to": "ben" },
        });
        assert_eq!(
            read("update", &done),
            "changed status from Todo to Done, assigned to ben"
        );
        let new = json!({ "title": { "from": null, "to": "x" } });
        assert_eq!(read("create", &new), "created issue");
    }

    #[test]
    fn a_list_says_what_came_and_what_went() {
        let labels = json!({ "labels": { "from": ["bug", "old"], "to": ["bug", "web", "ui"] } });
        assert_eq!(
            read("update", &labels),
            "added label web, ui, removed label old"
        );
        let first = json!({ "blockedBy": { "from": null, "to": ["OPS-7"] } });
        assert_eq!(read("update", &first), "marked as blocked by OPS-7");
    }

    #[test]
    fn a_field_that_nobody_wrote_words_for_still_shows() {
        let estimate = |from: Value, to: Value| {
            read("update", &json!({ "estimate": { "from": from, "to": to } }))
        };
        assert_eq!(estimate(json!(null), json!(3)), "set estimate to 3");
        assert_eq!(estimate(json!(3), json!(5)), "changed estimate from 3 to 5");
        assert_eq!(estimate(json!(5), json!(null)), "cleared estimate (5)");
    }
}
