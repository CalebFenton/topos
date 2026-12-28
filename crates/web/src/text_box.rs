use std::ops::Range;
use std::rc::Rc;

use dioxus::html::HasFileData as _;
use dioxus::prelude::*;

use crate::api::{Failure, FormRequest};
use crate::attach::{AttachButton, Attaching, use_attaching};
use crate::keys::shown;
use crate::markdown_keys::{Edit, MarkdownShortcut, apply, is_system, is_url, pasted_over, units};
use crate::platform::{self, TextArea};

#[component]
pub fn TextBox(
    label: String,
    text: String,
    save: String,
    form: FormRequest,
    #[props(default)] is_saving: bool,
    #[props(default)] placeholder: String,
    #[props(default)] focus: bool,
    oninput: EventHandler<String>,
    onsave: EventHandler,
    onleave: EventHandler,
    children: Element,
) -> Element {
    let initial = use_hook(|| text);
    let attaching = use_attaching(form);
    let is_saving = is_saving || (form.busy() && !attaching.is_busy());
    let onkeydown = move |event: KeyboardEvent| {
        if event.is_composing() {
            return;
        }
        match event.key() {
            Key::Enter if is_system(&event) => onsave.call(()),
            Key::Escape => onleave.call(()),
            _ => return,
        }
        event.prevent_default();
    };
    rsx! {
        div { class: "text-box",
            MarkdownTextarea {
                label,
                initial,
                placeholder,
                focus,
                attaching,
                oninput,
                onkeydown,
            }
            Failure { form }
            div { class: "actions",
                AttachButton { attaching }
                {children}
                button {
                    r#type: "button",
                    class: "main",
                    disabled: is_saving || form.busy(),
                    onclick: move |_| onsave.call(()),
                    if is_saving {
                        "Saving…"
                    } else {
                        "{save}"
                        kbd { "aria-hidden": true, {shown("Mod+Enter")} }
                    }
                }
            }
        }
    }
}

/// Holds its own text from `initial` on: a new value from outside would take the caret and the
/// browser's undo away. `caret` is a place in `initial`, in bytes.
#[component]
pub fn MarkdownTextarea(
    label: String,
    initial: String,
    placeholder: String,
    focus: bool,
    #[props(default)] class: &'static str,
    caret: Option<usize>,
    attaching: Attaching,
    oninput: EventHandler<String>,
    onkeydown: EventHandler<KeyboardEvent>,
) -> Element {
    let mut field = use_signal(|| None::<Rc<MountedData>>);
    let caret = use_hook(|| caret.map(|caret| units(&initial, caret)));
    let edit = move |edit: &dyn Fn(&str, Range<usize>) -> Option<Edit>| {
        let field = field.peek().clone();
        field.is_some_and(|field| apply(&field, edit))
    };
    rsx! {
        textarea {
            class,
            "aria-label": "{label}",
            initial_value: "{initial}",
            placeholder,
            maxlength: 100_000,
            onmounted: move |event| async move {
                attaching.write_to(event.data());
                field.set(Some(event.data()));
                if focus {
                    _ = event.set_focus(true).await;
                    if let Some(caret) = caret && let Some(area) = TextArea::of(&event.data()) {
                        area.select(caret..caret);
                    }
                }
            },
            onpaste: move |event| {
                let files = platform::pasted_files(&event.data());
                if !files.is_empty() {
                    event.prevent_default();
                    attaching.take(files);
                } else if let Some(pasted) = platform::pasted_text(&event.data())
                    && let url = pasted.trim()
                    && is_url(url)
                    && edit(&|text, selected| pasted_over(text, selected, url))
                {
                    event.prevent_default();
                }
            },
            ondragover: move |event| {
                if platform::drags_files(&event.data()) {
                    event.prevent_default();
                }
            },
            ondrop: move |event| {
                let files = event.files();
                if !files.is_empty() {
                    event.prevent_default();
                    attaching.take(files);
                }
            },
            oninput: move |event: FormEvent| oninput.call(event.value()),
            onkeydown: move |event: KeyboardEvent| {
                if !event.is_composing()
                    && let Some(shortcut) = MarkdownShortcut::of(&event)
                    && edit(&|text, selected| shortcut.edit(text, selected))
                {
                    event.prevent_default();
                } else {
                    onkeydown.call(event);
                }
            },
        }
    }
}
