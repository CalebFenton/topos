//! One field of anything: a button that shows its value, and a picker that sets it.

mod days;

use std::rc::Rc;

use dioxus::prelude::*;
use jiff::civil::Date;

use crate::chooser::{At, Choice, Chooser, matching};
use crate::dialog::Dialog;

pub use days::day_choices;

type ReadTyped<T> = Rc<dyn Fn(&str) -> Option<Choice<T>>>;

/// What a field can be set to.
#[derive(Clone)]
pub struct Choices<T> {
    list: Vec<Choice<T>>,
    /// Reads a value that is typed and need not be in `list`. It goes first.
    typed: Option<ReadTyped<T>>,
    /// Of a field that is a day: what a day from the calendar sets.
    day: Option<fn(Option<Date>) -> T>,
}

impl<T> From<Vec<Choice<T>>> for Choices<T> {
    fn from(list: Vec<Choice<T>>) -> Self {
        Self {
            list,
            typed: None,
            day: None,
        }
    }
}

#[derive(Clone, PartialEq)]
enum Pick<T> {
    Value(T),
    /// Opens the browser's own date input.
    Calendar,
}

impl<T: Clone + PartialEq> Choices<T> {
    pub fn or_typed(self, read: impl Fn(&str) -> Option<Choice<T>> + 'static) -> Self {
        Self {
            typed: Some(Rc::new(read)),
            ..self
        }
    }

    pub fn into_list(self) -> Vec<Choice<T>> {
        self.list
    }

    fn matching(&self, words: &str) -> Vec<Choice<T>> {
        let mut found = matching(&self.list, words);
        if let Some(typed) = self.typed.as_ref().and_then(|read| read(words)) {
            found.retain(|choice| choice.value != typed.value);
            let mut known = self.list.iter();
            let known = known.find(|choice| choice.value == typed.value);
            found.insert(0, known.cloned().unwrap_or(typed));
        }
        found
    }

    fn find(&self, words: &str) -> Vec<Choice<Pick<T>>> {
        let found = self.matching(words).into_iter();
        let mut found: Vec<_> = found.map(|choice| choice.with(Pick::Value)).collect();
        if self.day.is_some() {
            let calendar = Choice::plain(Pick::Calendar, "Pick a date…", "", false);
            found.extend(matching(&[calendar], words));
        }
        found
    }
}

/// Sets a field to one of `choices`.
#[component]
pub fn FieldPicker<T: Clone + PartialEq + 'static>(
    title: String,
    target: Option<String>,
    at: At,
    choices: Callback<(), Choices<T>>,
    /// For a field that holds several values, so that they can be toggled in one pass.
    #[props(default)]
    stays_open: bool,
    onpick: EventHandler<T>,
    onclose: EventHandler,
) -> Element {
    let mut calendar = use_signal(|| None::<fn(Option<Date>) -> T>);
    // The lines stay where they are while the picker is open, unless its own picks change them.
    let first = use_hook(|| choices.call(()));
    let day = first.day;
    let pick = move |value: T| {
        if !stays_open {
            onclose.call(());
        }
        onpick.call(value);
    };
    if let Some(set) = calendar() {
        return rsx! {
            Calendar { title, at, onpick: move |day| pick(set(Some(day))), onclose }
        };
    }
    rsx! {
        Chooser {
            title,
            target,
            at,
            find: move |words: String| {
                if stays_open { choices.call(()).find(&words) } else { first.find(&words) }
            },
            onpick: move |picked| match picked {
                Pick::Value(value) => pick(value),
                Pick::Calendar => calendar.set(day),
            },
            onclose,
        }
    }
}

/// The value of a field, as a button that opens its picker below itself.
#[component]
pub fn FieldButton<T: Clone + PartialEq + 'static>(
    id: String,
    title: String,
    /// Names the field and its value, where the value alone does not say what it is.
    label: Option<String>,
    choices: Callback<(), Choices<T>>,
    #[props(default)] stays_open: bool,
    onpick: EventHandler<T>,
    #[props(default)] onclose: EventHandler,
    children: Element,
) -> Element {
    let mut open = use_signal(|| None::<At>);
    let below = id.clone();
    rsx! {
        button {
            id,
            r#type: "button",
            class: "chip",
            title,
            "aria-label": label,
            "aria-haspopup": "dialog",
            onclick: move |_| open.set(Some(At::below(&[&below]))),
            {children}
        }
        if let Some(at) = open() {
            FieldPicker {
                title: title.clone(),
                at,
                choices,
                stays_open,
                onpick,
                onclose: move |()| {
                    open.set(None);
                    onclose.call(());
                },
            }
        }
    }
}

/// Holds what is typed until Enter: a date input reports `0002-01-01` on the way to `2027-01-01`.
#[component]
fn Calendar(title: String, at: At, onpick: EventHandler<Date>, onclose: EventHandler) -> Element {
    let mut typed = use_signal(|| None::<Date>);
    rsx! {
        Dialog {
            class: at.class(),
            style: at.style(),
            label: title.clone(),
            closes_outside: true,
            onclose,
            form {
                class: "calendar",
                onsubmit: move |event| {
                    event.prevent_default();
                    // The picker may stand in another form.
                    event.stop_propagation();
                    if let Some(day) = typed() {
                        onpick.call(day);
                    }
                },
                input {
                    r#type: "date",
                    "aria-label": "{title}",
                    autofocus: true,
                    min: "1000-01-01",
                    oninput: move |event| {
                        let day = event.value().parse::<Date>().ok();
                        typed.set(day.filter(|day| day.year() >= 1000));
                    },
                }
                button { disabled: typed().is_none(), "Set date" }
            }
        }
    }
}
