use dioxus::prelude::*;
use topos_api::{Actor, IssueRow};

use crate::commands::{Commands, OpenDialog};
use crate::format::{When, Who};
use crate::issue_details::Details;
use crate::issue_fields::Field;
use crate::read_mark::Followers;
use crate::relations::RelationKind;
use crate::session::Workspace;

#[component]
pub fn Fields(row: IssueRow, details: Details) -> Element {
    let commands: Commands = use_context();
    let workspace: Workspace = use_context();
    let replica = workspace.replica.read();
    let names = replica.names();
    let issue = row.id;
    let parent = row.parent_id.and_then(|id| replica.issue(id));
    rsx! {
        dl { class: "fields",
            for field in Field::of(&row, names) {
                dt { key: "{field:?}", class: if field == Field::Team { "less" }, {field.name()} }
                dd { class: if field == Field::Team { "less" },
                    button {
                        id: field.id(),
                        class: if field == Field::Labels { "chip labels" } else { "chip" },
                        title: field.hint(),
                        onclick: move |_| commands.ask(field, Some(issue)),
                        // Narrow viewports hide `<dt>` labels, so empty values name their field.
                        {field.draw(&row, names, field.empty())}
                    }
                }
            }
            dt { class: "less", "Parent" }
            dd { class: "less",
                button { onclick: move |_| commands.show(OpenDialog::Relate(issue, RelationKind::Parent)),
                    if let Some(parent) = parent {
                        "{replica.key_of(parent)}"
                    } else {
                        span { class: "quiet", "None" }
                    }
                }
            }
            Followers { issue, details }
            Times { row: row.clone() }
        }
    }
}

#[component]
fn Times(row: IssueRow) -> Element {
    let workspace: Workspace = use_context();
    let replica = workspace.replica.read();
    let names = replica.names();
    let creator = row.created_by_user_id.and_then(|id| names.user_of(id));
    let created_by = Actor {
        user: creator.map(|user| user.username.clone()),
        agent: row.created_by_is_agent,
        client: row.created_by_client.clone(),
    };
    let ended = row.times.completed_at.or(row.times.canceled_at);
    let is_done = row.times.completed_at.is_some();
    rsx! {
        dt { class: "less", "Created" }
        dd { class: "less",
            Who { actor: created_by }
            When { at: row.created_at }
        }
        if let Some(at) = row.times.started_at {
            dt { class: "less", "Started" }
            dd { class: "less",
                When { at }
            }
        }
        if let Some(at) = ended {
            dt { class: "less",
                if is_done { "Completed" } else { "Canceled" }
            }
            dd { class: "less",
                When { at }
            }
        }
    }
}
