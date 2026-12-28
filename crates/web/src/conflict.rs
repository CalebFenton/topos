use dioxus::prelude::*;
use jiff::Timestamp;
use topos_api::Actor;

use crate::format::{When, Who};
use crate::saved_text::Text;

/// The answer to the key that saves, before the person chooses.
pub const UNRESOLVED: &str = "Updated by someone else. Choose which version to keep above.";

/// Someone else saved a text after the one that this person began from.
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
