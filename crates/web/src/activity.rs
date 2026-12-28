use dioxus::prelude::*;
use jiff::{Timestamp, ToSpan as _};
use topos_api::{
    Actor, Change, Comment, CommentId, File, FileId, IssueId, ObjectKind, Op, Phrase, Ref, phrases,
};

use crate::comment::{CommentBox, CommentItem, element};
use crate::format::{When, Who};
use crate::issue_details::Details;
use crate::markdown::Markdown;
use crate::platform;
use crate::preferences::{Preferences, Switch};
use crate::route::Anchor;
use crate::session::Workspace;

#[derive(Clone, Debug, PartialEq)]
enum Entry {
    Comment(Comment),
    Changed(Changed),
}

#[derive(Clone, Debug, PartialEq)]
struct Changed {
    /// Of the first change in the line.
    seq: i64,
    actor: Actor,
    at: Timestamp,
    parts: Vec<Part>,
}

#[derive(Clone, Debug, PartialEq)]
struct Part {
    phrase: Phrase,
    /// What this change moved to the trash, while it is there.
    gone: Option<Gone>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Gone {
    Comment(CommentId),
    File(FileId),
}

impl Gone {
    fn by(change: &Change, history: &[Change]) -> Option<Self> {
        let is_end = |op| matches!(op, Op::Trash | Op::Restore | Op::Delete);
        let mut later = history.iter().rev();
        let last = later.find(|later| later.id == change.id && is_end(later.op))?;
        if change.op != Op::Trash || last.seq != change.seq {
            return None;
        }
        match change.object {
            ObjectKind::Comment => Some(Self::Comment(CommentId(change.id))),
            ObjectKind::File => Some(Self::File(FileId(change.id))),
            _ => None,
        }
    }
}

const TOGETHER: i64 = 10;

/// Leaves out what the last part says already: a person who types saves many times.
fn extend(line: &mut Vec<Part>, parts: impl IntoIterator<Item = Part>) {
    for part in parts {
        let told = line
            .last_mut()
            .filter(|last| last.gone.is_none() && part.gone.is_none())
            .is_some_and(|last| last.phrase.takes_in(&part.phrase));
        if !told {
            line.push(part);
        }
    }
}

/// Requires `comments` and `history` sorted oldest-first.
fn entries(issue: IssueId, comments: &[Comment], history: &[Change]) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    let mut comments = comments.iter().peekable();
    for change in history {
        while let Some(comment) = comments.next_if(|comment| comment.created_at < change.at) {
            entries.push(Entry::Comment(comment.clone()));
        }
        let phrases = phrases(issue, change);
        if phrases.is_empty() {
            continue;
        }
        let gone = Gone::by(change, history);
        let parts = phrases.into_iter().map(|phrase| Part { phrase, gone });
        match entries.last_mut() {
            Some(Entry::Changed(last))
                if last.actor == change.actor && change.at < last.at + TOGETHER.minutes() =>
            {
                last.at = change.at;
                extend(&mut last.parts, parts);
            }
            _ => entries.push(Entry::Changed(Changed {
                seq: change.seq,
                actor: change.actor.clone(),
                at: change.at,
                parts: parts.collect(),
            })),
        }
    }
    entries.extend(comments.cloned().map(Entry::Comment));
    entries
}

/// Scrolls to the comment that the address names once it is loaded, or else to the first of `waited`.
/// Does so once for each address, so that later changes do not take the reader away.
fn use_place(details: Details, waited: ReadSignal<Vec<CommentId>>, comment: ReadSignal<Anchor>) {
    let mut shown = use_signal(|| None::<Anchor>);
    use_effect(move || {
        let (named, waited) = (comment(), waited.read());
        let there = |id: &&CommentId| {
            let comments = details.comments.read();
            comments.iter().any(|comment| comment.id == **id)
        };
        if let Some(first) = named.0.iter().chain(&*waited).find(there)
            && shown.replace(Some(named)) != Some(named)
        {
            let element = element(*first);
            if named.0 == Some(*first) {
                platform::scroll_to(&element);
            } else {
                platform::read_from(&element);
            }
        }
    });
}

/// `waited` are the comments that nobody read yet, oldest first.
#[component]
pub fn Activity(
    issue: IssueId,
    details: Details,
    waited: ReadSignal<Vec<CommentId>>,
    comment: ReadSignal<Anchor>,
) -> Element {
    let preferences: Signal<Preferences> = use_context();
    let entries = use_memo(move || {
        let preferences = preferences.read();
        let history = details.history.read();
        let history = if preferences.is_on(Switch::CommentsOnly) {
            &[]
        } else {
            history.as_slice()
        };
        let mut entries = entries(issue, &details.comments.read(), history);
        if preferences.is_on(Switch::NewestFirst) {
            entries.reverse();
        }
        entries
    });
    use_place(details, waited, comment);
    let named = comment();
    let newest_first = preferences.read().is_on(Switch::NewestFirst);
    let count = details.comments.read().len();
    let title = match count {
        0 => "Activity".to_owned(),
        1 => "1 comment".to_owned(),
        n => format!("{n} comments"),
    };
    rsx! {
        section { class: "trail", "aria-label": "Activity",
            h2 { "{title}" }
            // The description says why the text is not here; without one there is nobody else to.
            if details.text.read().is_some() && let Some(why) = details.refused.read().as_ref() {
                p { class: "failure", role: "alert", "Could not load activity: {why}" }
            }
            if newest_first {
                CommentBox { issue, details }
            }
            ol {
                for entry in entries() {
                    match entry {
                        Entry::Comment(comment) => rsx! {
                            CommentItem {
                                key: "{comment.id}",
                                issue,
                                is_new: named == Anchor(Some(comment.id)) || waited.read().contains(&comment.id),
                                comment,
                            }
                        },
                        Entry::Changed(line) => rsx! {
                            li { key: "{line.seq}", class: "changed",
                                Who { actor: line.actor }
                                " "
                                {line.parts.iter().map(|part| part.phrase.to_string()).collect::<Vec<_>>().join("; ")}
                                " "
                                When { at: line.at }
                                for part in line.parts {
                                    if let Some(gone) = part.gone {
                                        TrashedPart { key: "{gone:?}", issue, what: part.phrase.to_string(), gone }
                                    }
                                }
                            }
                        },
                    }
                }
            }
            if !newest_first {
                CommentBox { issue, details }
            }
        }
    }
}

/// `what` tells apart two things that one line names.
#[component]
fn TrashedPart(issue: IssueId, what: String, gone: Gone) -> Element {
    let workspace: Workspace = use_context();
    let mut open = use_signal(|| false);
    let text = use_resource(move || {
        let asked = match gone {
            Gone::Comment(id) if open() => Some(Comment::get(&id.to_string().into())),
            _ => None,
        };
        async move {
            let read = workspace.read(asked?).await;
            Some(
                read.map(|comment| comment.body)
                    .map_err(|error| format!("Could not load the comment: {error}")),
            )
        }
    });
    let put_back = move |_| match gone {
        Gone::Comment(id) => {
            workspace.change(Some(issue), Comment::restore(&Ref::from(id.to_string())));
        }
        Gone::File(id) => {
            workspace.change(Some(issue), File::restore(&Ref::from(id.to_string())));
        }
    };
    let text = text.read().clone().flatten();
    rsx! {
        div { class: "gone", role: "group", "aria-label": "{what}",
            if let Gone::Comment(_) = gone {
                button {
                    class: "quiet",
                    "aria-expanded": open(),
                    onclick: move |_| open.toggle(),
                    if open() { "Hide comment" } else { "Show comment" }
                }
            }
            button { class: "quiet", onclick: put_back, "Restore" }
            match text {
                None => rsx! {},
                Some(Err(why)) => rsx! {
                    p { class: "failure", "{why}" }
                },
                Some(Ok(text)) => rsx! {
                    Markdown { text }
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn change(at: &str, user: &str, field: &str) -> Change {
        let change = json!({
            "seq": 1, "at": format!("2026-12-22T{at}:00Z"), "op": "update", "object": "issue",
            "actor": { "user": user, "agent": false, "client": "web" },
            "id": "0193a7c2-5b1e-7d3a-9f44-2b6c1e8a7f10", "handle": "ENG-1", "issue": "ENG-1",
            "changed": { field: { "from": 1, "to": 2 } },
        });
        serde_json::from_value(change).unwrap()
    }

    fn comment(at: &str) -> Comment {
        let comment = json!({
            "id": "0193a7c2-5b1e-7d3a-9f44-2b6c1e8a7f10", "issue": "ENG-1", "body": "x",
            "version": 1, "createdBy": { "user": "ann", "agent": false, "client": "web" },
            "createdAt": format!("2026-12-22T{at}:00Z"),
            "updatedAt": format!("2026-12-22T{at}:00Z"),
            "mentions": [], "editedBy": null, "trashedAt": null,
        });
        serde_json::from_value(comment).unwrap()
    }

    #[test]
    fn changes_of_one_writer_are_one_line_until_a_comment_or_a_pause() {
        let history = [
            change("10:00", "ann", "a"),
            change("10:05", "ann", "b"),
            change("10:06", "ben", "c"),
            change("10:08", "ben", "d"),
            change("10:30", "ben", "e"),
        ];
        let comments = [comment("10:07"), comment("11:00")];
        let entries = entries(IssueId(history[0].id), &comments, &history);
        let shape: Vec<_> = entries
            .iter()
            .map(|entry| match entry {
                Entry::Comment(_) => 0,
                Entry::Changed(line) => line.parts.len(),
            })
            .collect();
        assert_eq!(shape, [2, 1, 0, 1, 1, 0]);
    }

    #[test]
    fn a_line_says_once_what_was_done_in_steps() {
        let renamed = |at: &str, from: &str, to: &str| {
            let mut change = change(at, "ann", "title");
            change.changed["title"] = json!({ "from": from, "to": to });
            change
        };
        let history = [
            change("10:00", "ann", "descriptionVersion"),
            change("10:01", "ann", "descriptionVersion"),
            renamed("10:02", "a", "b"),
            renamed("10:03", "b", "c"),
            renamed("10:04", "c", "a"),
            change("10:05", "ann", "descriptionVersion"),
            change("10:30", "ann", "descriptionVersion"),
        ];
        let entries = entries(IssueId(history[0].id), &[], &history);
        let lines: Vec<_> = entries
            .iter()
            .map(|entry| match entry {
                Entry::Comment(_) => panic!("{entry:?}"),
                Entry::Changed(line) => {
                    let parts = line.parts.iter().map(|part| part.phrase.to_string());
                    parts.collect::<Vec<_>>().join("; ")
                }
            })
            .collect();
        let first = "updated description; renamed from “a” to “c”; \
                     renamed from “c” to “a”; updated description";
        assert_eq!(lines, [first, "updated description"]);
    }

    #[test]
    fn only_what_is_in_the_trash_now_can_be_put_back() {
        let part = |seq: i64, op: &str, object: &str, id: u8| {
            let change = json!({
                "seq": seq, "at": "2026-12-22T10:00:00Z", "op": op, "object": object,
                "actor": { "user": "ann", "agent": true, "client": "claude" },
                "id": format!("0193a7c2-5b1e-7d3a-9f44-2b6c1e8a7f{id:02}"),
                "handle": "a.png", "issue": "ENG-1",
                "changed": { "trashedAt": { "from": 1, "to": 2 } },
            });
            serde_json::from_value::<Change>(change).unwrap()
        };
        let history = [
            part(1, "trash", "comment", 1),
            part(2, "restore", "comment", 1),
            part(3, "trash", "comment", 1),
            part(4, "trash", "file", 2),
            part(5, "restore", "file", 2),
            part(6, "trash", "file", 3),
        ];
        let entries = entries(IssueId(CommentId::new().0), &[], &history);
        let [Entry::Changed(line)] = &entries[..] else {
            panic!("{entries:?}");
        };
        let gone: Vec<_> = line.parts.iter().map(|part| part.gone).collect();
        let there = [
            None,
            None,
            Some(Gone::Comment(CommentId(history[2].id))),
            None,
            None,
            Some(Gone::File(FileId(history[5].id))),
        ];
        assert_eq!(gone, there);
    }
}
