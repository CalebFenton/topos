use dioxus::prelude::*;
use topos_api::{Category, ClientEventKind, Color, Priority, User};

use crate::dialog::Dialog;
use crate::fuzzy::{Query, ranked};
use crate::icons::{Avatar, Dot, Glyph, Icon, Nobody, PriorityIcon, StatusIcon};
use crate::platform;
use crate::search::Search;
use crate::telemetry;

#[derive(Clone, Debug, PartialEq)]
pub struct Choice<T> {
    pub value: T,
    pub name: String,
    pub detail: String,
    pub why: Option<String>,
    pub mark: Mark,
    /// True when this choice is the currently set value.
    pub now: bool,
}

impl<T> Choice<T> {
    pub fn plain(value: T, name: impl Into<String>, detail: impl Into<String>, now: bool) -> Self {
        Self {
            value,
            name: name.into(),
            detail: detail.into(),
            why: None,
            mark: Mark::None,
            now,
        }
    }

    pub fn with<U>(self, value: impl FnOnce(T) -> U) -> Choice<U> {
        Choice {
            value: value(self.value),
            name: self.name,
            detail: self.detail,
            why: self.why,
            mark: self.mark,
            now: self.now,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    Status(Category, Color),
    Priority(Priority),
    Dot(Color),
    Person { name: String, username: String },
    Nobody,
    None,
}

impl From<&User> for Mark {
    fn from(user: &User) -> Self {
        Self::Person {
            name: user.name.clone(),
            username: user.username.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum At {
    Corner { x: f64, y: f64 },
    Middle,
}

impl At {
    /// Below the first of the elements `ids` that is in view, or else in the upper middle.
    pub fn below(ids: &[&str]) -> Self {
        let corner = ids.iter().find_map(|id| platform::corner(id));
        let (x, y) = corner.map_or_else(platform::middle, |(x, y)| (x, y + 4.0));
        Self::Corner { x, y }
    }

    pub fn class(self) -> &'static str {
        match self {
            Self::Corner { .. } => "picker",
            Self::Middle => "picker middle",
        }
    }

    pub fn style(self) -> String {
        match self {
            Self::Corner { x, y } => format!("--x: {x}px; --y: {y}px"),
            Self::Middle => String::new(),
        }
    }
}

/// What the telemetry hears of a chooser when it closes.
struct Visit {
    words: String,
    shown: usize,
    picked: Option<usize>,
}

fn use_visit(title: &str) -> CopyValue<Visit> {
    let title = use_hook(|| title.to_owned());
    let visit = use_hook(|| {
        CopyValue::new(Visit {
            words: String::new(),
            shown: 0,
            picked: None,
        })
    });
    use_drop(move || {
        let visit = visit.read();
        telemetry::record(ClientEventKind::Chooser {
            chooser: title,
            query: telemetry::short(&visit.words),
            shown: visit.shown,
            picked: visit.picked,
        });
    });
    visit
}

#[component]
pub fn Chooser<T: Clone + PartialEq + 'static>(
    title: String,
    target: Option<String>,
    at: At,
    search: Option<Search>,
    find: Callback<String, Vec<Choice<T>>>,
    onpick: EventHandler<T>,
    onclose: EventHandler,
) -> Element {
    let mut written = use_signal(String::new);
    // `None` selects the choice marked `now`.
    let mut place = use_signal(|| None::<usize>);
    let found = use_memo(move || find.call(written()));
    let mut visit = use_visit(&title);
    visit.write().shown = found.read().len();
    let place_now = use_memo(move || {
        let found = found.read();
        let now = || found.iter().position(|choice| choice.now);
        place()
            .or_else(now)
            .unwrap_or(0)
            .min(found.len().saturating_sub(1))
    });
    let mut pick = move |at: usize| {
        // Preserve cursor position for pickers that stay open (such as labels).
        place.set(Some(at));
        let value = found.peek().get(at).map(|choice| choice.value.clone());
        match value {
            Some(value) => {
                visit.write().picked = Some(at);
                onpick.call(value);
            }
            None => onclose.call(()),
        }
    };
    let onkeydown = move |event: KeyboardEvent| {
        // Ignore Enter and arrows while an IME composition is active.
        if event.is_composing() {
            return;
        }
        let last = found.peek().len().saturating_sub(1);
        match event.key() {
            Key::ArrowDown => place.set(Some((place_now() + 1).min(last))),
            Key::ArrowUp => place.set(Some(place_now().saturating_sub(1))),
            Key::Enter => pick(place_now()),
            _ => return,
        }
        event.prevent_default();
    };
    use_effect(move || platform::reveal(&format!("choice-{}", place_now())));
    rsx! {
        Dialog {
            class: at.class(),
            style: at.style(),
            label: title.clone(),
            closes_outside: true,
            onclose,
                if let Some(target) = target {
                    p { class: "target", "{target}" }
                }
                Words {
                    title: title.clone(),
                    chosen: place_now(),
                    onsearch: move |words: String| {
                        place.set((!words.is_empty()).then_some(0));
                        if let Some(search) = search {
                            search.typed(&words);
                        }
                        visit.write().words.clone_from(&words);
                        written.set(words);
                    },
                    onkeydown,
                }
                ul { id: "choices", role: "listbox",
                    for (n , choice) in found().into_iter().enumerate() {
                        ChoiceLine {
                            // By its place: two files can have one name.
                            key: "{n}",
                            place: n,
                            choice: choice.with(|_| ()),
                            chosen: n == place_now(),
                            onpoint: move |()| place.set(Some(n)),
                            onpick: move |()| pick(n),
                        }
                    }
                }
                Ending { written, search, is_empty: found.read().is_empty() }
                if at == At::Middle {
                    Hints {}
                }
        }
    }
}

#[component]
fn Words(
    title: String,
    chosen: usize,
    onsearch: EventHandler<String>,
    onkeydown: EventHandler<KeyboardEvent>,
) -> Element {
    rsx! {
        input {
            r#type: "text",
            role: "combobox",
            autofocus: true,
            autocomplete: "off",
            spellcheck: false,
            placeholder: "{title}…",
            "aria-label": "{title}",
            "aria-expanded": true,
            "aria-controls": "choices",
            "aria-activedescendant": "choice-{chosen}",
            oninput: move |event| onsearch.call(event.value()),
            onkeydown: move |event| onkeydown.call(event),
        }
    }
}

#[component]
fn Ending(written: ReadSignal<String>, search: Option<Search>, is_empty: bool) -> Element {
    let words = written.read();
    let text = if search.is_some_and(Search::failed) {
        "Server unreachable — searching local titles and keys only.".to_owned()
    } else if !is_empty {
        return rsx! {};
    } else if words.trim().is_empty() {
        "No options.".to_owned()
    } else if search.is_some_and(Search::is_waiting) {
        "Searching…".to_owned()
    } else {
        format!("No matches for “{words}”.")
    };
    rsx! {
        p { class: "none", role: "status", "{text}" }
    }
}

#[component]
fn Hints() -> Element {
    rsx! {
        p { class: "hints", "aria-hidden": true,
            for (key , what) in [("↑↓", "navigate"), ("↵", "select"), ("Esc", "close")] {
                span {
                    kbd { "{key}" }
                    " {what}"
                }
            }
        }
    }
}

#[component]
fn ChoiceLine(
    place: usize,
    choice: Choice<()>,
    chosen: bool,
    onpoint: EventHandler,
    onpick: EventHandler,
) -> Element {
    let Choice {
        name,
        detail,
        why,
        mark,
        now,
        ..
    } = choice;
    rsx! {
        li {
            id: "choice-{place}",
            role: "option",
            "aria-selected": chosen,
            onmousemove: move |_| {
                if !chosen {
                    onpoint.call(());
                }
            },
            onclick: move |_| onpick.call(()),
            match mark {
                Mark::Status(category, color) => rsx! {
                    StatusIcon { category, color }
                },
                Mark::Priority(priority) => rsx! {
                    PriorityIcon { priority }
                },
                Mark::Dot(color) => rsx! {
                    Dot { color }
                },
                Mark::Person { name, username } => rsx! {
                    Avatar { name, username }
                },
                Mark::Nobody => rsx! {
                    Nobody {}
                },
                Mark::None => rsx! {},
            }
            span {
                "{name}"
                if let Some(why) = why {
                    span { class: "why", "{why}" }
                }
            }
            small {
                if now {
                    Icon { glyph: Glyph::Check, label: "Current" }
                } else {
                    "{detail}"
                }
            }
        }
    }
}

/// The choices that match, best first, or all in their own order while nothing is typed.
pub fn matching<T: Clone>(choices: &[Choice<T>], words: &str) -> Vec<Choice<T>> {
    let query = Query::new(words);
    let score = |choice: &Choice<T>| query.score([choice.name.as_str(), &choice.detail]);
    ranked(choices, score).into_iter().cloned().collect()
}
