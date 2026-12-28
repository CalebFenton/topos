use dioxus::prelude::*;
use topos_api::Filter;
use topos_api::filter::Completion;
use topos_api::replica::Listing;

use crate::issue_list::{Screen, read_filter};
use crate::platform;

pub const FILTER: &str = "filter";

#[component]
pub fn FilterBox(screen: Screen, filter: String) -> Element {
    let replica = screen.workspace.replica;
    // `(committed_filter, input_text)`: keeps local edits until external navigation changes `filter`.
    let mut written = use_signal(|| None::<(String, String)>);
    let mut open = use_signal(|| false);
    let mut at = use_signal(|| None::<usize>);
    let mut entered = use_signal(|| false);
    let text = match written() {
        Some((led_to, text)) if led_to == filter => text,
        _ => filter.clone(),
    };
    let completions = use_memo(use_reactive!(|text| {
        if open() {
            Filter::complete(&text, replica.read().names())
        } else {
            Vec::new()
        }
    }));
    // The header says what is wrong with a filter that the list has; this is about text on its way there.
    let wrong = use_memo(use_reactive!(|text, filter| {
        let text = text.trim();
        if !open() || text == filter || !completions.read().is_empty() {
            return Vec::new();
        }
        filter_errors(&replica.read(), text)
    }));
    let mut write = move |text: String, finished: bool| {
        at.set(None);
        let listing = screen.listing();
        let filter = text.trim().to_owned();
        let readable = {
            let replica = replica.peek();
            // Wait while the text still completes a field name so prefixes do not filter as title words.
            // Empty text completes to every field, and still means the whole list.
            let whole = finished
                || filter.is_empty()
                || Filter::complete(&text, replica.names()).is_empty();
            whole && read_filter(&replica, &filter).is_ok()
        };
        // Commit even invalid filters on Enter so the page shows the parse error.
        if filter == listing.filter || !(readable || finished) {
            return written.set(Some((listing.filter, text)));
        }
        written.set(Some((filter.clone(), text)));
        let route = screen.route(Listing { filter, ..listing });
        // Push once per focus session, then replace so Back leaves the whole filter edit.
        if entered.replace(true) {
            navigator().replace(route);
        } else {
            navigator().push(route);
        }
    };
    let shown = text.clone();
    let onkeydown = move |event: KeyboardEvent| {
        if handle_key(&event, &completions.peek(), &mut at, &shown, &mut write) {
            event.prevent_default();
        }
    };
    rsx! {
        div { class: "filter", role: "search",
            input {
                id: FILTER,
                r#type: "text",
                role: "combobox",
                autocomplete: "off",
                autocapitalize: "off",
                spellcheck: false,
                "aria-label": "Filter",
                "aria-expanded": !completions.read().is_empty(),
                "aria-controls": "completions",
                "aria-invalid": !wrong.read().is_empty(),
                "aria-describedby": "unreadable",
                placeholder: "Filter",
                value: "{text}",
                onfocus: move |_| open.set(true),
                onblur: move |_| {
                    open.set(false);
                    entered.set(false);
                    written.set(None);
                },
                oninput: move |event| write(event.value(), false),
                onkeydown,
            }
            if !completions.read().is_empty() {
                Completions { found: completions(), at: at(), onpick: move |text| write(text, false) }
            }
            if !wrong.read().is_empty() {
                ul { id: "unreadable", class: "unreadable", role: "status",
                    for (n, message) in wrong().into_iter().enumerate() {
                        li { key: "{n}", "{message}" }
                    }
                }
            }
        }
    }
}

fn filter_errors(replica: &topos_api::replica::Replica, text: &str) -> Vec<String> {
    let wrong = read_filter(replica, text).err().unwrap_or_default();
    wrong
        .into_iter()
        .map(|error| {
            // Strip the API endpoint hint (`GET ...`) meant for CLI/agent callers.
            error
                .message
                .split(" `GET ")
                .next()
                .unwrap_or_default()
                .to_owned()
        })
        .collect()
}

fn handle_key(
    event: &KeyboardEvent,
    found: &[Completion],
    at: &mut Signal<Option<usize>>,
    shown: &str,
    write: &mut impl FnMut(String, bool),
) -> bool {
    if event.is_composing() {
        return false;
    }
    let last = found.len().checked_sub(1);
    match (event.key(), last) {
        (Key::ArrowDown, Some(last)) => at.set(Some(at().map_or(0, |at| (at + 1).min(last)))),
        (Key::ArrowUp, Some(_)) => at.set(at().and_then(|at| at.checked_sub(1))),
        (Key::Tab, Some(_)) if event.modifiers().is_empty() => {
            write(found[at().unwrap_or(0)].text.clone(), false);
        }
        (Key::Enter, Some(_)) if at().is_some() => {
            write(found[at().unwrap_or(0)].text.clone(), false);
        }
        (Key::Enter, _) => {
            write(shown.to_owned(), true);
            platform::leave_field();
        }
        (Key::Escape, _) => platform::leave_field(),
        _ => return false,
    }
    true
}

#[component]
fn Completions(found: Vec<Completion>, at: Option<usize>, onpick: EventHandler<String>) -> Element {
    rsx! {
        ul { id: "completions", role: "listbox",
            for (n, Completion { word, text }) in found.into_iter().enumerate() {
                li {
                    key: "{word}",
                    role: "option",
                    "aria-selected": at == Some(n),
                    // Handle on mousedown with preventDefault so input blur does not close the list first.
                    onmousedown: move |event| {
                        event.prevent_default();
                        onpick.call(text.clone());
                    },
                    "{word}"
                }
            }
        }
    }
}
