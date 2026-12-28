use dioxus::prelude::*;
use serde::{Deserialize, Serialize};
use topos_api::replica::RequestError;
use topos_api::{Comment, CommentBody, CommentId, IssueId, NewComment, ProblemType, Ref, Role};

use crate::api::use_form_request;
use crate::conflict::Conflict;
use crate::draft::{Draft, use_draft};
use crate::format::{When, Who};
use crate::issue_details::Details;
use crate::markdown::{Markdown, toggled};
use crate::platform;
use crate::saved_text::{SavedText, Status, Text, take, use_saved_text};
use crate::session::Workspace;
use crate::shell::PAGE;
use crate::text_box::TextBox;
use crate::text_of::TextOf;
use crate::version_history::{HistoryButton, VersionHistory};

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
pub fn CommentItem(issue: IssueId, comment: Comment, is_new: bool) -> Element {
    let workspace: Workspace = use_context();
    let id = comment.id;
    let saved = Text::from(comment.clone());
    let here = use_signal(|| Some(saved.clone()));
    let text = use_saved_text(TextOf::Comment(id), saved.clone(), here);
    use_effect(use_reactive!(|saved| take(here, saved)));
    let mut writing = use_signal(|| false);
    let mut older = use_signal(|| false);
    let (is_mine, is_admin) = {
        let replica = workspace.replica.read();
        let names = replica.names();
        let me = names.me.and_then(|me| names.user_of(me));
        (
            me.is_some_and(|me| comment.created_by.user.as_ref() == Some(&me.username)),
            me.is_some_and(|me| me.role == Role::Admin),
        )
    };
    let write = use_callback(move |()| {
        text.open(true);
        writing.set(true);
    });
    let version = comment.version;
    let onagain = use_callback(move |markdown: String| {
        text.write(markdown);
        older.set(false);
        write.call(());
    });
    // No question first: the activity offers to put it back for 30 days.
    let ondelete = move |()| {
        let named = Ref::from(id.to_string());
        workspace.change_then(Some(issue), Comment::delete(&named), move |()| {
            workspace.say("Comment moved to trash.".to_owned());
        });
    };
    let status = text.status();
    let is_draft = status.is_draft();
    // A box that is ticked is saved at once, and would take the place of a draft.
    let ontoggle = use_callback(move |nth: usize| {
        if let Some(markdown) = toggled(&text.peek(), nth) {
            text.save(markdown);
        }
    });
    rsx! {
        li { id: element(id), class: if is_new { "comment new" } else { "comment" },
            CommentHeader {
                comment: comment.clone(),
                is_mine,
                is_admin,
                is_writing: writing(),
                older,
                is_draft,
                onwrite: write,
                ondelete: move |()| ondelete(()),
            }
            if writing() {
                CommentEditor {
                    comment,
                    text,
                    onclose: move |()| {
                        text.open(false);
                        writing.set(false);
                        platform::focus(PAGE);
                    },
                }
            } else {
                Markdown { text: text.shown(), ontoggle: (is_mine && !is_draft).then_some(ontoggle) }
                NotSaved { status }
                if older() {
                    VersionHistory {
                        of: TextOf::Comment(id),
                        edition: (version, 0),
                        older,
                        onagain: is_mine.then_some(onagain),
                    }
                }
            }
        }
    }
}

/// Why the text on the page is not the one that the person wrote last.
#[component]
fn NotSaved(status: Status) -> Element {
    match status {
        Status::Refused(why) => rsx! {
            p { class: "failure", role: "alert", "Could not save: {why}" }
        },
        Status::Conflict(_) => rsx! {
            p { class: "failure", role: "alert", "Could not save: comment was updated by someone else." }
        },
        Status::Offline => rsx! {
            p { class: "save-state quiet", role: "status", {status.words()} }
        },
        Status::Clean | Status::Dirty | Status::Saving | Status::Saved => rsx! {},
    }
}

/// Saves when the person asks for it. A box that is left keeps the draft.
#[component]
fn CommentEditor(comment: Comment, text: SavedText, onclose: EventHandler) -> Element {
    let form = use_form_request();
    let status = text.status();
    use_effect(move || {
        if text.status() == Status::Saved {
            onclose.call(());
        }
    });
    let discard = move || {
        text.discard();
        onclose.call(());
    };
    let is_conflict = matches!(status, Status::Conflict(_));
    let is_saving = matches!(status, Status::Saving | Status::Offline);
    let onsave = move |()| match text.status() {
        Status::Clean | Status::Saved => onclose.call(()),
        Status::Conflict(_) => {
            let why = "Updated by someone else. Choose which version to keep above.";
            form.fail(why.to_owned());
        }
        Status::Dirty | Status::Refused(_) => text.flush(),
        Status::Saving | Status::Offline => {}
    };
    rsx! {
        if let Status::Conflict(saved) = &status {
            Conflict {
                mine: text.mine(),
                saved: saved.clone(),
                by: (comment.version == saved.version)
                    .then(|| (comment.edited_by.unwrap_or(comment.created_by), comment.updated_at)),
                onreplace: move |()| text.replace(),
                ondiscard: move |()| discard(),
            }
        }
        TextBox {
            label: "Edit comment",
            text: text.peek(),
            save: "Save",
            form,
            is_saving,
            focus: true,
            oninput: move |markdown| text.write(markdown),
            onsave,
            onleave: onclose,
            if status.is_draft() && !is_conflict {
                button { r#type: "button", class: "quiet", onclick: move |_| discard(), "Discard" }
            }
        }
        if !is_conflict {
            NotSaved { status }
        }
    }
}

#[component]
fn CommentHeader(
    comment: Comment,
    is_mine: bool,
    is_admin: bool,
    is_writing: bool,
    older: Signal<bool>,
    is_draft: bool,
    onwrite: EventHandler,
    ondelete: EventHandler,
) -> Element {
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
                if version > 1 && !is_writing {
                    HistoryButton { older }
                }
                if is_mine && !is_writing {
                    button {
                        class: "quiet",
                        "aria-label": "Edit comment",
                        onclick: move |_| onwrite.call(()),
                        if is_draft {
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
    let form = use_form_request();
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
        if form.busy() {
            return;
        }
        let body = match CommentBody::try_from(writing.markdown) {
            Ok(body) => body,
            Err(why) => return form.fail(why),
        };
        let new = NewComment {
            id: Some(writing.id).into(),
            body,
        };
        let call = Comment::create(&issue.to_string().into(), &new).key(writing.id.to_string());
        match form.ask(call).await {
            Ok(comment) => {
                details.take_comment(comment);
                draft.clear();
                sent += 1;
                platform::focus(PAGE);
            }
            Err(RequestError::Refused(problem))
                if problem.r#type == ProblemType::IdempotencyKeyReused =>
            {
                let why = "Comment was already posted without your latest edits. Edit the \
                           posted comment and discard this draft.";
                form.fail(why.to_owned());
            }
            Err(error) => form.fail(format!("Could not post comment: {error}")),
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
                    form,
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
                                form.dismiss();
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
