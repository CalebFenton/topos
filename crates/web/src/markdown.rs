//! Untrusted Markdown rendered directly to Dioxus elements (never raw HTML).
//! Only `http`, `https`, `mailto`, and Topos `/files/` links are live; external
//! images render as links so third-party hosts cannot track readers.

use std::ops::Range;
use std::str::FromStr as _;

use dioxus::prelude::*;
use pulldown_cmark::{
    Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TextMergeWithOffset,
};
use topos_api::{File, FileId, ObjectKind, Op, Piece, pieces};

use crate::issue_details::Details;
use crate::issue_link::{IssueRef, UserRef};
use crate::platform;
use crate::route::Route;
use crate::session::Workspace;

/// Caps nesting depth so hostile Markdown cannot exhaust the stack.
const DEEPEST: usize = 32;

const OPTIONS: Options = Options::ENABLE_TABLES
    .union(Options::ENABLE_STRIKETHROUGH)
    .union(Options::ENABLE_TASKLISTS);

/// `ontoggle` gets the place of a clicked task box among those of the text, for [`toggled`].
/// `has_places` puts on each block, as `data-at`, the byte of `text` that it begins at.
#[component]
pub fn Markdown(
    text: String,
    ontoggle: Option<EventHandler<usize>>,
    #[props(default)] has_places: bool,
) -> Element {
    let workspace: Workspace = use_context();
    let page = Page {
        home: platform::server(),
        workspace: workspace.slug(),
        ontoggle,
        has_places,
    };
    rsx! {
        div { class: "markdown", dir: "auto",
            for part in draw(&text, &page) {
                {part}
            }
        }
    }
}

/// `text` with its task box number `nth` ticked, or cleared.
pub fn toggled(text: &str, nth: usize) -> Option<String> {
    let events = Parser::new_ext(text, OPTIONS).into_offset_iter();
    let mut boxes = events.filter_map(|(event, place)| match event {
        Event::TaskListMarker(is_done) => Some((is_done, place)),
        _ => None,
    });
    let (is_done, place) = boxes.nth(nth)?;
    let mark = place.start + text[place].find('[')? + 1;
    let mut text = text.to_owned();
    text.replace_range(mark..=mark, if is_done { " " } else { "x" });
    Some(text)
}

struct Page {
    home: String,
    workspace: String,
    ontoggle: Option<EventHandler<usize>>,
    has_places: bool,
}

fn draw(text: &str, page: &Page) -> Vec<Element> {
    let mut drawing = Drawing {
        page,
        words: String::new(),
        open: Vec::new(),
        too_deep: 0,
        boxes: 0,
        done: Vec::new(),
    };
    let events = Parser::new_ext(text, OPTIONS).into_offset_iter();
    for (event, place) in TextMergeWithOffset::new(events) {
        drawing.take(event, &place);
    }
    drawing.done
}

struct Drawing<'a> {
    page: &'a Page,
    /// Plain alt text accumulated while inside `Tag::Image`.
    words: String,
    open: Vec<(Tag<'a>, Vec<Element>)>,
    too_deep: usize,
    /// Task boxes drawn so far.
    boxes: usize,
    done: Vec<Element>,
}

impl<'a> Drawing<'a> {
    /// Exhaustive match so new `pulldown_cmark` events fail to compile instead of bypassing sanitization.
    fn take(&mut self, event: Event<'a>, place: &Range<usize>) {
        let at = self.page.has_places.then_some(place.start);
        match event {
            Event::Start(_) if self.open.len() == DEEPEST => self.too_deep += 1,
            Event::Start(tag) => {
                if matches!(tag, Tag::Image { .. }) {
                    self.words.clear();
                }
                self.open.push((tag, Vec::new()));
            }
            Event::End(_) if self.too_deep > 0 => self.too_deep -= 1,
            Event::End(_) => {
                if let Some((tag, parts)) = self.open.pop() {
                    let drawn = self.close(tag, parts, at);
                    self.push(drawn);
                }
            }
            Event::Text(text) if self.is_literal() => {
                self.words.push_str(&text);
                self.push(rsx! { "{text}" });
            }
            Event::Text(text) => {
                for piece in pieces(&text) {
                    self.piece(&piece);
                }
            }
            Event::Code(text) => {
                self.words.push_str(&text);
                self.push(rsx! {
                    code { "{text}" }
                });
            }
            // Render raw HTML (including comments) as visible text so hidden agent-readable
            // text stays visible; the remaining variants are disabled in `Options`.
            Event::Html(text)
            | Event::InlineHtml(text)
            | Event::InlineMath(text)
            | Event::DisplayMath(text)
            | Event::FootnoteReference(text) => self.push(rsx! {
                span { class: "raw", "{text}" }
            }),
            // Treat soft breaks as `<br>` (GitHub comment convention).
            Event::SoftBreak | Event::HardBreak => self.push(rsx! { br {} }),
            Event::Rule => self.push(rsx! { hr { "data-at": at } }),
            Event::TaskListMarker(done) => self.task_box(done),
        }
    }

    fn push(&mut self, part: Element) {
        let parts = self.open.last_mut().map(|(_, parts)| parts);
        parts.unwrap_or(&mut self.done).push(part);
    }

    fn task_box(&mut self, done: bool) {
        let (nth, ontoggle) = (self.boxes, self.page.ontoggle);
        self.boxes += 1;
        self.push(match ontoggle {
            Some(ontoggle) => rsx! {
                input {
                    r#type: "checkbox",
                    checked: done,
                    onclick: move |event| event.stop_propagation(),
                    onchange: move |_| ontoggle.call(nth),
                }
            },
            None => rsx! {
                input { r#type: "checkbox", checked: done, disabled: true }
            },
        });
    }

    fn is_in(&self, wanted: impl Fn(&Tag) -> bool) -> bool {
        self.open.iter().any(|(tag, _)| wanted(tag))
    }

    fn is_literal(&self) -> bool {
        self.is_in(|tag| {
            matches!(
                tag,
                Tag::CodeBlock(_) | Tag::Link { .. } | Tag::Image { .. }
            )
        })
    }

    fn piece(&mut self, piece: &Piece) {
        let part = match *piece {
            Piece::Text(text) => rsx! { "{text}" },
            Piece::Key(key) => rsx! {
                IssueRef { written: key }
            },
            Piece::Mention(name) => rsx! {
                UserRef { written: name }
            },
            Piece::Url(url) => link(url, self.page, vec![rsx! { "{url}" }]),
        };
        self.push(part);
    }

    fn close(&self, tag: Tag, parts: Vec<Element>, at: Option<usize>) -> Element {
        let parts = rsx! {
            for part in parts {
                {part}
            }
        };
        match tag {
            Tag::Paragraph => rsx! {
                p { "data-at": at, {parts} }
            },
            Tag::Heading { level, .. } => heading(level, parts, at),
            Tag::BlockQuote(_) => rsx! {
                blockquote { "data-at": at, {parts} }
            },
            Tag::CodeBlock(kind) => {
                let language = match &kind {
                    CodeBlockKind::Fenced(language) => language.as_ref(),
                    CodeBlockKind::Indented => "",
                };
                rsx! {
                    pre { tabindex: 0, "data-language": "{language}", "data-at": at,
                        code { {parts} }
                    }
                }
            }
            Tag::HtmlBlock => rsx! {
                p { "data-at": at, {parts} }
            },
            Tag::List(None) => rsx! {
                ul { "data-at": at, {parts} }
            },
            Tag::List(Some(first)) => rsx! {
                ol { start: "{first}", "data-at": at, {parts} }
            },
            Tag::Item => rsx! {
                li { "data-at": at, {parts} }
            },
            Tag::Table(_) => rsx! {
                div { class: "table", tabindex: 0, "data-at": at,
                    table { {parts} }
                }
            },
            Tag::TableHead => rsx! {
                thead {
                    tr { {parts} }
                }
            },
            Tag::TableRow => rsx! {
                tr { {parts} }
            },
            Tag::TableCell => self.cell(parts),
            Tag::Emphasis => rsx! {
                em { {parts} }
            },
            Tag::Strong => rsx! {
                strong { {parts} }
            },
            Tag::Strikethrough => rsx! {
                s { {parts} }
            },
            Tag::Link { dest_url, .. } => link(&dest_url, self.page, vec![parts]),
            Tag::Image { dest_url, .. } => self.picture(&dest_url, parts),
            // The options leave these out.
            Tag::FootnoteDefinition(_)
            | Tag::DefinitionList
            | Tag::DefinitionListTitle
            | Tag::DefinitionListDefinition
            | Tag::Superscript
            | Tag::Subscript
            | Tag::MetadataBlock(_) => parts,
        }
    }

    fn picture(&self, url: &str, parts: Element) -> Element {
        // HTML forbids nested `<a>` elements.
        let linked = self.is_in(|tag| matches!(tag, Tag::Link { .. }));
        if let Some(file) = File::named_by(url) {
            return rsx! {
                Picture {
                    key: "{file}",
                    file,
                    address: File::address(file, &self.page.workspace),
                    words: self.words.clone(),
                    links: !linked,
                }
            };
        }
        if linked {
            return parts;
        }
        let words = rsx! {
            "Image: "
            {parts}
        };
        link(url, self.page, vec![words])
    }

    fn cell(&self, parts: Element) -> Element {
        let row = self.open.last();
        let column = row.map_or(0, |(_, cells)| cells.len());
        let align = self.open.iter().rev().find_map(|(tag, _)| match tag {
            Tag::Table(columns) => columns.get(column),
            _ => None,
        });
        let class = match align {
            Some(Alignment::Right) => "right",
            Some(Alignment::Center) => "center",
            Some(Alignment::Left | Alignment::None) | None => "",
        };
        if matches!(row, Some((Tag::TableHead, _))) {
            rsx! {
                th { class, {parts} }
            }
        } else {
            rsx! {
                td { class, {parts} }
            }
        }
    }
}

/// Shifts Markdown headings below the page's own `<h1>` and `<h2>`.
fn heading(level: HeadingLevel, parts: Element, at: Option<usize>) -> Element {
    match level {
        HeadingLevel::H1 => rsx! {
            h3 { class: "first", "data-at": at, {parts} }
        },
        HeadingLevel::H2 => rsx! {
            h3 { "data-at": at, {parts} }
        },
        HeadingLevel::H3 => rsx! {
            h4 { "data-at": at, {parts} }
        },
        HeadingLevel::H4 | HeadingLevel::H5 | HeadingLevel::H6 => rsx! {
            h5 { "data-at": at, {parts} }
        },
    }
}

fn link(url: &str, page: &Page, words: Vec<Element>) -> Element {
    let words = rsx! {
        for part in words {
            {part}
        }
    };
    let file = File::named_by(url).map(|file| File::address(file, &page.workspace));
    let Some(url) = file.or_else(|| live(url)) else {
        return words;
    };
    let path = url
        .strip_prefix(&page.home)
        .filter(|path| path.starts_with('/'));
    if let Some(route) = path.and_then(|path| Route::from_str(path).ok())
        && !matches!(route, Route::NotFound { .. })
    {
        return rsx! {
            Link { to: route, {words} }
        };
    }
    rsx! {
        a {
            href: "{url}",
            title: "{url}",
            target: "_blank",
            rel: "noopener noreferrer nofollow",
            {words}
        }
    }
}

/// Watches `details.history` for the trash because an already-loaded `<img>`
/// stays cached in the DOM until navigation.
#[component]
fn Picture(file: FileId, address: String, words: String, links: bool) -> Element {
    let mut failed = use_signal(|| false);
    let details: Option<Details> = try_use_context();
    let deleted = use_memo(move || {
        details.is_some_and(|details| {
            let history = details.history.read();
            let mut files = history
                .iter()
                .rev()
                .filter(|row| row.object == ObjectKind::File);
            let last = files.find(|row| row.id == file.0);
            last.is_some_and(|last| matches!(last.op, Op::Trash | Op::Delete))
        })
    });
    use_effect(move || {
        // A file that somebody brought back loads again.
        if !deleted() && *failed.peek() {
            failed.set(false);
        }
    });
    let picture = rsx! {
        if failed() || deleted() {
            "Image: {words}"
        } else {
            img {
                src: "{address}",
                alt: "{words}",
                loading: "lazy",
                onerror: move |_| failed.set(true),
            }
        }
    };
    if !links {
        return picture;
    }
    rsx! {
        a {
            href: "{address}",
            title: "{words}",
            target: "_blank",
            rel: "noopener noreferrer nofollow",
            {picture}
        }
    }
}

/// Strips control characters before checking the scheme (`java\tscript:` executes in browsers).
pub fn live(url: &str) -> Option<String> {
    let url: String = url.chars().filter(|c| !c.is_control()).collect();
    let url = url.trim();
    let (scheme, _) = url.split_once(':')?;
    let known = ["http", "https", "mailto"];
    known
        .iter()
        .any(|known| scheme.eq_ignore_ascii_case(known))
        .then(|| url.to_owned())
}

#[cfg(test)]
mod tests;
