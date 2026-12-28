mod plan;

use dioxus::prelude::*;
use jiff::civil::Date;
use topos_api::replica::Replica;
use topos_api::{IssueId, IssuePatch, IssueRow, Label, Names, Priority, Status, Team, UserId};

use crate::chooser::{At, Choice, Chooser, Mark, matching};
use crate::icons::priority_name;
use crate::keys::{BINDINGS, shown};
use crate::platform;
use crate::session::Workspace;
use crate::written::date;

use plan::Day;
pub use plan::points;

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

impl Field {
    pub const fn title(self) -> &'static str {
        match self {
            Self::Status => "Change status",
            Self::Priority => "Change priority",
            Self::Assignee => "Change assignee",
            Self::Labels => "Change labels",
            Self::Project => "Change project",
            Self::Milestone => "Change milestone",
            Self::Cycle => "Change cycle",
            Self::Team => "Move to team",
            Self::Estimate => "Set estimate",
            Self::DueDate => "Set due date",
        }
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

    pub fn choices(self, replica: &Replica, issues: &[IssueId]) -> Vec<Choice<IssuePatch>> {
        self.offered(replica.names(), &rows_of(replica, issues))
    }

    fn offered(self, names: &Names, issues: &[IssueRow]) -> Vec<Choice<IssuePatch>> {
        let all = |has: &dyn Fn(&IssueRow) -> bool| issues.iter().all(has);
        match self {
            Self::Status => statuses(names, issues),
            Self::Priority => {
                use Priority::{High, Low, Medium, None, Urgent};
                let choice = |priority: Priority| {
                    let patch = IssuePatch {
                        priority: Some(priority).into(),
                        ..IssuePatch::default()
                    };
                    let now = all(&|issue| issue.priority == priority);
                    Choice {
                        mark: Mark::Priority(priority),
                        ..plain(patch, priority_name(priority), String::new(), now)
                    }
                };
                [Urgent, High, Medium, Low, None].map(choice).into()
            }
            Self::Assignee => {
                let mut users: Vec<_> = names.users.iter().filter(|user| user.active).collect();
                users.sort_unstable_by_key(|user| (Some(user.id) != names.me, &user.name));
                let is_now = |user: Option<UserId>| all(&|issue| issue.assignee_id == user);
                let nobody = Choice {
                    mark: Mark::Nobody,
                    ..plain(assign(None), "Unassigned", String::new(), is_now(None))
                };
                let users = users.into_iter().map(|user| {
                    let id = Some(user.id);
                    Choice {
                        mark: Mark::from(user),
                        ..plain(assign(id), &user.name, user.username.clone(), is_now(id))
                    }
                });
                std::iter::once(nobody).chain(users).collect()
            }
            Self::Project => plan::projects(names, issues),
            Self::Milestone => plan::milestones(names, issues),
            Self::Cycle => plan::cycles(names, issues),
            Self::Team => {
                let choice = |team: &Team| {
                    let patch = IssuePatch {
                        team: Some(team.id.to_string().into()).into(),
                        ..IssuePatch::default()
                    };
                    let now = all(&|issue| issue.team_id == team.id);
                    plain(patch, &team.name, team.key.clone(), now)
                };
                names.teams.iter().map(choice).collect()
            }
            Self::Labels => {
                let choice = |label: &Label| {
                    let now = all(&|issue| issue.parts.label_ids.contains(&label.id));
                    Choice {
                        mark: Mark::Dot(label.color.clone()),
                        ..plain(toggle(label, now), &label.name, String::new(), now)
                    }
                };
                names.labels.iter().map(choice).collect()
            }
            Self::Estimate => plan::estimates(issues),
            // `DayPicker` offers the days.
            Self::DueDate => Vec::new(),
        }
    }
}

fn rows_of(replica: &Replica, issues: &[IssueId]) -> Vec<IssueRow> {
    let rows = issues.iter().filter_map(|issue| replica.issue(*issue));
    rows.cloned().collect()
}

pub fn plain<T>(value: T, name: &str, detail: String, now: bool) -> Choice<T> {
    Choice {
        value,
        name: name.to_owned(),
        detail,
        why: None,
        mark: Mark::None,
        now,
    }
}

/// Finds `words` among `choices`, with the value that the words spell out first.
fn typed_first<T: Clone + PartialEq>(
    typed: Option<Choice<T>>,
    choices: &[Choice<T>],
    words: &str,
) -> Vec<Choice<T>> {
    let mut found = matching(choices, words);
    if let Some(typed) = typed {
        found.retain(|choice| choice.value != typed.value);
        let mut known = choices.iter();
        let known = known.find(|choice| choice.value == typed.value).cloned();
        found.insert(0, known.unwrap_or(typed));
    }
    found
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
        let now = issues.iter().all(has);
        Choice {
            mark: Mark::Status(status.category, status.color.clone()),
            ..plain(patch, &status.name, String::new(), now)
        }
    };
    shared.map(choice).collect()
}

#[component]
pub fn Picker(
    field: Field,
    issues: Vec<IssueId>,
    x: f64,
    y: f64,
    onpick: EventHandler<IssuePatch>,
    onclose: EventHandler,
) -> Element {
    let Workspace { replica, .. } = use_context();
    let target = use_hook(|| {
        let replica = replica.peek();
        match issues[..] {
            [issue] => replica
                .issue(issue)
                .map(|row| format!("{} {}", replica.key_of(row), row.title)),
            _ => Some(format!("{} issues", issues.len())),
        }
    });
    let rows = move |()| rows_of(&replica.read(), &issues);
    rsx! {
        FieldPicker { field, target, x, y, rows, onpick, onclose }
    }
}

/// `rows` are the issues to change: those of the replica, or one that is still being written.
#[component]
pub fn FieldPicker(
    field: Field,
    target: Option<String>,
    x: f64,
    y: f64,
    rows: Callback<(), Vec<IssueRow>>,
    onpick: EventHandler<IssuePatch>,
    onclose: EventHandler,
) -> Element {
    let Workspace { replica, .. } = use_context();
    // Snapshot choices on open so items stay stable; `Labels` recomputes
    // reactively because the picker stays open to toggle multiple labels.
    let (choices, days) = use_hook(|| {
        let rows = rows.call(());
        let days: Vec<_> = rows.iter().map(|row| row.due_date).collect();
        (field.offered(replica.peek().names(), &rows), days)
    });
    if field == Field::DueDate {
        return rsx! {
            DayPicker {
                title: field.title(),
                target,
                clear: "Remove due date",
                now: days,
                x,
                y,
                onpick: move |day| onpick.call(due(day)),
                onclose,
            }
        };
    }
    let find = move |words: String| match field {
        Field::Labels => {
            let choices = field.offered(replica.read().names(), &rows.call(()));
            matching(&choices, &words)
        }
        Field::Estimate => typed_first(plan::typed_estimate(&words), &choices, &words),
        _ => matching(&choices, &words),
    };
    rsx! {
        Chooser {
            title: field.title(),
            target,
            at: At::Corner { x, y },
            find,
            onpick,
            onclose,
        }
    }
}

/// `now` has the day of each object to change; `clear` names the choice of no day.
#[component]
pub fn DayPicker(
    title: String,
    target: Option<String>,
    clear: &'static str,
    now: Vec<Option<Date>>,
    x: f64,
    y: f64,
    onpick: EventHandler<Option<Date>>,
    onclose: EventHandler,
) -> Element {
    let mut browsing = use_signal(|| false);
    let choices = use_hook(|| plan::days(&now, clear, platform::today()));
    if browsing() {
        return rsx! {
            Calendar { title, x, y, onpick: move |day| onpick.call(Some(day)), onclose }
        };
    }
    rsx! {
        Chooser {
            title,
            target,
            at: At::Corner { x, y },
            find: move |words: String| plan::find_day(&choices, &words, platform::today()),
            onpick: move |picked: Day| match picked {
                Day::Set(day) => onpick.call(day),
                Day::Browse => browsing.set(true),
            },
            onclose,
        }
    }
}

/// A day as a button that opens a `DayPicker` below itself.
#[component]
pub fn DayButton(
    id: String,
    title: String,
    clear: &'static str,
    now: Option<Date>,
    onpick: EventHandler<Option<Date>>,
) -> Element {
    let mut asking = use_signal(|| None::<(f64, f64)>);
    let below = id.clone();
    rsx! {
        button {
            id,
            r#type: "button",
            class: "chip",
            title: "{title}",
            "aria-haspopup": "dialog",
            onclick: move |_| {
                let corner = platform::corner(&below);
                asking.set(Some(corner.unwrap_or_else(platform::middle)));
            },
            if let Some(day) = now {
                {date(day)}
            } else {
                span { class: "quiet", "{title}" }
            }
        }
        if let Some((x, y)) = asking() {
            DayPicker {
                title: title.clone(),
                clear,
                now: vec![now],
                x,
                y: y + 4.0,
                onpick: move |day| {
                    asking.set(None);
                    onpick.call(day);
                },
                onclose: move |()| asking.set(None),
            }
        }
    }
}

/// Holds what is typed until Enter: a date input reports `0002-01-01` on the way to `2027-01-01`.
#[component]
fn Calendar(
    title: String,
    x: f64,
    y: f64,
    onpick: EventHandler<Date>,
    onclose: EventHandler,
) -> Element {
    let mut typed = use_signal(|| None::<Date>);
    rsx! {
        dialog {
            class: "picker",
            style: "--x: {x}px; --y: {y}px",
            "aria-label": "{title}",
            onmounted: move |event| platform::show_modal(&event.data()),
            oncancel: move |event| {
                event.prevent_default();
                onclose.call(());
            },
            onclick: move |_| onclose.call(()),
            form {
                class: "calendar",
                onclick: move |event| event.stop_propagation(),
                onsubmit: move |event| {
                    event.prevent_default();
                    // The picker may stand in another form.
                    event.stop_propagation();
                    if let Some(day) = typed() {
                        onpick.call(day);
                    }
                },
                input {
                    r#type: "date",
                    "aria-label": "{title}",
                    autofocus: true,
                    min: "1000-01-01",
                    oninput: move |event| {
                        let day = event.value().parse::<Date>().ok();
                        typed.set(day.filter(|day| day.year() >= 1000));
                    },
                }
                button { disabled: typed().is_none(), "Set date" }
            }
        }
    }
}

fn toggle(label: &Label, has: bool) -> IssuePatch {
    let labels = Some(vec![label.id.to_string().into()]).into();
    if has {
        IssuePatch {
            remove_labels: labels,
            ..IssuePatch::default()
        }
    } else {
        IssuePatch {
            add_labels: labels,
            ..IssuePatch::default()
        }
    }
}

fn assign(to: Option<UserId>) -> IssuePatch {
    IssuePatch {
        assignee: Some(to.map(|user| user.to_string().into())).into(),
        ..IssuePatch::default()
    }
}

fn due(day: Option<Date>) -> IssuePatch {
    IssuePatch {
        due_date: Some(day).into(),
        ..IssuePatch::default()
    }
}
