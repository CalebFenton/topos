//! What the keys and the clipboard do for a person who writes Markdown.

use std::ops::Range;

use dioxus::prelude::*;

use crate::platform::{self, TextArea};

pub fn is_system(event: &KeyboardEvent) -> bool {
    let system = Modifiers::CONTROL | Modifiers::META;
    event.modifiers().intersects(system)
}

/// What a key does for a person who writes Markdown.
#[derive(Clone, Copy)]
pub enum MarkdownShortcut {
    Bold,
    Italic,
    Link,
    NextItem,
}

impl MarkdownShortcut {
    pub fn of(event: &KeyboardEvent) -> Option<Self> {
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

    pub fn edit(self, text: &str, selected: Range<usize>) -> Option<Edit> {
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
pub struct Edit {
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
pub fn pasted_over(text: &str, selected: Range<usize>, url: &str) -> Option<Edit> {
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

pub fn is_url(text: &str) -> bool {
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
pub fn units(text: &str, bytes: usize) -> u32 {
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
pub fn apply(field: &MountedData, edit: &dyn Fn(&str, Range<usize>) -> Option<Edit>) -> bool {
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
    let select = |text: &str, range| {
        if let Some(range) = in_units(text, range) {
            area.select(range);
        }
    };
    select(&text, edit.replaced);
    platform::type_into(field, &edit.with);
    select(&area.text(), edit.selected);
    true
}

/// `None` when the range is no part of the text. The box can hold less than was typed into it,
/// because of `maxlength`, and then a place after the edit can be in the middle of a letter.
fn in_units(text: &str, range: Range<usize>) -> Option<Range<u32>> {
    text.get(range.clone())?;
    Some(units(text, range.start)..units(text, range.end))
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
        let with =
            |help: MarkdownShortcut, text| after(text, |text, selected| help.edit(text, selected));
        let marked = |help, text| with(help, text).unwrap();
        assert_eq!(marked(MarkdownShortcut::Bold, "a |ü b| c"), "a **|ü b|** c");
        assert_eq!(marked(MarkdownShortcut::Italic, "a || c"), "a *||* c");
        assert_eq!(
            marked(MarkdownShortcut::Link, "see |this|"),
            "see [this](|url|)"
        );
        assert_eq!(marked(MarkdownShortcut::Link, "see ||"), "see [||](url)");
        assert_eq!(with(MarkdownShortcut::NextItem, "- a|b|"), None);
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
    fn a_place_that_a_full_box_did_not_take_in_is_none() {
        // Bold over the "a" of a full box, which had room for one letter of `**a**`.
        let edit = MarkdownShortcut::Bold.edit("a€", 0..1).unwrap();
        assert_eq!(in_units("**a**€", edit.selected.clone()), Some(2..3));
        assert_eq!(in_units("*€", edit.selected.clone()), None);
        assert_eq!(in_units("*", edit.selected), None);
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
