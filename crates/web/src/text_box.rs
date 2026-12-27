use std::ops::Range;
use std::rc::Rc;

use dioxus::html::HasFileData as _;
use dioxus::prelude::*;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::attach::{AttachButton, Attaching, use_attaching};
use crate::call::{Calls, Failure};
use crate::keys::shown;
use crate::platform::{self, TextArea};

/// Per-key draft persisted to `localStorage`. Each tab keeps its own copy in
/// memory; `beforeunload` warns if another tab overwrote the shared key.
#[derive(PartialEq)]
pub struct Draft<T: 'static> {
    name: Signal<String>,
    value: Signal<Option<T>>,
}

// Manual impls because `#[derive(Clone, Copy)]` would require `T: Copy`.
impl<T> Clone for Draft<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Draft<T> {}

pub fn use_draft<T: Serialize + DeserializeOwned + Clone + PartialEq + 'static>(
    name: impl FnOnce() -> String,
) -> Draft<T> {
    let name = use_signal(|| format!("draft:{}", name()));
    let value = use_signal(|| stored(&name.peek()));
    let draft = Draft { name, value };
    let warns = move |()| {
        let Some(mine) = &*draft.value.peek() else {
            return false;
        };
        // Warn before unload if another tab overwrote this key in `localStorage`.
        let other = stored::<T>(&draft.name.peek()).is_some_and(|stored| stored != *mine);
        if !other {
            draft.keep(mine);
        }
        other
    };
    platform::use_leave_warning(move || draft.is_some(), warns);
    // Persist on unmount (SPA navigation); another tab keeps its in-memory copy and warns on unload.
    use_drop(move || {
        if let Some(mine) = &*draft.value.peek() {
            draft.keep(mine);
        }
    });
    draft
}

/// Forgets the stored draft of a page that is gone, unless it is no longer the one that `is_done`.
pub fn forget_draft<T: DeserializeOwned>(name: &str, is_done: impl FnOnce(&T) -> bool) {
    let name = format!("draft:{name}");
    if stored(&name).is_some_and(|kept| is_done(&kept)) {
        platform::forget(&name);
    }
}

fn stored<T: DeserializeOwned>(name: &str) -> Option<T> {
    // Discard drafts from incompatible schemas instead of failing.
    serde_json::from_str(&platform::stored(name)?).ok()
}

impl<T: Serialize + DeserializeOwned + Clone + PartialEq + 'static> Draft<T> {
    fn keep(self, value: &T) {
        let text = serde_json::to_string(value).expect("a draft serializes to JSON");
        platform::store(&self.name.peek(), &text);
    }

    pub fn get(self) -> Option<T> {
        self.value.read().clone()
    }

    pub fn peek(self) -> Option<T> {
        self.value.peek().clone()
    }

    pub fn is_some(self) -> bool {
        self.value.read().is_some()
    }

    pub fn set(mut self, value: T) {
        self.keep(&value);
        self.value.set(Some(value));
    }

    /// Clears `localStorage` only if it still holds this tab's draft, leaving another tab's draft intact.
    pub fn clear(mut self) {
        let mine = self.value.take();
        if mine.is_some() && stored(&self.name.peek()) == mine {
            platform::forget(&self.name.peek());
        }
    }
}

#[component]
pub fn TextBox(
    label: String,
    text: String,
    save: String,
    calls: Calls,
    #[props(default)] placeholder: String,
    #[props(default)] focus: bool,
    oninput: EventHandler<String>,
    onsave: EventHandler,
    onleave: EventHandler,
    children: Element,
) -> Element {
    let first = use_hook(|| text);
    let attaching = use_attaching(calls);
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
            Typed {
                label,
                first,
                placeholder,
                focus,
                attaching,
                oninput,
                onkeydown,
            }
            Failure { calls }
            div { class: "actions",
                AttachButton { attaching }
                {children}
                button {
                    r#type: "button",
                    class: "main",
                    disabled: calls.busy(),
                    onclick: move |_| onsave.call(()),
                    if calls.busy() && !attaching.is_busy() {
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

/// Holds its own text from `first` on: a new value from outside would take the caret and the
/// browser's undo away. `caret` is a place in `first`, in bytes.
#[component]
pub fn Typed(
    label: String,
    first: String,
    placeholder: String,
    focus: bool,
    #[props(default)] class: &'static str,
    caret: Option<usize>,
    attaching: Attaching,
    oninput: EventHandler<String>,
    onkeydown: EventHandler<KeyboardEvent>,
) -> Element {
    let mut field = use_signal(|| None::<Rc<MountedData>>);
    let caret = use_hook(|| caret.map(|caret| units(&first, caret)));
    let edit = move |edit: &dyn Fn(&str, Range<usize>) -> Option<Edit>| {
        let field = field.peek().clone();
        field.is_some_and(|field| apply(&field, edit))
    };
    rsx! {
        textarea {
            class,
            "aria-label": "{label}",
            initial_value: "{first}",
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
                    && let Some(help) = Help::of(&event)
                    && edit(&|text, selected| help.edit(text, selected))
                {
                    event.prevent_default();
                } else {
                    onkeydown.call(event);
                }
            },
        }
    }
}

pub fn is_system(event: &KeyboardEvent) -> bool {
    let system = Modifiers::CONTROL | Modifiers::META;
    event.modifiers().intersects(system)
}

/// What a key does for a person who writes Markdown.
#[derive(Clone, Copy)]
enum Help {
    Bold,
    Italic,
    Link,
    NextItem,
}

impl Help {
    fn of(event: &KeyboardEvent) -> Option<Self> {
        if event
            .modifiers()
            .intersects(Modifiers::ALT | Modifiers::SHIFT)
        {
            return None;
        }
        match event.key() {
            Key::Enter if !is_system(event) => Some(Self::NextItem),
            Key::Character(key) if is_system(event) => match key.to_lowercase().as_str() {
                "b" => Some(Self::Bold),
                "i" => Some(Self::Italic),
                "k" => Some(Self::Link),
                _ => None,
            },
            _ => None,
        }
    }

    fn edit(self, text: &str, selected: Range<usize>) -> Option<Edit> {
        match self {
            Self::Bold => Some(wrapped(text, selected, "**")),
            Self::Italic => Some(wrapped(text, selected, "*")),
            Self::Link => Some(linked(text, selected)),
            Self::NextItem if selected.is_empty() => next_item(text, selected.start),
            Self::NextItem => None,
        }
    }
}

/// A change to the text of a box. The places are in bytes.
#[derive(Debug, PartialEq)]
struct Edit {
    replaced: Range<usize>,
    with: String,
    /// In the text after the change.
    selected: Range<usize>,
}

fn wrapped(text: &str, selected: Range<usize>, mark: &str) -> Edit {
    let start = selected.start + mark.len();
    Edit {
        with: format!("{mark}{}{mark}", &text[selected.clone()]),
        selected: start..start + selected.len(),
        replaced: selected,
    }
}

/// Selects what is missing: the words, or else the address.
fn linked(text: &str, selected: Range<usize>) -> Edit {
    let words = selected.start + 1..selected.end + 1;
    let address = words.end + 2;
    Edit {
        with: format!("[{}](url)", &text[selected.clone()]),
        selected: if words.is_empty() {
            words
        } else {
            address..address + 3
        },
        replaced: selected,
    }
}

/// Makes the selected words a link to `url`. An address over an address only replaces it.
fn pasted_over(text: &str, selected: Range<usize>, url: &str) -> Option<Edit> {
    let words = &text[selected.clone()];
    if words.trim().is_empty() || words.contains('\n') || is_url(words) {
        return None;
    }
    let with = format!("[{words}]({url})");
    let end = selected.start + with.len();
    Some(Edit {
        replaced: selected,
        with,
        selected: end..end,
    })
}

fn is_url(text: &str) -> bool {
    let has_scheme = text.starts_with("https://") || text.starts_with("http://");
    has_scheme && !text.contains(char::is_whitespace)
}

/// Goes on with the list of the line at `caret`, or ends the list when the item is empty.
fn next_item(text: &str, caret: usize) -> Option<Edit> {
    let start = text[..caret].rfind('\n').map_or(0, |at| at + 1);
    let end = text[caret..].find('\n').map_or(text.len(), |at| caret + at);
    let line = &text[start..end];
    let (length, next) = marker(line)?;
    if caret < start + length {
        return None;
    }
    if line[length..].trim().is_empty() {
        return Some(Edit {
            replaced: start..end,
            with: String::new(),
            selected: start..start,
        });
    }
    let with = format!("\n{next}");
    let after = caret + with.len();
    Some(Edit {
        replaced: caret..caret,
        with,
        selected: after..after,
    })
}

/// The length of the list marker that `line` begins with, and the marker of the item after it.
fn marker(line: &str) -> Option<(usize, String)> {
    let item = line.trim_start_matches([' ', '\t']);
    let indent = &line[..line.len() - item.len()];
    let digits = item.bytes().take_while(u8::is_ascii_digit).count();
    let sign = item[digits..].chars().next()?;
    let next = match digits {
        0 if "-*+".contains(sign) => sign.to_string(),
        1.. if ".)".contains(sign) => {
            let number = item[..digits].parse::<u32>().ok()?.checked_add(1)?;
            format!("{number}{sign}")
        }
        _ => return None,
    };
    let content = item[digits + 1..].strip_prefix(' ')?;
    let has_box = ["[ ] ", "[x] ", "[X] "]
        .iter()
        .any(|mark| content.starts_with(mark));
    let (length, mark) = if has_box { (4, "[ ] ") } else { (0, "") };
    let length = indent.len() + digits + 2 + length;
    Some((length, format!("{indent}{next} {mark}")))
}

/// The browser counts places in a text in UTF-16 units.
fn units(text: &str, bytes: usize) -> u32 {
    let units = text[..bytes].encode_utf16().count();
    u32::try_from(units).expect("a box holds at most 100,000 characters")
}

fn bytes(text: &str, units: u32) -> usize {
    let mut left = usize::try_from(units).unwrap_or(usize::MAX);
    let after = text.char_indices().find(|(_, letter)| {
        let is_after = left == 0;
        left = left.saturating_sub(letter.len_utf16());
        is_after
    });
    after.map_or(text.len(), |(at, _)| at)
}

/// Edits as a person who types does, so that the browser can undo it and the box fires `input`.
fn apply(field: &MountedData, edit: &dyn Fn(&str, Range<usize>) -> Option<Edit>) -> bool {
    let Some(area) = TextArea::of(field) else {
        return false;
    };
    let text = area.text();
    let Some(selected) = area.selected() else {
        return false;
    };
    let selected = bytes(&text, selected.start)..bytes(&text, selected.end);
    let Some(edit) = edit(&text, selected) else {
        return false;
    };
    let select = |text: &str, range: &Range<usize>| {
        area.select(units(text, range.start)..units(text, range.end));
    };
    select(&text, &edit.replaced);
    platform::type_into(field, &edit.with);
    // The box can hold less than was typed into it, because of `maxlength`.
    let now = area.text();
    if edit.selected.end <= now.len() {
        select(&now, &edit.selected);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `text` has `|` at both ends of what is selected.
    fn after(text: &str, edit: impl Fn(&str, Range<usize>) -> Option<Edit>) -> Option<String> {
        let mut parts = text.split('|');
        let mut part = || parts.next().unwrap_or_default();
        let (before, selected, rest) = (part(), part(), part());
        let whole = format!("{before}{selected}{rest}");
        let edit = edit(&whole, before.len()..before.len() + selected.len())?;
        let mut whole = whole;
        whole.replace_range(edit.replaced, &edit.with);
        whole.insert(edit.selected.end, '|');
        whole.insert(edit.selected.start, '|');
        Some(whole)
    }

    #[test]
    fn a_key_marks_what_is_selected() {
        let with = |help: Help, text| after(text, |text, selected| help.edit(text, selected));
        let marked = |help, text| with(help, text).unwrap();
        assert_eq!(marked(Help::Bold, "a |ü b| c"), "a **|ü b|** c");
        assert_eq!(marked(Help::Italic, "a || c"), "a *||* c");
        assert_eq!(marked(Help::Link, "see |this|"), "see [this](|url|)");
        assert_eq!(marked(Help::Link, "see ||"), "see [||](url)");
        assert_eq!(with(Help::NextItem, "- a|b|"), None);
    }

    #[test]
    fn an_address_pasted_over_words_makes_a_link() {
        let url = "https://a.test/x";
        let paste = |text| after(text, |text, selected| pasted_over(text, selected, url));
        assert_eq!(
            paste("see |this| now").unwrap(),
            "see [this](https://a.test/x)|| now"
        );
        for alone in ["see ||", "|http://b.test|", "|two\nlines|"] {
            assert_eq!(paste(alone), None, "{alone}");
        }
        assert!(!is_url("https://a.test and more"));
        assert!(!is_url("javascript:x"));
    }

    #[test]
    fn enter_goes_on_with_a_list_and_ends_it() {
        let enter = |text| after(text, |text, selected| next_item(text, selected.start));
        for (text, expected) in [
            ("- a||", "- a\n- ||"),
            ("x\n  * a||b", "x\n  * a\n  * ||b"),
            ("9. a||\nz", "9. a\n10. ||\nz"),
            ("- [x] a||", "- [x] a\n- [ ] ||"),
            ("- a\n- ||", "- a\n||"),
            ("- [ ] ||\nz", "||\nz"),
        ] {
            assert_eq!(enter(text).as_deref(), Some(expected), "{text}");
        }
        for plain in ["a||", "||- a", "-a||", "1.5||", "**b**||", "||"] {
            assert_eq!(enter(plain), None, "{plain}");
        }
    }

    #[test]
    fn places_are_the_same_in_both_counts() {
        let text = "aü😀b";
        for (at, _) in text.char_indices().chain([(text.len(), ' ')]) {
            assert_eq!(bytes(text, units(text, at)), at);
        }
        assert_eq!(bytes(text, 99), text.len());
    }
}
