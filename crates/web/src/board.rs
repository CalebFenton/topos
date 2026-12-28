use dioxus::prelude::*;
use topos_api::replica::Group;

use crate::drag::Held;
use crate::icons::StatusIcon;
use crate::issue_list::Screen;
use crate::platform;
use crate::rows::{Pane, grouped};

pub const COLUMNS: &str = "columns";

#[component]
pub fn Board(screen: Screen) -> Element {
    let cursor = screen.cursor;
    let groups = use_memo(move || cursor.read().list().groups.clone());
    let loaded = use_memo(move || screen.workspace.is_loaded());
    let current = use_memo(move || (cursor.read().current(), cursor.read().pane()));
    // Scroll column into view horizontally when keyboard nav crosses panes.
    use_effect(move || {
        if let (Some(_), pane) = current() {
            platform::reveal(&column(pane));
        }
    });
    screen.use_drag();
    rsx! {
        main {
            id: COLUMNS,
            class: if screen.carries() { "board dragging" } else { "board" },
            onpointermove: move |event| screen.pointed(&event),
            onpointerup: move |_| screen.drop_here(),
            for (pane, group) in groups().into_iter().enumerate() {
                Column { key: "{group.category():?} {group.name}", screen, pane, group }
            }
            if groups.read().is_empty() && loaded() {
                p { class: "empty", "No statuses match this filter." }
            }
        }
        Held { screen }
    }
}

fn column(pane: usize) -> String {
    format!("column-{pane}")
}

#[component]
fn Column(screen: Screen, pane: usize, group: Group) -> Element {
    let over = screen.carries_to(pane);
    rsx! {
        section {
            id: column(pane),
            class: if over { "column over" } else { "column" },
            "aria-label": "{group.name}",
            onpointerenter: move |_| screen.entered(pane),
            div { class: "heading",
                if let Some((category, color)) = group.status {
                    StatusIcon { category, color }
                }
                h2 { "{group.name}" }
                span { class: "count", "{grouped(group.count)}" }
            }
            Pane { screen, pane, label: group.name.clone() }
        }
    }
}
