use dioxus::prelude::*;
use strum::VariantArray as _;
use topos_api::{
    Category, NewStatus, Position, Ref, Status, StatusDelete, StatusId, StatusPatch, Team,
};

use super::{Saved, read_name};
use crate::delete::Delete;
use crate::icons::{Glyph, Icon, StatusIcon};
use crate::session::Workspace;

const fn category_name(category: Category) -> &'static str {
    match category {
        Category::Backlog => "Backlog",
        Category::Unstarted => "Not started",
        Category::Started => "Started",
        Category::Completed => "Completed",
        Category::Canceled => "Canceled",
    }
}

#[component]
pub fn Statuses(team: Team) -> Element {
    let workspace: Workspace = use_context();
    let named = Ref::from(team.id.to_string());
    let mut name = use_signal(String::new);
    let mut category = use_signal(|| Category::Started);
    rsx! {
        ol { class: "lines",
            for status in team.statuses.clone() {
                StatusLine { key: "{status.id}", team: team.clone(), status }
            }
        }
        form {
            class: "line new",
            onsubmit: move |event| {
                event.prevent_default();
                if let Some(new) = read_name(workspace, name()) {
                    name.set(String::new());
                    let new = NewStatus {
                        id: None.into(),
                        name: new,
                        category: category(),
                        position: None.into(),
                        color: None.into(),
                        review: None.into(),
                    };
                    workspace.change(None, Status::create(&named, &new));
                }
            },
            input {
                "aria-label": "New status name",
                placeholder: "New status",
                required: true,
                value: "{name}",
                oninput: move |event| name.set(event.value()),
            }
            select {
                "aria-label": "Status category",
                onchange: move |event| {
                    let place = event.value().parse::<usize>().unwrap_or_default();
                    category.set(Category::VARIANTS.get(place).copied().unwrap_or(Category::Started));
                },
                for (place , known) in Category::VARIANTS.iter().enumerate() {
                    option { value: "{place}", selected: *known == category(), {category_name(*known)} }
                }
            }
            button { "Add status" }
        }
    }
}

#[component]
fn StatusLine(team: Team, status: Status) -> Element {
    let workspace: Workspace = use_context();
    let (in_team, named) = (
        Ref::from(team.id.to_string()),
        Ref::from(status.id.to_string()),
    );
    let gone = (in_team.clone(), named.clone());
    let change = use_callback(move |patch: StatusPatch| {
        workspace.change(None, Status::update(&in_team, &named, &patch));
    });
    let id = status.id;
    // Default replacement status to the closest category when deleting a status in use.
    let others = team.statuses.iter().filter(|other| other.id != id);
    let nearest = others.min_by_key(|other| (other.category as i32 - status.category as i32).abs());
    let chosen = use_signal(|| None);
    let move_to = chosen().or(nearest.map(|other| other.id));
    let is_last = team.statuses.last().is_some_and(|last| last.id == id);
    let go = move |to: i32| {
        let position = u32::try_from(to).ok().map(Position).into();
        change.call(StatusPatch {
            position,
            ..StatusPatch::default()
        });
    };
    rsx! {
        li { class: "line",
            StatusIcon { category: status.category, color: status.color.clone() }
            Saved {
                label: "Status name: {status.name}",
                value: status.name.clone(),
                onsave: move |name: String| {
                    if let Some(name) = read_name(workspace, name) {
                        change.call(StatusPatch { name: Some(name).into(), ..StatusPatch::default() });
                    }
                },
            }
            small { {category_name(status.category)} }
            Saved {
                label: "Color for {status.name}",
                kind: "color",
                value: status.color.0.clone(),
                onsave: move |color: String| {
                    let color = color.parse().ok().into();
                    change.call(StatusPatch { color, ..StatusPatch::default() });
                },
            }
            span { class: "tools",
                button {
                    class: "quiet",
                    disabled: status.position == 0,
                    "aria-label": "Move {status.name} up",
                    title: "Move up",
                    onclick: move |_| go(status.position - 1),
                    Icon { glyph: Glyph::Up }
                }
                button {
                    class: "quiet",
                    disabled: is_last,
                    "aria-label": "Move {status.name} down",
                    title: "Move down",
                    onclick: move |_| go(status.position + 1),
                    Icon { glyph: Glyph::Down }
                }
                Delete {
                    what: status.name.clone(),
                    ondelete: move |()| {
                        let query = StatusDelete { move_to: move_to.map(|id| id.to_string().into()) };
                        workspace.change(None, Status::delete(&gone.0, &gone.1, &query));
                    },
                    MovesTo { team: team.clone(), gone: id, move_to, chosen }
                }
            }
            if status.category == Category::Started {
                Review { status: status.clone(), change }
            }
        }
    }
}

/// A component of its own because the count reads every issue: it mounts only
/// when `Delete` asks.
#[component]
fn MovesTo(
    team: Team,
    gone: StatusId,
    move_to: Option<StatusId>,
    chosen: Signal<Option<StatusId>>,
) -> Element {
    let Workspace { replica, .. } = use_context();
    let mut chosen = chosen;
    let used = use_memo(move || {
        let replica = replica.read();
        let having = replica.issues().filter(|row| row.status_id == gone);
        having.count()
    });
    let used = used();
    if used == 0 {
        return rsx! { "No issues use this status." };
    }
    rsx! {
        if used == 1 {
            "Move 1 issue to"
        } else {
            "Move {used} issues to"
        }
        select {
            "aria-label": "Replacement status",
            onchange: move |event| chosen.set(event.value().parse().ok().map(StatusId)),
            for other in team.statuses.iter().filter(|other| other.id != gone) {
                option {
                    value: "{other.id}",
                    selected: Some(other.id) == move_to,
                    "{other.name}"
                }
            }
        }
    }
}

#[component]
fn Review(status: Status, change: EventHandler<StatusPatch>) -> Element {
    rsx! {
        label { title: "Notify assignee when an agent moves an issue to this status.",
            input {
                r#type: "checkbox",
                checked: status.review,
                onchange: move |event| {
                    let review = Some(event.checked()).into();
                    change.call(StatusPatch { review, ..StatusPatch::default() });
                },
            }
            " Needs review"
        }
    }
}
