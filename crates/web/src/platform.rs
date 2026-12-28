//! Browser-specific DOM and Web API calls, isolated here for portability.

mod events;

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::sync::LazyLock;
use std::time::Duration;

use dioxus::html::FileData;
use dioxus::prelude::*;
use dioxus::web::{WebEventExt as _, WebFileData};
use jiff::tz::{Offset, TimeZone};
use jiff::{Timestamp, civil};
use topos_api::filter::Clock;
use wasm_bindgen::JsCast as _;
use web_sys::{
    ClipboardEvent, Element, File, FileReader, HtmlDialogElement, HtmlDocument, HtmlElement,
    HtmlTextAreaElement, ScrollIntoViewOptions, ScrollLogicalPosition, Window,
};

use crate::shell::PAGE;
pub use events::{Held, online, use_hidden, use_keys, use_leave_warning, use_offline};

pub const ICON: Asset = asset!("/assets/favicon.svg");
const UNREAD_ICON: Asset = asset!("/assets/favicon-unread.svg");

thread_local! {
    /// The page's own title, and the unread inbox items counted in front of it.
    static TITLE: RefCell<(String, usize)> = const { RefCell::new((String::new(), 0)) };
    /// How many parts of the page hold work that leaving would lose.
    static HELD: Cell<usize> = const { Cell::new(0) };
    /// How many modal dialogs are open.
    static DIALOGS: Cell<usize> = const { Cell::new(0) };
}

fn window() -> Window {
    web_sys::window().expect("the page runs in a window")
}

pub fn server() -> String {
    window().location().origin().unwrap_or_default()
}

pub fn open(path: &str) {
    _ = window().location().assign(path);
}

pub fn reload() {
    _ = window().location().reload();
}

/// Shortest time between two reloads that nobody asked for. A server that stays ahead of the page
/// after one must not make the page reload for ever.
const RELOADS_APART: f64 = 10.0 * 60.0 * 1000.0;
const RELOADED: &str = "reloaded";

/// Reloads when that takes nothing from the person: no unsent text or edit, no open dialog or
/// menu, and no field with the focus.
pub fn reload_unnoticed() {
    let page = window().document();
    let is_idle = page.is_some_and(|page| {
        let busy = page.query_selector("dialog[open], :popover-open, :is(input, textarea):focus");
        busy.is_ok_and(|busy| busy.is_none())
    });
    let last = stored(RELOADED).and_then(|at| at.parse::<f64>().ok());
    let now = js_sys::Date::now();
    let is_first = last.is_none_or(|last| now - last > RELOADS_APART);
    if is_idle && is_first && HELD.get() == 0 {
        store(RELOADED, &now.to_string());
        reload();
    }
}

/// Sets the `color-scheme` of the page, which every `light-dark()` color follows.
pub fn set_color_scheme(scheme: &str) {
    let root = window().document().and_then(|page| page.document_element());
    if let Some(root) = root.and_then(|root| root.dyn_into::<HtmlElement>().ok()) {
        _ = root.style().set_property("color-scheme", scheme);
    }
}

pub fn stored(name: &str) -> Option<String> {
    window().local_storage().ok()??.get_item(name).ok()?
}

pub fn forget(name: &str) {
    if let Ok(Some(storage)) = window().local_storage() {
        _ = storage.remove_item(name);
    }
}

pub fn store(name: &str, value: &str) {
    if let Ok(Some(storage)) = window().local_storage() {
        _ = storage.set_item(name, value);
    }
}

/// True on macOS, iOS and iPadOS, where shortcuts have signs of their own.
pub fn is_apple() -> bool {
    static APPLE: LazyLock<bool> = LazyLock::new(|| {
        let navigator = window().navigator();
        let names = [navigator.platform(), navigator.user_agent()];
        let is_apple = |name: &str| ["Mac", "iPhone", "iPad"].iter().any(|os| name.contains(os));
        names.into_iter().flatten().any(|name| is_apple(&name))
    });
    *APPLE
}

pub async fn copy(text: &str) -> bool {
    let written = window().navigator().clipboard().write_text(text);
    wasm_bindgen_futures::JsFuture::from(written).await.is_ok()
}

pub fn local_day(at: Timestamp) -> civil::Date {
    local(at).date()
}

pub fn local(at: Timestamp) -> civil::DateTime {
    let date = js_sys::Date::new(&at.to_string().into());
    #[expect(
        clippy::cast_possible_truncation,
        reason = "less than a day of minutes"
    )]
    let seconds = date.get_timezone_offset() as i32 * -60;
    let offset = Offset::from_seconds(seconds).unwrap_or(Offset::UTC);
    TimeZone::fixed(offset).to_datetime(at)
}

fn element(id: &str) -> Option<HtmlElement> {
    window().document()?.get_element_by_id(id)?.dyn_into().ok()
}

pub fn corner(id: &str) -> Option<(f64, f64)> {
    let place = element(id)?.get_bounding_client_rect();
    let (_, height) = size();
    (0.0..height)
        .contains(&place.top())
        .then(|| (place.left(), place.bottom()))
}

pub fn focus(id: &str) {
    if let Some(element) = element(id) {
        _ = element.focus();
    }
}

/// Whether a dialog covers the page. The focus does not say so: it can fall back to the page.
pub fn has_open_dialog() -> bool {
    DIALOGS.get() > 0
}

/// A dialog on the page, and where the focus was before it.
pub struct OpenDialog {
    dialog: HtmlDialogElement,
    opener: Option<HtmlElement>,
    address: String,
}

fn address() -> String {
    window().location().href().unwrap_or_default()
}

impl OpenDialog {
    pub fn show(dialog: &MountedData) -> Option<Self> {
        let dialog = dialog.downcast::<Element>()?.clone();
        let dialog = dialog.dyn_into::<HtmlDialogElement>().ok()?;
        let opener = window().document()?.active_element();
        dialog.show_modal().ok()?;
        DIALOGS.set(DIALOGS.get() + 1);
        Some(Self {
            dialog,
            opener: opener.and_then(|opener| opener.dyn_into().ok()),
            address: address(),
        })
    }

    /// Call it while the dialog is still on the page: then the browser gives the focus back.
    /// The dialog below it gets the focus, or else the page itself, when the address has changed, or
    /// when the opener leaves the page together with the dialog.
    pub fn close(self) {
        DIALOGS.set(DIALOGS.get() - 1);
        self.dialog.close();
        if self.address != address() {
            leave_field();
        }
        wasm_bindgen_futures::spawn_local(async move {
            let Some(page) = window().document() else {
                return;
            };
            let active = page.active_element();
            if active.is_some_and(|active| active.tag_name() != "BODY") {
                return;
            }
            if let Some(below) = last_open_dialog(&page) {
                _ = below.focus();
                return;
            }
            let has_lost_opener = self.opener.is_some_and(|opener| !opener.is_connected());
            let list = || {
                let list = page.query_selector(".scroller").ok()?;
                list.filter(|_| has_lost_opener)?.dyn_into().ok()
            };
            if let Some(element) = element(PAGE).or_else(list) {
                _ = element.focus();
            }
        });
    }
}

/// The first control of the dialog that was opened last.
fn last_open_dialog(page: &web_sys::Document) -> Option<HtmlElement> {
    let open = page.query_selector_all("dialog[open]").ok()?;
    let last = open.item(open.length().checked_sub(1)?)?;
    let last = last.dyn_into::<Element>().ok()?;
    let control = last.query_selector("input, textarea, button").ok()?;
    control.unwrap_or(last).dyn_into().ok()
}

pub fn write_in(id: &str) {
    let found = element(id).and_then(|e| e.query_selector("textarea").ok()?);
    if let Some(text) = found.and_then(|e| e.dyn_into::<HtmlElement>().ok()) {
        _ = text.focus();
    }
}

pub fn step_line(down: bool) {
    let page = window().document();
    let lines = page.and_then(|page| {
        let of_a_line = "main .lines > .item > :is(a, button:not(.star))";
        page.query_selector_all(of_a_line).ok()
    });
    let Some(lines) = lines else { return };
    let line = |place: u32| lines.item(place)?.dyn_into::<HtmlElement>().ok();
    let here = (0..lines.length())
        .find(|place| line(*place).is_some_and(|line| line.matches(":focus").unwrap_or(false)));
    let next = match here {
        Some(here) if down => Some(here + 1),
        Some(here) => here.checked_sub(1),
        None => Some(0),
    };
    if let Some(next) = next.and_then(line) {
        _ = next.focus();
    }
}

pub fn has_focus() -> bool {
    let document = window().document();
    document.is_some_and(|document| document.has_focus().unwrap_or(false))
}

/// Writes over what is selected. Uses `execCommand` so the textarea fires `input` and preserves
/// browser undo history.
pub fn type_into(field: &MountedData, text: &str) {
    let page = window().document();
    let page = page.and_then(|page| page.dyn_into::<HtmlDocument>().ok());
    if let Some(field) = field.downcast::<Element>()
        && let Some(field) = field.dyn_ref::<HtmlElement>()
        && let Some(page) = page
    {
        _ = field.focus();
        _ = if text.is_empty() {
            page.exec_command("delete")
        } else {
            page.exec_command_with_show_ui_and_value("insertText", false, text)
        };
    }
}

/// A mounted `<textarea>`. The browser counts places in its text in UTF-16 units.
pub struct TextArea(HtmlTextAreaElement);

impl TextArea {
    pub fn of(field: &MountedData) -> Option<Self> {
        let field = field.downcast::<Element>()?.clone();
        field.dyn_into().ok().map(Self)
    }

    pub fn text(&self) -> String {
        self.0.value()
    }

    pub fn selected(&self) -> Option<Range<u32>> {
        Some(self.0.selection_start().ok()??..self.0.selection_end().ok()??)
    }

    pub fn select(&self, range: Range<u32>) {
        _ = self.0.set_selection_range(range.start, range.end);
    }
}

/// Whether the focus goes from one part to another of the element that `within` selects.
pub fn stays_in(event: &FocusData, within: &str) -> bool {
    let to = event.try_as_web_event();
    let to = to.and_then(|event| event.related_target()?.dyn_into::<Element>().ok());
    to.is_some_and(|to| to.closest(within).is_ok_and(|found| found.is_some()))
}

fn clicked(event: &MouseData) -> Option<Element> {
    event.try_as_web_event()?.target()?.dyn_into().ok()
}

/// Whether the click was on something that acts by itself.
pub fn is_on_control(event: &MouseData) -> bool {
    let control = clicked(event).and_then(|on| on.closest("a, button, input").ok()?);
    control.is_some()
}

/// The value of the attribute `name` on what was clicked, or on the nearest element around it.
pub fn clicked_attribute(event: &MouseData, name: &str) -> Option<String> {
    let holder = clicked(event)?.closest(&format!("[{name}]")).ok()??;
    holder.get_attribute(name)
}

pub fn click(element: &MountedData) {
    if let Some(element) = element.downcast::<Element>()
        && let Some(element) = element.dyn_ref::<HtmlElement>()
    {
        element.click();
    }
}

fn pasted(event: &ClipboardData) -> Option<web_sys::DataTransfer> {
    let event = event.try_as_web_event()?;
    event.dyn_into::<ClipboardEvent>().ok()?.clipboard_data()
}

pub fn pasted_text(event: &ClipboardData) -> Option<String> {
    pasted(event)?.get_data("text/plain").ok()
}

pub fn pasted_files(event: &ClipboardData) -> Vec<FileData> {
    let Some(files) = pasted(event).and_then(|data| data.files()) else {
        return Vec::new();
    };
    let files = (0..files.length()).filter_map(|place| files.get(place));
    files.filter_map(file_data).collect()
}

fn file_data(file: File) -> Option<FileData> {
    Some(FileData::new(WebFileData::new(
        file,
        FileReader::new().ok()?,
    )))
}

pub fn drags_files(event: &DragData) -> bool {
    let event = event.try_as_web_event();
    let data = event.and_then(|event| event.data_transfer());
    data.is_some_and(|data| data.types().includes(&"Files".into(), 0))
}

pub fn open_beside(address: &str) {
    _ = window().open_with_url_and_target_and_features(address, "_blank", "noopener,noreferrer");
}

/// Sets `document.title` directly because Dioxus `document::Title` violates the page CSP.
pub fn set_title(title: &str) {
    TITLE.with_borrow_mut(|(shown, _)| title.clone_into(shown));
    show_title();
}

/// Shows the count of unread inbox items in the title and as a dot on the icon.
pub fn set_unread(count: usize) {
    let before = TITLE.with_borrow_mut(|(_, unread)| std::mem::replace(unread, count));
    show_title();
    if (before > 0) != (count > 0)
        && let Some(page) = window().document()
        && let Ok(Some(icon)) = page.query_selector("link[rel=icon]")
    {
        let file = if count > 0 { UNREAD_ICON } else { ICON };
        _ = icon.set_attribute("href", &file.to_string());
    }
}

fn show_title() {
    let title = TITLE.with_borrow(|(title, unread)| match unread {
        0 => title.clone(),
        unread => format!("({unread}) {title}"),
    });
    let is_set = TITLE.with_borrow(|(title, _)| !title.is_empty());
    if let Some(document) = window().document().filter(|_| is_set) {
        document.set_title(&title);
    }
}

pub fn today() -> civil::Date {
    local_day(Timestamp::now())
}

/// What `today` and the days of a filter mean here.
pub fn clock() -> Clock<'static> {
    Clock {
        today: today(),
        day_start: &day_start,
    }
}

fn day_start(day: civil::Date) -> Timestamp {
    let year = u32::try_from(day.year()).unwrap_or_default();
    let (month, day) = (i32::from(day.month()) - 1, i32::from(day.day()));
    let midnight = js_sys::Date::new_with_year_month_day(year, month, day);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a day within 10,000 years, in milliseconds"
    )]
    Timestamp::from_millisecond(midnight.get_time() as i64).unwrap_or(Timestamp::MAX)
}

pub fn middle() -> (f64, f64) {
    let (width, height) = size();
    (width / 2.0 - 160.0, height / 5.0)
}

fn size() -> (f64, f64) {
    let pixels = |side: Result<wasm_bindgen::JsValue, _>| side.ok()?.as_f64();
    let window = window();
    let width = pixels(window.inner_width()).unwrap_or_default();
    (width, pixels(window.inner_height()).unwrap_or_default())
}

pub fn reveal(id: &str) {
    if let Some(element) = element(id) {
        let options = ScrollIntoViewOptions::new();
        options.set_block(ScrollLogicalPosition::Nearest);
        options.set_inline(ScrollLogicalPosition::Nearest);
        element.scroll_into_view_with_scroll_into_view_options(&options);
    }
}

pub fn scroll_to(id: &str) {
    if let Some(element) = element(id) {
        element.scroll_into_view();
    }
}

/// Leaves an element that is in view where it is.
pub fn read_from(id: &str) {
    if let Some(element) = element(id) {
        let place = element.get_bounding_client_rect();
        let (_, height) = size();
        if place.top() < 0.0 || place.bottom() > height {
            element.scroll_into_view();
        }
    }
}

pub fn scroll_at_edge(id: &str, x: Option<f64>, y: Option<f64>) {
    const EDGE: f64 = 48.0;
    const STEP: f64 = 12.0;
    let step = |at: Option<f64>, from: f64, to: f64| match at {
        Some(at) if at > to - EDGE => STEP,
        Some(at) if at < from + EDGE => -STEP,
        _ => 0.0,
    };
    if let Some(element) = element(id) {
        let place = element.get_bounding_client_rect();
        let across = step(x, place.left(), place.right());
        let down = step(y, place.top(), place.bottom());
        if (across, down) != (0.0, 0.0) {
            element.scroll_by_with_x_and_y(across, down);
        }
    }
}

pub fn top(id: &str) -> Option<f64> {
    Some(element(id)?.get_bounding_client_rect().top())
}

pub fn leave_field() {
    let active = window().document().and_then(|page| page.active_element());
    if let Some(field) = active.and_then(|field| field.dyn_into::<HtmlElement>().ok()) {
        _ = field.blur();
    }
}

pub fn hide_popover(id: &str) {
    if let Some(element) = element(id) {
        _ = element.hide_popover();
    }
}

pub async fn pause(time: Duration) {
    futures_timer::Delay::new(time).await;
}
