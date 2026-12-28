use dioxus::prelude::*;
use strum::VariantArray as _;
use topos_api::{
    Category, NewStatus, Position, Ref, Status, StatusDelete, StatusId, StatusPatch, Team,
};

use super::read_name;
use crate::delete::Delete;
use crate::icons::{Glyph, Icon, StatusIcon};
use crate::inline_field::InlineField;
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
                let Some(new) = read_name(workspace, &name.peek()) else {
                    return;
                };
                let new = NewStatus {
                    id: None.into(),
                    name: new,
                    category: category(),
                    position: None.into(),
                    color: None.into(),
                    review: None.into(),
                };
                let made = workspace.write(None, Status::create(&named, &new));
                spawn(async move {
                    if made.await.is_some() {
                        name.set(String::new());
                    }
                });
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
    let (in_team, id) = (team.id, status.id);
    let update = move |patch: &StatusPatch| {
        Status::update(&in_team.to_string().into(), &id.to_string().into(), patch)
    };
    let change = use_callback(move |patch: StatusPatch| workspace.change(None, update(&patch)));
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
            InlineField {
                label: "Status name: {status.name}",
                value: status.name.clone(),
                onsave: move |typed: String| {
                    workspace.save_name(&typed, |name| {
                        update(&StatusPatch { name: Some(name).into(), ..StatusPatch::default() })
                    }, |status| status.name)
                },
            }
            small { {category_name(status.category)} }
            InlineField {
                label: "Color for {status.name}",
                kind: "color",
                value: status.color.0.clone(),
                onsave: move |typed: String| {
                    let color = typed.parse().ok().into();
                    let patch = StatusPatch { color, ..StatusPatch::default() };
                    workspace.save(update(&patch), |status| status.color.0)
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
                        workspace.change(None, Status::delete(&in_team.to_string().into(), &id.to_string().into(), &query));
                    },
                    ReplacementStatus { team: team.clone(), gone: id, move_to, chosen }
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
fn ReplacementStatus(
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
