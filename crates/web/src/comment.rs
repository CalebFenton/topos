use dioxus::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Map, json};
use topos_api::{
    ClientError, Comment, CommentBody, CommentId, CommentPatch, Expect, IssueId, NewComment,
    ProblemType, Ref, Role,
};

use crate::call::{Calls, Failure, use_calls};
use crate::details::Details;
use crate::earlier::{Earlier, EarlierButton, Texts};
use crate::editor::{Editor, NotSaved, Sent, Text};
use crate::fields::PAGE;
use crate::markdown::{Markdown, toggled};
use crate::platform;
use crate::session::Workspace;
use crate::text_box::{Draft, TextBox, use_draft};
use crate::written::{When, Who};

pub fn element(comment: CommentId) -> String {
    format!("comment-{comment}")
}

/// The comment that `element` is the ID of.
pub fn of_element(element: &str) -> Option<CommentId> {
    let id = element.strip_prefix("comment-")?;
    Some(CommentId(id.parse().ok()?))
}

/// `is_new` highlights a comment that has an unread notification, or that the address names.
#[component]
pub fn CommentItem(issue: IssueId, comment: Comment, details: Details, is_new: bool) -> Element {
    let workspace: Workspace = use_context();
    let calls = use_calls();
    let id = comment.id;
    let draft: Draft<Text> = use_draft(|| format!("comment:{id}"));
    let mut writing = use_signal(|| false);
    let mut older = use_signal(|| false);
    let send = use_callback(move |text: Text| -> Sent {
        Box::pin(save(workspace, calls, id, details, text))
    });
    let replica = workspace.replica.read();
    let me = replica
        .names()
        .me
        .and_then(|me| replica.names().user_of(me));
    let is_mine = me.is_some_and(|me| comment.created_by.user.as_ref() == Some(&me.username));
    let is_admin = me.is_some_and(|me| me.role == Role::Admin);
    let version = comment.version;
    let onagain = use_callback(move |markdown: String| {
        draft.set(Text { markdown, version });
        older.set(false);
        writing.set(true);
    });
    // No question first: the trail offers to put it back for 30 days.
    let ondelete = move |()| {
        let named = Ref::from(id.to_string());
        workspace.change_then(Some(issue), Comment::delete(&named), move |()| {
            workspace.say("Comment moved to trash.".to_owned());
        });
    };
    // Shows the tick until the answer to it comes.
    let mut ticked = use_signal(|| None::<String>);
    let body = comment.body.clone();
    let ontoggle = use_callback(move |nth: usize| {
        let Some(markdown) = toggled(&body, nth) else {
            return;
        };
        ticked.set(Some(markdown.clone()));
        spawn(async move {
            match send.call(Text { markdown, version }).await {
                Ok(()) => {}
                Err(NotSaved::Overtaken) => {
                    calls.fail("Could not save: comment was updated by someone else.".to_owned());
                }
                Err(NotSaved::Refused(why)) => calls.fail(format!("Could not save: {why}")),
            }
            ticked.set(None);
        });
    });
    rsx! {
        li { id: element(id), class: if is_new { "comment new" } else { "comment" },
            CommentHeader {
                comment: comment.clone(),
                is_mine,
                is_admin,
                writing,
                older,
                has_draft: draft.is_some(),
                ondelete: move |()| ondelete(()),
            }
            if writing() {
                Editor {
                    label: "Edit comment",
                    saved: Text { markdown: comment.body, version },
                    by: Some((comment.edited_by.unwrap_or(comment.created_by), comment.updated_at)),
                    draft,
                    calls,
                    send,
                    onclose: move |()| {
                        writing.set(false);
                        platform::focus(PAGE);
                    },
                }
            } else {
                Markdown {
                    text: ticked().unwrap_or(comment.body),
                    ontoggle: (is_mine && !calls.busy()).then_some(ontoggle),
                }
                Failure { calls }
                if older() {
                    Earlier {
                        of: Texts::Comment(id),
                        edition: (version, 0),
                        older,
                        onagain: is_mine.then_some(onagain),
                    }
                }
            }
        }
    }
}

#[component]
fn CommentHeader(
    comment: Comment,
    is_mine: bool,
    is_admin: bool,
    writing: Signal<bool>,
    older: Signal<bool>,
    has_draft: bool,
    ondelete: EventHandler,
) -> Element {
    let mut writing = writing;
    let version = comment.version;
    rsx! {
        header {
            Who { actor: comment.created_by }
            When { at: comment.created_at }
            if version > 1 {
                span { class: "quiet",
                    "edited "
                    if let Some(actor) = comment.edited_by {
                        "by "
                        Who { actor }
                        " "
                    }
                    When { at: comment.updated_at }
                }
            }
            span { class: "tools",
                if version > 1 && !writing() {
                    EarlierButton { older }
                }
                if is_mine && !writing() {
                    button {
                        class: "quiet",
                        "aria-label": "Edit comment",
                        onclick: move |_| writing.set(true),
                        if has_draft {
                            "Resume draft"
                        } else {
                            "Edit"
                        }
                    }
                }
                if is_mine || is_admin {
                    button {
                        class: "quiet",
                        "aria-label": "Delete comment",
                        onclick: move |_| ondelete.call(()),
                        "Delete"
                    }
                }
            }
        }
    }
}

async fn save(
    workspace: Workspace,
    calls: Calls,
    comment: CommentId,
    details: Details,
    text: Text,
) -> Result<(), NotSaved> {
    let body = CommentBody::try_from(text.markdown).map_err(NotSaved::Refused)?;
    let expected = Map::from_iter([("version".to_owned(), json!(text.version))]);
    let patch = CommentPatch {
        body: Some(body).into(),
        expect: Expect(expected),
    };
    let named = Ref::from(comment.to_string());
    match calls.ask(Comment::update(&named, &patch)).await {
        Ok(saved) => {
            details.take_comment(saved);
            Ok(())
        }
        Err(ClientError::Refused(problem)) if problem.r#type == ProblemType::ValueChanged => {
            if let Ok(newer) = workspace.read(Comment::get(&named)).await {
                details.take_comment(newer);
            }
            Err(NotSaved::Overtaken)
        }
        Err(error) => Err(NotSaved::Refused(error.to_string())),
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Writing {
    /// Reused as `Idempotency-Key` so retrying after a lost response does not
    /// duplicate the comment.
    id: CommentId,
    markdown: String,
}

pub const NEW_COMMENT: &str = "new-comment";

#[component]
pub fn CommentBox(issue: IssueId, details: Details) -> Element {
    let calls = use_calls();
    let draft: Draft<Writing> = use_draft(|| format!("new-comment:{issue}"));
    // Incrementing `sent` changes the section key to remount `TextBox` empty.
    let mut sent = use_signal(|| 0);
    let mut has_focus = use_signal(|| false);
    let markdown = draft.get().map_or_default(|draft| draft.markdown);
    use_effect(move || {
        if has_focus() {
            platform::reveal(NEW_COMMENT);
        }
    });
    let is_open = has_focus() || !markdown.trim().is_empty();
    let send = move || async move {
        let Some(writing) = draft.get() else { return };
        if calls.busy() {
            return;
        }
        let body = match CommentBody::try_from(writing.markdown) {
            Ok(body) => body,
            Err(why) => return calls.fail(why),
        };
        let new = NewComment {
            id: Some(writing.id).into(),
            body,
        };
        let call = Comment::create(&issue.to_string().into(), &new).key(writing.id.to_string());
        match calls.ask(call).await {
            Ok(comment) => {
                details.take_comment(comment);
                draft.clear();
                sent += 1;
                platform::focus(PAGE);
            }
            Err(ClientError::Refused(problem))
                if problem.r#type == ProblemType::IdempotencyKeyReused =>
            {
                let why = "Comment was already posted without your latest edits. Edit the \
                           posted comment and discard this draft.";
                calls.fail(why.to_owned());
            }
            Err(error) => calls.fail(format!("Could not post comment: {error}")),
        }
    };
    rsx! {
        for text in [markdown] {
            section {
                key: "{sent}",
                id: NEW_COMMENT,
                class: if is_open { "comment-box" } else { "comment-box collapsed" },
                "aria-label": "New comment",
                onfocusin: move |_| {
                    // Not again for a press on a button of the box: a scroll then takes the button
                    // from under the pointer, and the click is lost.
                    if !*has_focus.peek() {
                        has_focus.set(true);
                    }
                },
                onfocusout: move |event| {
                    // The person comes back to the box from another window or from the file dialog.
                    if platform::has_focus() && !platform::stays_in(&event.data(), ".comment-box") {
                        has_focus.set(false);
                    }
                },
                TextBox {
                    label: "New comment",
                    placeholder: "Add a comment…",
                    text,
                    save: "Comment",
                    calls,
                    oninput: move |markdown| {
                        let id = draft.get().map_or_else(CommentId::new, |draft| draft.id);
                        draft.set(Writing { id, markdown });
                    },
                    onsave: move |()| send(),
                    onleave: move |()| platform::focus(PAGE),
                    if draft.is_some() {
                        button {
                            r#type: "button",
                            class: "quiet",
                            onclick: move |_| {
                                draft.clear();
                                calls.dismiss();
                                has_focus.set(false);
                                sent += 1;
                            },
                            "Discard"
                        }
                    }
                }
            }
        }
    }
}
