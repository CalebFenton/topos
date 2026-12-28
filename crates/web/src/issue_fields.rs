//! The fields of an issue: what each is called, what it shows, and what it can be set to.

mod plan;

use dioxus::prelude::*;
use jiff::civil::Date;
use topos_api::replica::Replica;
use topos_api::{IssueId, IssuePatch, IssueRow, Label, Names, Priority, Status, Team, UserId};

use crate::chooser::{At, Choice, Mark};
use crate::field_picker::{Choices, FieldPicker, day_choices};
use crate::format::date;
use crate::icons::{Avatar, Dot, Nobody, PriorityIcon, StatusIcon, priority_name};
use crate::keys::{BINDINGS, shown};
use crate::session::Workspace;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Status,
    Priority,
    Assignee,
    Labels,
    Project,
    Milestone,
    Cycle,
    Team,
    Estimate,
    DueDate,
}

struct Words {
    /// Of the element that shows the field on the page of the issue.
    id: &'static str,
    name: &'static str,
    title: &'static str,
    /// Stands for a value that is not set.
    empty: &'static str,
}

impl Field {
    #[rustfmt::skip]
    const fn words(self) -> Words {
        let (id, name, title, empty) = match self {
            Self::Status => ("field-status", "Status", "Change status", "No status"),
            Self::Priority => ("field-priority", "Priority", "Change priority", "No priority"),
            Self::Assignee => ("field-assignee", "Assignee", "Change assignee", "Unassigned"),
            Self::Labels => ("field-labels", "Labels", "Change labels", "No labels"),
            Self::Project => ("field-project", "Project", "Change project", "No project"),
            Self::Milestone => ("field-milestone", "Milestone", "Change milestone", "No milestone"),
            Self::Cycle => ("field-cycle", "Cycle", "Change cycle", "No cycle"),
            Self::Team => ("field-team", "Team", "Move to team", "No team"),
            Self::Estimate => ("field-estimate", "Estimate", "Set estimate", "Set estimate"),
            Self::DueDate => ("field-due-date", "Due date", "Set due date", "Set due date"),
        };
        Words { id, name, title, empty }
    }

    pub const fn id(self) -> &'static str {
        self.words().id
    }

    pub const fn name(self) -> &'static str {
        self.words().name
    }

    pub const fn title(self) -> &'static str {
        self.words().title
    }

    pub const fn empty(self) -> &'static str {
        self.words().empty
    }

    /// Tooltip that names the action and its key.
    pub fn hint(self) -> String {
        let mut bindings = BINDINGS.iter();
        let binding = bindings.find(|binding| binding.command.field() == Some(self));
        let title = self.title();
        match binding.and_then(|binding| binding.keys.first()) {
            Some(key) => format!("{title} ({})", shown(key)),
            None => title.to_owned(),
        }
    }

    /// The fields that a page of `row` shows, in their order. A project without milestones and a
    /// team without cycles leave theirs out.
    pub fn of(row: &IssueRow, names: &Names) -> Vec<Self> {
        let project = row.project_id.and_then(|id| names.project_of(id));
        let team = names.team_of(row.team_id);
        let mut fields = vec![
            Self::Status,
            Self::Priority,
            Self::Assignee,
            Self::Labels,
            Self::Project,
        ];
        if project.is_some_and(|project| !project.milestones.is_empty()) {
            fields.push(Self::Milestone);
        }
        if team.is_some_and(|team| names.cycles_of(team).next().is_some()) {
            fields.push(Self::Cycle);
        }
        fields.extend([Self::Estimate, Self::DueDate, Self::Team]);
        fields
    }

    /// True when several of its values can be set, one after the other.
    pub fn holds_several(self) -> bool {
        self == Self::Labels
    }

    /// The value in words, or `None` when it is not set.
    pub fn value(self, row: &IssueRow, names: &Names) -> Option<String> {
        match self {
            Self::Status => names.status_of(row.status_id).map(|one| one.name.clone()),
            Self::Priority => {
                let is_set = row.priority != Priority::None;
                is_set.then(|| priority_name(row.priority).to_owned())
            }
            Self::Assignee => Some(names.user_of(row.assignee_id?)?.name.clone()),
            Self::Labels => {
                let names: Vec<_> = labels(row, names)
                    .map(|label| label.name.as_str())
                    .collect();
                (!names.is_empty()).then(|| names.join(", "))
            }
            Self::Project => Some(names.project_of(row.project_id?)?.name.clone()),
            Self::Milestone => Some(names.milestone_of(row.milestone_id?)?.name.clone()),
            Self::Cycle => Some(format!("Cycle {}", names.cycle_of(row.cycle_id?)?.number)),
            Self::Team => names.team_of(row.team_id).map(|team| team.name.clone()),
            Self::Estimate => row.estimate.map(plan::points),
            Self::DueDate => row.due_date.map(date),
        }
    }

    /// The value with its icon, or `empty` in soft words.
    pub fn draw(self, row: &IssueRow, names: &Names, empty: &'static str) -> Element {
        let status = names
            .status_of(row.status_id)
            .filter(|_| self == Self::Status);
        let assignee = row.assignee_id.and_then(|id| names.user_of(id));
        let labels: Vec<_> = match self {
            Self::Labels => labels(row, names).cloned().collect(),
            _ => Vec::new(),
        };
        let value = self.value(row, names);
        rsx! {
            if let Some(status) = status {
                StatusIcon { category: status.category, color: status.color.clone() }
            }
            if self == Self::Priority {
                PriorityIcon { priority: row.priority }
            }
            if self == Self::Assignee {
                if let Some(user) = assignee {
                    Avatar { name: user.name.clone(), username: user.username.clone() }
                } else {
                    Nobody {}
                }
            }
            if !labels.is_empty() {
                for label in labels {
                    span { key: "{label.id}", class: "label",
                        Dot { color: label.color }
                        "{label.name}"
                    }
                }
            } else if let Some(value) = value {
                "{value}"
            } else {
                span { class: "quiet", {empty} }
            }
        }
    }

    pub fn choices(self, names: &Names, issues: &[IssueRow]) -> Choices<IssuePatch> {
        match self {
            Self::Status => statuses(names, issues).into(),
            Self::Priority => priorities(issues).into(),
            Self::Assignee => assignees(names, issues).into(),
            Self::Labels => labels_to_toggle(names, issues).into(),
            Self::Project => plan::projects(names, issues).into(),
            Self::Milestone => plan::milestones(names, issues).into(),
            Self::Cycle => plan::cycles(names, issues).into(),
            Self::Team => teams_to_join(names, issues).into(),
            Self::Estimate => plan::estimates(issues),
            Self::DueDate => {
                let days: Vec<_> = issues.iter().map(|issue| issue.due_date).collect();
                day_choices(&days, "Remove due date", due)
            }
        }
    }
}

pub fn rows_of(replica: &Replica, issues: &[IssueId]) -> Vec<IssueRow> {
    let rows = issues.iter().filter_map(|issue| replica.issue(*issue));
    rows.cloned().collect()
}

pub fn labels<'a>(row: &IssueRow, names: &'a Names) -> impl Iterator<Item = &'a Label> {
    let has = |label: &&Label| row.parts.label_ids.contains(&label.id);
    names.labels.iter().filter(has)
}

/// The issue, or how many there are, for the head of a picker that changes them.
pub fn target(replica: &Replica, issues: &[IssueId]) -> Option<String> {
    match *issues {
        [] => None,
        [issue] => {
            let row = replica.issue(issue)?;
            Some(format!("{} {}", replica.key_of(row), row.title))
        }
        _ => Some(format!("{} issues", issues.len())),
    }
}

/// Sets `field` of issues that the replica holds.
#[component]
pub fn IssueFieldPicker(
    field: Field,
    issues: Vec<IssueId>,
    at: At,
    onpick: EventHandler<IssuePatch>,
    onclose: EventHandler,
) -> Element {
    let Workspace { replica, .. } = use_context();
    let target = use_hook(|| target(&replica.peek(), &issues));
    rsx! {
        FieldPicker {
            title: field.title(),
            target,
            at,
            choices: move |()| {
                let replica = replica.read();
                field.choices(replica.names(), &rows_of(&replica, &issues))
            },
            stays_open: field.holds_several(),
            onpick,
            onclose,
        }
    }
}

fn teams<'a>(names: &'a Names, issues: &[IssueRow]) -> Vec<&'a Team> {
    let teams = names.teams.iter();
    teams
        .filter(|team| issues.iter().any(|issue| issue.team_id == team.id))
        .collect()
}

fn statuses(names: &Names, issues: &[IssueRow]) -> Vec<Choice<IssuePatch>> {
    let teams = teams(names, issues);
    let Some((first, others)) = teams.split_first() else {
        return Vec::new();
    };
    let same = |a: &Status, b: &Status| a.name == b.name && a.category == b.category;
    let shared = first.statuses.iter().filter(|status| {
        let mut others = others.iter();
        others.all(|team| team.statuses.iter().any(|other| same(other, status)))
    });
    let choice = |status: &Status| {
        // Use status ID within one team (survives renames); use name across
        // teams so the server resolves each team's matching status.
        let to = if others.is_empty() {
            status.id.to_string()
        } else {
            status.name.clone()
        };
        let patch = IssuePatch {
            status: Some(to.into()).into(),
            ..IssuePatch::default()
        };
        let has = |issue: &IssueRow| {
            let now = names.status_of(issue.status_id);
            now.is_some_and(|now| same(now, status))
        };
        Choice {
            mark: Mark::Status(status.category, status.color.clone()),
            ..Choice::plain(patch, &status.name, "", issues.iter().all(has))
        }
    };
    shared.map(choice).collect()
}

fn priorities(issues: &[IssueRow]) -> Vec<Choice<IssuePatch>> {
    use Priority::{High, Low, Medium, None, Urgent};
    let choice = |priority: Priority| {
        let patch = IssuePatch {
            priority: Some(priority).into(),
            ..IssuePatch::default()
        };
        let now = issues.iter().all(|issue| issue.priority == priority);
        Choice {
            mark: Mark::Priority(priority),
            ..Choice::plain(patch, priority_name(priority), "", now)
        }
    };
    [Urgent, High, Medium, Low, None].map(choice).into()
}

fn assignees(names: &Names, issues: &[IssueRow]) -> Vec<Choice<IssuePatch>> {
    let assign = |to: Option<UserId>| IssuePatch {
        assignee: Some(to.map(|user| user.to_string().into())).into(),
        ..IssuePatch::default()
    };
    let is_now = |user: Option<UserId>| issues.iter().all(|issue| issue.assignee_id == user);
    let nobody = Choice {
        mark: Mark::Nobody,
        ..Choice::plain(assign(None), "Unassigned", "", is_now(None))
    };
    let mut users: Vec<_> = names.users.iter().filter(|user| user.active).collect();
    users.sort_unstable_by_key(|user| (Some(user.id) != names.me, &user.name));
    let users = users.into_iter().map(|user| {
        let id = Some(user.id);
        Choice {
            mark: Mark::from(user),
            ..Choice::plain(assign(id), &user.name, &user.username, is_now(id))
        }
    });
    std::iter::once(nobody).chain(users).collect()
}

fn labels_to_toggle(names: &Names, issues: &[IssueRow]) -> Vec<Choice<IssuePatch>> {
    let choice = |label: &Label| {
        let mut issues = issues.iter();
        let now = issues.all(|issue| issue.parts.label_ids.contains(&label.id));
        let labels = Some(vec![label.id.to_string().into()]).into();
        let mut patch = IssuePatch::default();
        if now {
            patch.remove_labels = labels;
        } else {
            patch.add_labels = labels;
        }
        Choice {
            mark: Mark::Dot(label.color.clone()),
            ..Choice::plain(patch, &label.name, "", now)
        }
    };
    names.labels.iter().map(choice).collect()
}

fn teams_to_join(names: &Names, issues: &[IssueRow]) -> Vec<Choice<IssuePatch>> {
    let choice = |team: &Team| {
        let patch = IssuePatch {
            team: Some(team.id.to_string().into()).into(),
            ..IssuePatch::default()
        };
        let now = issues.iter().all(|issue| issue.team_id == team.id);
        Choice::plain(patch, &team.name, &team.key, now)
    };
    names.teams.iter().map(choice).collect()
}

fn due(day: Option<Date>) -> IssuePatch {
    IssuePatch {
        due_date: Some(day).into(),
        ..IssuePatch::default()
    }
}
