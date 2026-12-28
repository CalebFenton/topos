//! One line of text that is always a box, and saves when the person leaves it.

use std::pin::Pin;

use dioxus::prelude::*;

use crate::platform;
use crate::shell::PAGE;

/// Ends with the text as the server took it, or `None` when it was refused.
pub type Saved = Pin<Box<dyn Future<Output = Option<String>>>>;

/// What a person types in one box, until the text of the server is the same.
#[derive(Clone, Copy, PartialEq)]
pub struct InlineText {
    typed: Signal<Option<String>>,
    /// Went to the server, and is not to go there twice.
    sent: Signal<Option<String>>,
    value: ReadSignal<String>,
    onsave: Callback<String, Saved>,
}

/// `onsave` gets a text that differs from `value`. A refused one makes way for `value` again.
pub fn use_inline_text(
    value: ReadSignal<String>,
    onsave: impl FnMut(String) -> Saved + 'static,
) -> InlineText {
    let (mut typed, mut sent) = (use_signal(|| None), use_signal(|| None));
    // A new value of the server takes the place of what is saved, and not of what is still typed.
    use_effect(move || {
        value.read();
        if typed.peek().is_some() && *typed.peek() == *sent.peek() {
            typed.set(None);
            sent.set(None);
        }
    });
    InlineText {
        typed,
        sent,
        value,
        onsave: use_callback(onsave),
    }
}

impl InlineText {
    pub fn shown(self) -> String {
        self.typed
            .read()
            .clone()
            .unwrap_or_else(|| self.value.read().clone())
    }

    pub fn write(mut self, text: String) {
        self.typed.set(Some(text));
    }

    pub fn save(mut self) {
        let Some(text) = self.typed.peek().clone() else {
            return;
        };
        if self.sent.peek().as_ref() == Some(&text) {
            return;
        }
        if text.trim() == *self.value.peek() {
            return self.typed.set(None);
        }
        self.sent.set(Some(text.clone()));
        let saved = self.onsave.call(text.clone());
        spawn(async move {
            // The server may write it in its own way, such as a key in capitals.
            let saved = saved.await.filter(|saved| *saved != *self.value.peek());
            // The person can go on typing before the answer comes.
            let is_last = self.typed.peek().as_ref() == Some(&text);
            self.sent.set(saved.clone().filter(|_| is_last));
            if is_last {
                self.typed.set(saved);
            }
        });
    }

    /// Enter saves, Escape puts the saved text back, and both leave the box.
    pub fn onkeydown(mut self, event: &KeyboardEvent) {
        if event.is_composing() {
            return;
        }
        match event.key() {
            Key::Enter => self.save(),
            Key::Escape => self.typed.set(None),
            _ => return,
        }
        event.prevent_default();
        platform::focus(PAGE);
    }
}

#[component]
pub fn InlineField(
    #[props(default)] id: Option<&'static str>,
    #[props(default)] class: &'static str,
    /// Without one, a `<label>` beside the box names it.
    label: Option<String>,
    #[props(default = "text")] kind: &'static str,
    #[props(default = "off")] autocomplete: &'static str,
    #[props(default = 100)] maxlength: usize,
    value: ReadSignal<String>,
    onsave: Callback<String, Saved>,
) -> Element {
    let text = use_inline_text(value, move |text| onsave.call(text));
    rsx! {
        input {
            id,
            class,
            r#type: kind,
            "aria-label": label.clone(),
            title: label,
            autocomplete,
            spellcheck: false,
            maxlength,
            value: "{text.shown()}",
            oninput: move |event| text.write(event.value()),
            // A color is chosen in a window of its own, which ends with this event.
            onchange: move |_| text.save(),
            onblur: move |_| text.save(),
            onkeydown: move |event| text.onkeydown(&event),
        }
    }
}
