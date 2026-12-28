//! The texts that an edit of a description or a comment replaced.

use dioxus::prelude::*;

use crate::format::{When, Who};
use crate::markdown::Markdown;
use crate::platform;
use crate::session::Workspace;
use crate::shell::PAGE;
use crate::text_of::{TextOf, Version};

/// Closes the earlier texts instead of leaving the page.
fn on_escape(event: &KeyboardEvent, mut older: Signal<bool>) {
    if older() && event.key() == Key::Escape {
        event.prevent_default();
        older.set(false);
        platform::focus(PAGE);
    }
}

#[component]
pub fn HistoryButton(older: Signal<bool>) -> Element {
    let mut older = older;
    rsx! {
        button {
            class: "quiet",
            "aria-expanded": older(),
            onclick: move |_| older.toggle(),
            onkeydown: move |event| on_escape(&event, older),
            "Version history"
        }
    }
}

/// Reads the list again when `edition` changes: the present version, and how
/// many issues were merged into this one. Without `onagain` the reader may not
/// write the text.
#[component]
pub fn VersionHistory(
    of: TextOf,
    edition: ReadSignal<(i32, usize)>,
    older: Signal<bool>,
    onagain: Option<EventHandler<String>>,
) -> Element {
    let workspace: Workspace = use_context();
    let read = use_resource(move || {
        edition.read();
        of.versions(workspace)
    });
    let read = read.read();
    rsx! {
        ol {
            class: "versions",
            "aria-label": "Version history",
            // A click on a text puts the focus here, where Escape is heard.
            tabindex: -1,
            onkeydown: move |event| on_escape(&event, older),
            match &*read {
                None => rsx! {
                    li { class: "quiet", "Loading…" }
                },
                Some(Err(error)) => rsx! {
                    li { class: "failure", "Could not load versions: {error}" }
                },
                Some(Ok(all)) if all.is_empty() => rsx! {
                    li { class: "quiet", "No previous versions." }
                },
                Some(Ok(all)) => rsx! {
                    for old in all.iter().rev().cloned() {
                        OldVersion {
                            key: "{old.from_issue:?} {old.number}",
                            of,
                            old,
                            onagain,
                        }
                    }
                },
            }
        }
    }
}

#[component]
fn OldVersion(of: TextOf, old: Version, onagain: Option<EventHandler<String>>) -> Element {
    let workspace: Workspace = use_context();
    let mut open = use_signal(|| false);
    let asked = old.clone();
    let text = use_resource(move || {
        let asked = open().then(|| asked.clone());
        async move {
            let text = of.read(workspace, asked?).await;
            Some(text.map_err(|error| format!("Could not load this version: {error}")))
        }
    });
    let text = text.read().clone().flatten();
    let name = match &old.from_issue {
        Some(key) => format!("{key}, version {}", old.number),
        None => format!("Version {}", old.number),
    };
    rsx! {
        li {
            button {
                class: "quiet",
                "aria-expanded": open(),
                onclick: move |_| open.toggle(),
                "{name}"
            }
            " "
            Who { actor: old.actor }
            " "
            When { at: old.at }
            match text {
                None => rsx! {},
                Some(Err(why)) => rsx! {
                    p { class: "failure", "{why}" }
                },
                Some(Ok(text)) => rsx! {
                    Markdown { text: text.clone() }
                    if let Some(onagain) = onagain {
                        button { onclick: move |_| onagain.call(text.clone()), "Restore version" }
                    }
                },
            }
        }
    }
}
