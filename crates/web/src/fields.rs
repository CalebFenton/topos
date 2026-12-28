use dioxus::prelude::*;
use topos_api::{Actor, IssueId, IssueRow};

use crate::details::Details;
use crate::icons::{Avatar, Dot, Nobody, PriorityIcon, StatusIcon, priority_name};
use crate::overlay::{Above, Commands};
use crate::picker::{Field, points};
use crate::reader::Followers;
use crate::session::Workspace;
use crate::ties::Tie;
use crate::written::{When, Who, date};

pub const fn id(field: Field) -> &'static str {
    match field {
        Field::Status => "field-status",
        Field::Priority => "field-priority",
        Field::Assignee => "field-assignee",
        Field::Labels => "field-labels",
        Field::Project => "field-project",
        Field::Milestone => "field-milestone",
        Field::Cycle => "field-cycle",
        Field::Team => "field-team",
        Field::Estimate => "field-estimate",
        Field::DueDate => "field-due-date",
    }
}

/// Scroll container ID; focused after closing inputs so arrows and Space scroll the page.
pub const PAGE: &str = "page";

/// A field's value as a button that opens its picker below itself.
#[component]
fn Value(
    field: Field,
    issue: IssueId,
    #[props(default = "chip")] class: &'static str,
    children: Element,
) -> Element {
    let commands: Commands = use_context();
    rsx! {
        button {
            id: id(field),
            class,
            title: field.hint(),
            onclick: move |_| commands.ask(field, issue),
            {children}
        }
    }
}

#[component]
pub fn Fields(row: IssueRow, details: Details) -> Element {
    let commands: Commands = use_context();
    let workspace: Workspace = use_context();
    let replica = workspace.replica.read();
    let names = replica.names();
    let status = names.status_of(row.status_id);
    let assignee = row.assignee_id.and_then(|id| names.user_of(id));
    let issue = row.id;
    let parent = row.parent_id.and_then(|id| replica.issue(id));
    rsx! {
        dl { class: "fields",
            dt { "Status" }
            dd {
                Value { field: Field::Status, issue,
                    if let Some(status) = status {
                        StatusIcon { category: status.category, color: status.color.clone() }
                        "{status.name}"
                    }
                }
            }
            dt { "Priority" }
            dd {
                Value { field: Field::Priority, issue,
                    PriorityIcon { priority: row.priority }
                    {priority_name(row.priority)}
                }
            }
            dt { "Assignee" }
            dd {
                Value { field: Field::Assignee, issue,
                    if let Some(user) = assignee {
                        Avatar { name: user.name.clone(), username: user.username.clone() }
                        "{user.name}"
                    } else {
                        Nobody {}
                        span { class: "quiet", "Unassigned" }
                    }
                }
            }
            dt { "Labels" }
            dd {
                Value { field: Field::Labels, issue, class: "chip labels",
                    for label in names.labels.iter().filter(|label| row.parts.label_ids.contains(&label.id)) {
                        span { class: "label",
                            Dot { color: label.color.clone() }
                            "{label.name}"
                        }
                    }
                    if row.parts.label_ids.is_empty() {
                        span { class: "quiet", "No labels" }
                    }
                }
            }
            Plan { row: row.clone() }
            dt { "Estimate" }
            dd {
                Value { field: Field::Estimate, issue,
                    if let Some(size) = row.estimate {
                        {points(size)}
                    } else {
                        span { class: "quiet", "Set estimate" }
                    }
                }
            }
            dt { "Due" }
            dd {
                Value { field: Field::DueDate, issue,
                    if let Some(day) = row.due_date {
                        {date(day)}
                    } else {
                        span { class: "quiet", "Set due date" }
                    }
                }
            }
            dt { class: "less", "Team" }
            dd { class: "less",
                Value { field: Field::Team, issue,
                    {names.team_of(row.team_id).map(|team| team.name.clone())}
                }
            }
            dt { class: "less", "Parent" }
            dd { class: "less",
                button { onclick: move |_| commands.show(Above::Tie(issue, Tie::Parent)),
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

#[component]
fn Plan(row: IssueRow) -> Element {
    let workspace: Workspace = use_context();
    let replica = workspace.replica.read();
    let names = replica.names();
    let project = row.project_id.and_then(|id| names.project_of(id));
    let milestone = row.milestone_id.and_then(|id| names.milestone_of(id));
    let cycle = row.cycle_id.and_then(|id| names.cycle_of(id));
    let team = names.team_of(row.team_id);
    let has_cycles = team.is_some_and(|team| names.cycles_of(team).next().is_some());
    // Narrow viewports hide `<dt>` labels, so empty values name their field.
    let line = |title: &'static str, field: Field, value: Option<String>| {
        let none = format!("No {}", title.to_lowercase());
        rsx! {
            dt { "{title}" }
            dd {
                Value { field, issue: row.id,
                    if let Some(value) = value {
                        "{value}"
                    } else {
                        span { class: "quiet", "{none}" }
                    }
                }
            }
        }
    };
    rsx! {
        {line("Project", Field::Project, project.map(|project| project.name.clone()))}
        if project.is_some_and(|project| !project.milestones.is_empty()) {
            {line("Milestone", Field::Milestone, milestone.map(|milestone| milestone.name.clone()))}
        }
        if has_cycles {
            {line("Cycle", Field::Cycle, cycle.map(|cycle| format!("Cycle {}", cycle.number)))}
        }
    }
}
