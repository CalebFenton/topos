use dioxus::prelude::*;
use jiff::Timestamp;
use topos_api::Actor;

use crate::api::{Failure, FormRequest, use_form_request};
use crate::attach::{AttachButton, Attaching, use_attaching};
use crate::conflict::{Conflict, UNRESOLVED};
use crate::format::{When, Who};
use crate::markdown::{Markdown, toggled};
use crate::markdown_keys::is_system;
use crate::platform;
use crate::saved_text::{SavedText, Status, Text, use_autosave, use_saved_text};
use crate::shell::PAGE;
use crate::text_box::MarkdownTextarea;
use crate::text_of::TextOf;
use crate::version_history::{HistoryButton, VersionHistory};

/// `merged` is how many issues were merged into this one: it holds their texts. `children` are the
/// tools of the reader.
#[component]
pub fn Description(
    of: TextOf,
    text: Signal<Option<Text>>,
    refused: Signal<Option<String>>,
    by: Option<(Actor, Timestamp)>,
    writing: Signal<bool>,
    #[props(default)] merged: usize,
    children: Element,
) -> Element {
    match text() {
        Some(saved) => rsx! {
            LiveText { of, saved, here: text, by, writing, merged, {children} }
        },
        None => rsx! {
            section { class: "description", "aria-busy": true,
                if let Some(why) = refused() {
                    p { class: "failure", role: "alert", "{why}" }
                } else {
                    p { class: "quiet", "Loading description…" }
                }
            }
        },
    }
}

/// Mounts once for a text and stays through its versions, so that a save never takes the caret away.
#[component]
fn LiveText(
    of: TextOf,
    saved: Text,
    here: Signal<Option<Text>>,
    by: Option<(Actor, Timestamp)>,
    writing: Signal<bool>,
    merged: usize,
    children: Element,
) -> Element {
    let mut writing = writing;
    let mut older = use_signal(|| false);
    // Where in the text the person clicked, in bytes.
    let mut caret = use_signal(|| None::<usize>);
    let (version, is_empty) = (saved.version, saved.markdown.is_empty());
    let text = use_saved_text(of, saved, here);
    let ontyped = use_autosave(text);
    let form = use_form_request();
    let attaching = use_attaching(form);
    use_effect(move || text.open(writing()));

    let leave = use_callback(move |()| {
        text.flush();
        // An upload still has to write into the box.
        if !attaching.is_busy() {
            writing.set(false);
            caret.set(None);
        }
    });
    let onkeydown = use_callback(move |event: KeyboardEvent| {
        let saves = event.key() == Key::Enter && is_system(&event);
        let is_done = saves || event.key() == Key::Escape;
        if is_done && !event.is_composing() {
            event.prevent_default();
            if saves && matches!(text.status(), Status::Conflict(_)) {
                return form.fail(UNRESOLVED.to_owned());
            }
            leave.call(());
            platform::focus(PAGE);
        }
    });
    let onfocusout = move |event: FocusEvent| {
        if !writing() || platform::stays_in(&event.data(), ".description") {
            return;
        }
        // The person comes back to the box from another window or from the file dialog.
        if platform::has_focus() {
            leave.call(());
        } else {
            text.flush();
        }
    };
    let status = text.status();
    let is_writing = writing() || matches!(status, Status::Conflict(_));
    rsx! {
        section { class: "description", "aria-label": "Description", onfocusout,
            if let Status::Conflict(theirs) = &status {
                DescriptionConflict { text, saved: theirs.clone(), by: by.clone(), writing, form }
            }
            if is_writing {
                Writing { text, ontyped, attaching, caret: caret(), focus: writing(), onkeydown }
            } else {
                Reading {
                    text,
                    onwrite: move |at| {
                        caret.set(at);
                        older.set(false);
                        writing.set(true);
                    },
                }
            }
            if let Status::Refused(why) = &status {
                p { class: "failure", role: "alert", "Could not save: {why}" }
            }
            Failure { form }
            DescriptionFooter {
                is_empty,
                is_writing,
                by,
                status,
                attaching,
                onkeydown,
                has_history: version > 1 || merged > 0,
                older,
                {children}
            }
            if older() && !is_writing {
                VersionHistory {
                    of,
                    edition: (version, merged),
                    older,
                    onagain: move |markdown| {
                        text.save(markdown);
                        older.set(false);
                    },
                }
            }
        }
    }
}

#[component]
fn DescriptionConflict(
    text: SavedText,
    saved: Text,
    by: Option<(Actor, Timestamp)>,
    writing: Signal<bool>,
    form: FormRequest,
) -> Element {
    let mut writing = writing;
    let mut end = move || {
        form.dismiss();
        writing.set(false);
        platform::focus(PAGE);
    };
    rsx! {
        Conflict {
            mine: text.mine(),
            saved,
            by,
            onreplace: move |()| {
                text.replace();
                end();
            },
            ondiscard: move |()| {
                text.discard();
                end();
            },
        }
    }
}

#[component]
fn DescriptionFooter(
    is_empty: bool,
    is_writing: bool,
    by: Option<(Actor, Timestamp)>,
    status: Status,
    attaching: Attaching,
    onkeydown: EventHandler<KeyboardEvent>,
    has_history: bool,
    older: Signal<bool>,
    children: Element,
) -> Element {
    rsx! {
        footer {
            if !is_empty && let Some((actor, at)) = by {
                span { class: "by",
                    Who { actor }
                    When { at }
                }
            }
            span { class: "tools",
                span { class: "save-state quiet", role: "status", {status.words()} }
                if is_writing {
                    // Safari gives a clicked button no focus, so the box keeps it.
                    span { onmousedown: move |event| event.prevent_default(), onkeydown,
                        AttachButton { attaching }
                    }
                } else {
                    if has_history {
                        HistoryButton { older }
                    }
                    {children}
                }
            }
        }
    }
}

const EMPTY: &str = "Add description…";

#[component]
fn Writing(
    text: SavedText,
    ontyped: Callback<String>,
    attaching: Attaching,
    caret: Option<usize>,
    focus: bool,
    onkeydown: EventHandler<KeyboardEvent>,
) -> Element {
    let initial = use_hook(|| text.peek());
    let caret = caret.filter(|at| initial.is_char_boundary(*at));
    rsx! {
        MarkdownTextarea {
            label: "Description",
            class: "live-description",
            placeholder: "{EMPTY}",
            caret: caret.unwrap_or(initial.len()),
            initial,
            focus,
            attaching,
            oninput: ontyped,
            onkeydown,
        }
    }
}

/// `onwrite` gets the byte of the text where the clicked block begins.
#[component]
fn Reading(text: SavedText, onwrite: EventHandler<Option<usize>>) -> Element {
    let mut pressed = use_signal(|| None);
    let shown = text.mine();
    if shown.trim().is_empty() {
        return rsx! {
            button { class: "quiet add-description", title: "Edit description (E)", onclick: move |_| onwrite.call(None), {EMPTY} }
        };
    }
    rsx! {
        div {
            class: "live-text",
            onmousedown: move |event| pressed.set(Some(event.client_coordinates())),
            onclick: move |event| {
                let at = event.client_coordinates();
                // A person who drags selects text to copy it.
                let is_drag = pressed.take().is_some_and(|from| (at - from).length() > 4.0);
                if !is_drag && !platform::is_on_control(&event.data()) {
                    let block = platform::clicked_attribute(&event.data(), "data-at");
                    onwrite.call(block.and_then(|at| at.parse().ok()));
                }
            },
            Markdown {
                text: shown,
                has_places: true,
                ontoggle: move |nth| {
                    if let Some(toggled) = toggled(&text.peek(), nth) {
                        text.save(toggled);
                    }
                },
            }
        }
    }
}
