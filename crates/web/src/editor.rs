use std::pin::Pin;

use dioxus::prelude::*;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use topos_api::Actor;

use crate::call::Calls;
use crate::text_box::{Draft, TextBox};
use crate::written::{When, Who};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Text {
    pub markdown: String,
    pub version: i32,
}

/// Ignores older versions because responses can arrive out of order. The page of `here` can be
/// gone by then.
pub fn take(mut here: Signal<Option<Text>>, new: Text) {
    let is_new = here.try_peek().is_ok_and(|text| {
        let version = text.as_ref().map(|text| text.version);
        version.is_none_or(|version| version < new.version)
    });
    if is_new {
        here.set(Some(new));
    }
}

pub enum NotSaved {
    /// Optimistic concurrency conflict; the caller has refreshed `saved`.
    Overtaken,
    Refused(String),
}

pub type Sent = Pin<Box<dyn Future<Output = Result<(), NotSaved>>>>;

#[component]
pub fn Editor(
    label: String,
    saved: Text,
    by: Option<(Actor, Timestamp)>,
    draft: Draft<Text>,
    calls: Calls,
    send: Callback<Text, Sent>,
    onclose: EventHandler,
) -> Element {
    let is_draft = draft.is_some();
    let mine = draft.get().unwrap_or_else(|| saved.clone());
    let version = mine.version;
    let is_conflict = saved.version > version && saved.markdown != mine.markdown;
    let over = saved.version;

    let close = move || {
        draft.clear();
        onclose.call(());
    };
    let save = move |over: i32| async move {
        let Some(mine) = draft.get() else {
            return close();
        };
        if calls.busy() {
            return;
        }
        let text = Text {
            version: over,
            ..mine
        };
        match send.call(text).await {
            Ok(()) => close(),
            Err(NotSaved::Overtaken) => {}
            Err(NotSaved::Refused(why)) => calls.fail(format!("Could not save: {why}")),
        }
    };
    rsx! {
        if is_conflict {
            Conflict {
                mine: mine.markdown.clone(),
                saved,
                by,
                onreplace: move |()| save(over),
                ondiscard: move |()| close(),
            }
        }
        // Key on `version` so an untouched editor remounts with remote updates while a draft stays mounted.
        for text in [mine.markdown] {
            TextBox {
                key: "{version}",
                label: label.clone(),
                text,
                save: "Save",
                calls,
                focus: true,
                oninput: move |markdown| draft.set(Text { markdown, version }),
                onsave: move |()| async move {
                    if is_conflict {
                        let why = "Updated by someone else. Choose which version to keep above.";
                        calls.fail(why.to_owned());
                    } else {
                        save(version).await;
                    }
                },
                // Preserve draft on close; only Save and Discard clear it.
                onleave: onclose,
                if is_draft && !is_conflict {
                    button { r#type: "button", class: "quiet", onclick: move |_| close(), "Discard" }
                }
            }
        }
    }
}

#[component]
pub fn Conflict(
    mine: String,
    saved: Text,
    by: Option<(Actor, Timestamp)>,
    onreplace: EventHandler,
    ondiscard: EventHandler,
) -> Element {
    let own: Vec<_> = mine.lines().map(str::trim_end).collect();
    let lines = saved.markdown.lines();
    let lines: Vec<_> = lines
        .map(|line| (own.contains(&line.trim_end()), line.to_owned()))
        .collect();
    rsx! {
        div { class: "conflict", role: "alert",
            p {
                strong { "Updated while you were editing. " }
                if let Some((actor, at)) = by {
                    Who { actor }
                    " saved version {saved.version} "
                    When { at }
                    "."
                } else {
                    "Version {saved.version} was saved."
                }
                " Server version is shown below with differences highlighted. Your draft is in the editor."
            }
            pre { class: "theirs", tabindex: 0, "aria-label": "Saved version",
                for (known , line) in lines {
                    span { class: if known { "" } else { "new" }, "{line}\n" }
                }
            }
            div { class: "actions",
                button { r#type: "button", onclick: move |_| onreplace.call(()), "Replace with mine" }
                button { r#type: "button", onclick: move |_| ondiscard.call(()), "Keep saved text" }
            }
        }
    }
}
