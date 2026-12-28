use std::rc::Rc;

use dioxus::html::geometry::{ClientPoint, PixelsVector2D};
use dioxus::prelude::*;
use topos_api::replica::{Group, Link as Connected, Row};
use topos_api::{IssueId, IssueRow, Label, Layout, Sort};

use crate::commands::Commands;
use crate::drag::{CLICK, Held};
use crate::format::date;
use crate::icons::{Avatar, Dot, Nobody, PriorityIcon, StatusIcon, priority_name};
use crate::issue_fields::{Field, labels};
use crate::issue_list::{Screen, cell, element};
use crate::platform;
use crate::preferences::{Preferences, Switch};
use crate::route::Route;
use crate::search::why;

#[component]
pub fn Rows(screen: Screen) -> Element {
    let replica = screen.workspace.replica;
    let cursor = screen.cursor.read();
    let list = cursor.list();
    screen.use_drag();
    rsx! {
        main {
            class: if screen.carries() { "list dragging" } else { "list" },
            onpointermove: move |event| screen.pointed(&event),
            onpointerup: move |_| screen.drop_here(),
            Pane { screen, pane: 0, label: "Issues" }
            if let Some(group) = cursor.group_above() {
                div { class: "above",
                    Heading { group: group.clone() }
                }
            }
            if list.rows.is_empty() && *replica.read().link() == Connected::Live {
                p { class: "empty",
                    if list.listing.filter.contains("trashed:") {
                        "Trashed issues are in "
                        Link { to: Route::Trash { workspace: screen.workspace.slug() }, "Trash" }
                        "."
                    } else if screen.asked.is_waiting() {
                        "Searching descriptions and comments…"
                    } else if screen.asked.failed() {
                        "No matching titles. Could not search descriptions and comments."
                    } else if replica.read().issues().next().is_some() {
                        "No matching issues."
                    } else {
                        "No issues yet. Press "
                        kbd { "C" }
                        " to create one, or run "
                        code { "toposctl issue create" }
                        "."
                    }
                }
            }
        }
        Held { screen }
    }
}

pub fn scroller_id(pane: usize) -> String {
    format!("scroller-{pane}")
}

pub fn rows_id(pane: usize) -> String {
    format!("rows-{pane}")
}

#[component]
pub fn Pane(screen: Screen, pane: usize, label: String) -> Element {
    let mut cursor = screen.cursor;
    let mut scroller = use_signal(|| None::<Rc<MountedData>>);
    // Runs in `use_effect` after DOM updates so container height does not clamp `scrollTop`.
    use_effect(use_reactive!(|pane| {
        let cursor = cursor.read();
        if let Some(scroller) = scroller()
            && let Some(top) = cursor.take_scroll(pane)
        {
            let to = PixelsVector2D::new(0.0, top);
            spawn(async move {
                _ = scroller.scroll(to, ScrollBehavior::Instant).await;
            });
        }
    }));

    let shown = cursor.read();
    let list = shown.list();
    let listing = &list.listing;
    let window = shown.window(pane);
    let all = list.panes().get(pane).cloned().unwrap_or_default();
    let above = shown.height_of(window.start - all.start);
    let drawn = list.rows.iter().enumerate();
    let drawn = drawn.take(window.end).skip(window.start);
    rsx! {
        div {
            id: scroller_id(pane),
            class: "scroller",
            style: "--row: {shown.row_height}px",
            role: "grid",
            tabindex: 0,
            "aria-label": label,
            "aria-multiselectable": true,
            "aria-rowcount": all.len(),
            "aria-activedescendant": shown.current().map(element),
            onmounted: move |event| {
                cursor.peek().resume(pane);
                scroller.set(Some(event.data()));
            },
            onresize: move |event| {
                if let Ok(size) = event.get_content_box_size() {
                    cursor.write().resized(size.height);
                }
            },
            onscroll: move |event| {
                if cursor.peek().scrolled(pane, event.scroll_top()) {
                    // Only marks the signal as changed; `scrolled` recorded the place.
                    drop(cursor.write());
                }
            },
            div {
                id: rows_id(pane),
                class: "all",
                style: "height: {shown.height_of(all.len())}px",
                if let Some(row) = screen.line(pane) {
                    div { class: "line-of-drop", style: "top: {shown.height_of(row - all.start)}px" }
                }
                div { style: "transform: translateY({above}px)",
                    for (place, row) in drawn {
                        match (row, listing.layout) {
                            (Row::Heading(group), _) => rsx! {
                                Heading { key: "group-{group}", group: list.groups[*group].clone() }
                            },
                            (Row::Issue(issue), layout) => rsx! {
                                IssueLine {
                                    key: "{issue}",
                                    screen,
                                    issue: *issue,
                                    place: place - all.start,
                                    current: shown.current() == Some(*issue),
                                    selected: shown.selected().contains(issue),
                                    why: shown.hit(*issue).and_then(why),
                                    sort: listing.sort,
                                    card: layout == Layout::Board,
                                }
                            },
                        }
                    }
                }
            }
        }
    }
}

impl Screen {
    /// A plain click opens the issue; `from` is where the press began.
    pub fn clicked(self, issue: IssueId, event: &MouseEvent, from: Option<ClientPoint>) {
        let mut cursor = self.cursor;
        let modifiers = event.modifiers();
        if modifiers.intersects(Modifiers::CONTROL | Modifiers::META) {
            cursor.write().toggle(issue);
        } else if modifiers.contains(Modifiers::SHIFT) {
            cursor.write().extend_to(issue);
            return;
        }
        cursor.write().go_to(issue);
        let at = event.client_coordinates();
        let dragged = from.is_some_and(|from| (at - from).length() > CLICK);
        // The link in the title prevents the default because it has navigated.
        if modifiers.is_empty() && !dragged && event.default_action_enabled() {
            self.open(issue);
        }
    }
}

/// A value in the row of an issue, as a button that opens its picker below itself.
#[component]
fn Cell(
    screen: Screen,
    issue: IssueId,
    field: Field,
    class: &'static str,
    title: String,
    children: Element,
) -> Element {
    let commands: Commands = use_context();
    let mut cursor = screen.cursor;
    rsx! {
        button {
            id: cell(issue, field),
            class,
            tabindex: -1,
            title,
            onclick: move |event| {
                event.stop_propagation();
                cursor.write().go_to(issue);
                commands.ask(field, Some(issue));
            },
            {children}
        }
    }
}

#[component]
fn Heading(group: Group) -> Element {
    rsx! {
        div { class: "heading", role: "row",
            if let Some((category, color)) = group.status {
                StatusIcon { category, color }
            }
            h2 { "{group.name}" }
            span { class: "count", "{grouped(group.count)}" }
        }
    }
}

#[component]
fn IssueLine(
    screen: Screen,
    issue: IssueId,
    place: usize,
    current: bool,
    selected: bool,
    why: Option<String>,
    sort: Sort,
    card: bool,
) -> Element {
    let preferences: Signal<Preferences> = use_context();
    let mut pointer = use_signal(|| None);
    let mut pressed = use_signal(|| None::<ClientPoint>);
    let mut cursor = screen.cursor;
    let replica = screen.workspace.replica.read();
    // Race window before `IssueList`'s effect removes a deleted or trashed row from `ListCursor`.
    let Some(row) = replica.issue(issue) else {
        return rsx! {};
    };
    let status = replica.names().status_of(row.status_id);
    let assignee = row.assignee_id.and_then(|id| replica.names().user_of(id));
    rsx! {
        div {
            id: element(issue),
            class: "issue",
            class: if card { "card" },
            class: if current { "current" },
            role: "row",
            "aria-rowindex": place + 1,
            "aria-selected": selected,
            onclick: move |event| screen.clicked(issue, &event, *pressed.peek()),
            onpointerdown: move |event| {
                pressed.set(Some(event.client_coordinates()));
                screen.grab(issue, &event);
            },
            // Ignore synthetic `mousemove` at identical coordinates while scrolling under a stationary pointer.
            onmousemove: move |event| {
                let now = event.client_coordinates();
                let before = pointer.replace(Some(now));
                let moved = before.is_some_and(|before| before != now);
                if moved && !current && preferences.peek().is_on(Switch::PointerMoves) {
                    cursor.write().go_to(issue);
                }
            },
            input {
                r#type: "checkbox",
                class: "select",
                tabindex: -1,
                title: "Select",
                checked: selected,
                onclick: move |event| {
                    event.stop_propagation();
                    cursor.write().toggle(issue);
                },
            }
            Cell {
                screen,
                issue,
                field: Field::Priority,
                class: "priority",
                title: priority_name(row.priority),
                PriorityIcon { priority: row.priority }
            }
            span { class: "key", role: "gridcell", "{replica.key_of(row)}" }
            if let Some(status) = status {
                Cell {
                    screen,
                    issue,
                    field: Field::Status,
                    class: "status",
                    title: "{status.name}",
                    StatusIcon {
                        category: status.category,
                        color: status.color.clone(),
                    }
                }
            }
            TitleCell { to: screen.route_to(row), title: row.title.clone(), why }
            Labels { screen, issue, labels: labels(row, replica.names()).cloned().collect::<Vec<_>>() }
            Cell {
                screen,
                issue,
                field: Field::Assignee,
                class: "assignee",
                title: match assignee {
                    Some(user) => user.name.clone(),
                    None => Field::Assignee.hint(),
                },
                if let Some(user) = assignee {
                    Avatar { name: user.name.clone(), username: user.username.clone() }
                } else {
                    Nobody {}
                }
            }
            time { "{day(row, sort)}" }
        }
    }
}

#[component]
fn TitleCell(to: Route, title: String, why: Option<String>) -> Element {
    rsx! {
        span { class: "title", role: "gridcell",
            // Disable native link dragging so it does not hijack pointer row drag.
            Link { to, tabindex: -1, draggable: false, "{title}" }
            if let Some(why) = why {
                span { class: "why", "{why}" }
            }
        }
    }
}

#[component]
fn Labels(screen: Screen, issue: IssueId, labels: Vec<Label>) -> Element {
    if labels.is_empty() {
        return rsx! {};
    }
    rsx! {
        Cell {
            screen,
            issue,
            field: Field::Labels,
            class: "labels",
            title: Field::Labels.hint(),
            for label in labels {
                span { key: "{label.id}", title: "{label.name}",
                    Dot { color: label.color }
                    span { class: "name", "{label.name}" }
                }
            }
        }
    }
}

fn day(row: &IssueRow, sort: Sort) -> String {
    let at = if matches!(sort, Sort::Updated | Sort::UpdatedDown) {
        row.updated_at
    } else {
        row.created_at
    };
    date(platform::local_day(at))
}

pub fn grouped(count: usize) -> String {
    let digits = count.to_string();
    let mut text = String::new();
    for (place, digit) in digits.chars().enumerate() {
        if place > 0 && (digits.len() - place).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}
