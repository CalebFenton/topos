use std::collections::BTreeMap;

use dioxus::prelude::*;
use jiff::civil::Date;
use topos_api::replica::Replica;
use topos_api::{
    Favorite, IssueRow, Name, Names, NewProject, Progress, Project, ProjectId, ProjectPatch,
    ProjectStatus, Ref, Team,
};

use crate::call::{Failure, use_calls};
use crate::chooser::{At, Choice, Chooser, Mark, matching};
use crate::favorites::FavoriteButton;
use crate::icons::Avatar;
use crate::keys::Place;
use crate::overlay::use_commands;
use crate::picker::{DayPicker, plain};
use crate::platform;
use crate::route::Route;
use crate::session::{Connection, Workspace};
use crate::shell::{Main, MenuButton};
use crate::written::date;

const STATUSES: [(ProjectStatus, &str); 6] = [
    (ProjectStatus::Started, "Started"),
    (ProjectStatus::Planned, "Planned"),
    (ProjectStatus::Paused, "Paused"),
    (ProjectStatus::Backlog, "Backlog"),
    (ProjectStatus::Completed, "Completed"),
    (ProjectStatus::Canceled, "Canceled"),
];

pub fn progress<K: Ord>(
    replica: &Replica,
    of: impl Fn(&IssueRow) -> Option<K>,
) -> BTreeMap<K, Progress> {
    let mut all = BTreeMap::<_, Progress>::new();
    for issue in replica.issues() {
        if let Some(key) = of(issue)
            && let Some(status) = replica.names().status_of(issue.status_id)
        {
            all.entry(key).or_default().add(status.category, 1);
        }
    }
    all
}

#[component]
pub fn Goal(project: Project) -> Element {
    let session: Workspace = use_context();
    let id = project.id;
    let done = use_memo(use_reactive!(|id| {
        let replica = session.replica.read();
        let own = |issue: &IssueRow| (issue.project_id == Some(id)).then_some(());
        progress(&replica, own).remove(&()).unwrap_or_default()
    }));
    rsx! {
        Done { progress: done() }
        if let Some(day) = project.target_date {
            span { class: "count", title: "Target date", "by {date(day)}" }
        }
    }
}

#[component]
pub fn Done(progress: Progress) -> Element {
    let (done, all) = (progress.completed, progress.total());
    rsx! {
        span { class: "done", title: "{done} of {all} issues completed",
            progress { max: "{all.max(1)}", value: "{done}" }
            "{done}/{all}"
        }
    }
}

/// What a person sets on a project beside its name and its text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    status: ProjectStatus,
    /// A username.
    lead: Option<String>,
    /// Team keys, at least one.
    teams: Vec<String>,
    start: Option<Date>,
    target: Option<Date>,
}

impl From<&Project> for Facts {
    fn from(project: &Project) -> Self {
        Self {
            status: project.status,
            lead: project.lead.clone(),
            teams: project.teams.clone(),
            start: project.start_date,
            target: project.target_date,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fact {
    Status,
    Lead,
    Teams,
    Start,
    Target,
}

impl Fact {
    pub const ALL: [Self; 5] = [
        Self::Status,
        Self::Lead,
        Self::Teams,
        Self::Start,
        Self::Target,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Status => "Status",
            Self::Lead => "Lead",
            Self::Teams => "Teams",
            Self::Start => "Start",
            Self::Target => "Target",
        }
    }

    const fn id(self) -> &'static str {
        match self {
            Self::Status => "project-status",
            Self::Lead => "project-lead",
            Self::Teams => "project-teams",
            Self::Start => "project-start",
            Self::Target => "project-target",
        }
    }

    const fn title(self) -> &'static str {
        match self {
            Self::Status => "Change status",
            Self::Lead => "Change lead",
            Self::Teams => "Change teams",
            Self::Start => "Set start date",
            Self::Target => "Set target date",
        }
    }

    const fn nothing(self) -> &'static str {
        match self {
            Self::Status => "No status",
            Self::Lead => "No lead",
            Self::Teams => "No teams",
            Self::Start => "No start date",
            Self::Target => "No target date",
        }
    }

    fn shown(self, facts: &Facts, names: &Names) -> Option<String> {
        match self {
            Self::Status => {
                let status = STATUSES.iter().find(|(status, _)| *status == facts.status);
                status.map(|(_, name)| (*name).to_owned())
            }
            Self::Lead => facts.lead.as_ref().map(|lead| {
                let user = names.users.iter().find(|user| user.username == *lead);
                user.map_or(lead, |user| &user.name).clone()
            }),
            Self::Teams => (!facts.teams.is_empty()).then(|| facts.teams.join(", ")),
            Self::Start => facts.start.map(date),
            Self::Target => facts.target.map(date),
        }
    }

    /// Each choice holds the facts as they are after it.
    fn choices(self, facts: &Facts, names: &Names) -> Vec<Choice<Facts>> {
        match self {
            Self::Status => {
                let choice = |(status, name)| {
                    let after = Facts {
                        status,
                        ..facts.clone()
                    };
                    plain(after, name, String::new(), facts.status == status)
                };
                STATUSES.map(choice).into()
            }
            Self::Lead => {
                let choice = |lead: Option<&str>, name: &str, mark: Mark| {
                    let after = Facts {
                        lead: lead.map(str::to_owned),
                        ..facts.clone()
                    };
                    let now = facts.lead.as_deref() == lead;
                    Choice {
                        mark,
                        ..plain(after, name, lead.unwrap_or_default().to_owned(), now)
                    }
                };
                let users = names.users.iter().filter(|user| user.active);
                let users = users.map(|user| choice(Some(&user.username), &user.name, user.into()));
                std::iter::once(choice(None, "No lead", Mark::Nobody))
                    .chain(users)
                    .collect()
            }
            Self::Teams => {
                let choice = |team: &Team| {
                    let has = facts.teams.contains(&team.key);
                    let mut teams = facts.teams.clone();
                    if !has {
                        teams.push(team.key.clone());
                    } else if teams.len() > 1 {
                        teams.retain(|key| *key != team.key);
                    }
                    let after = Facts {
                        teams,
                        ..facts.clone()
                    };
                    plain(after, &team.name, team.key.clone(), has)
                };
                names.teams.iter().map(choice).collect()
            }
            // `DayPicker` offers the days.
            Self::Start | Self::Target => Vec::new(),
        }
    }

    /// Changes this fact alone, so that what others change meanwhile stays.
    pub fn patch(self, facts: Facts) -> ProjectPatch {
        let none = ProjectPatch::default();
        match self {
            Self::Status => ProjectPatch {
                status: Some(facts.status).into(),
                ..none
            },
            Self::Lead => ProjectPatch {
                lead: Some(facts.lead.map(Ref::from)).into(),
                ..none
            },
            Self::Teams => ProjectPatch {
                teams: Some(facts.teams.into_iter().map(Ref::from).collect()).into(),
                ..none
            },
            Self::Start => ProjectPatch {
                start_date: Some(facts.start).into(),
                ..none
            },
            Self::Target => ProjectPatch {
                target_date: Some(facts.target).into(),
                ..none
            },
        }
    }
}

/// A fact as a button that opens its picker below itself.
#[component]
pub fn FactButton(fact: Fact, facts: Facts, onpick: EventHandler<Facts>) -> Element {
    let Workspace { replica, .. } = use_context();
    let mut asking = use_signal(|| None::<(f64, f64)>);
    let value = fact.shown(&facts, replica.read().names());
    let lead = facts.lead.clone().filter(|_| fact == Fact::Lead);
    let said = value.as_deref().unwrap_or("none");
    rsx! {
        button {
            id: fact.id(),
            r#type: "button",
            class: "chip",
            title: fact.title(),
            "aria-label": "{fact.name()}: {said}",
            "aria-haspopup": "dialog",
            onclick: move |_| {
                let corner = platform::corner(fact.id());
                asking.set(Some(corner.unwrap_or_else(platform::middle)));
            },
            if let Some(value) = &value {
                if let Some(username) = lead {
                    Avatar { name: value.clone(), username }
                }
                "{value}"
            } else {
                span { class: "quiet", {fact.nothing()} }
            }
        }
        if let Some((x, y)) = asking() {
            FactPicker {
                fact,
                start: facts,
                x,
                y: y + 4.0,
                onpick,
                onclose: move |()| asking.set(None),
            }
        }
    }
}

/// Holds the facts itself while it is open: a second team may be toggled before
/// the sync stream brings the first one back.
#[component]
fn FactPicker(
    fact: Fact,
    start: Facts,
    x: f64,
    y: f64,
    onpick: EventHandler<Facts>,
    onclose: EventHandler,
) -> Element {
    let Workspace { replica, .. } = use_context();
    let mut now = use_signal(|| start);
    let day = match fact {
        Fact::Start => Some((now.read().start, "Remove start date")),
        Fact::Target => Some((now.read().target, "Remove target date")),
        _ => None,
    };
    if let Some((day, clear)) = day {
        let pick = move |day: Option<Date>| {
            let facts = now.peek().clone();
            onclose.call(());
            onpick.call(match fact {
                Fact::Start => Facts {
                    start: day,
                    ..facts
                },
                _ => Facts {
                    target: day,
                    ..facts
                },
            });
        };
        return rsx! {
            DayPicker { title: fact.title(), clear, now: vec![day], x, y, onpick: pick, onclose }
        };
    }
    rsx! {
        Chooser {
            title: fact.title(),
            at: At::Corner { x, y },
            find: move |words: String| {
                let replica = replica.peek();
                matching(&fact.choices(&now.read(), replica.names()), &words)
            },
            onpick: move |facts: Facts| {
                // Keep the team picker open so several teams can be toggled in one pass.
                if fact == Fact::Teams {
                    now.set(facts.clone());
                } else {
                    onclose.call(());
                }
                onpick.call(facts);
            },
            onclose,
        }
    }
}

#[component]
fn CreateProject(onclose: EventHandler) -> Element {
    let workspace: Workspace = use_context();
    let calls = use_calls();
    let go = navigator();
    let mut name = use_signal(String::new);
    let mut facts = use_signal(|| {
        let replica = workspace.replica.peek();
        let first = replica.names().teams.first();
        Facts {
            teams: first.map(|team| team.key.clone()).into_iter().collect(),
            ..Facts::default()
        }
    });
    let mut made = use_signal(|| None::<ProjectId>);
    // Go only when the sync stream has brought the project, or its page would call it missing.
    use_effect(move || {
        let known = made().filter(|id| {
            let replica = workspace.replica.read();
            replica.names().project_of(*id).is_some()
        });
        if let Some(id) = known {
            onclose.call(());
            go.push(Route::ProjectPage {
                workspace: workspace.slug(),
                project: id.to_string(),
            });
        }
    });
    let waits = calls.busy() || made().is_some();
    let create = use_callback(move |()| {
        if calls.busy() || made.peek().is_some() {
            return;
        }
        if let Some(name) = calls.read::<Name>(&name.peek()) {
            let new = new_project(name, facts.peek().clone());
            calls.send(Project::create(&new), move |project| {
                made.set(Some(project.id));
            });
        }
    });
    rsx! {
        dialog {
            class: "create",
            "aria-label": "New project",
            onmounted: move |event| platform::show_modal(&event.data()),
            oncancel: move |event| {
                event.prevent_default();
                onclose.call(());
            },
            input {
                class: "title",
                "aria-label": "Name",
                placeholder: "Project name",
                autofocus: true,
                autocomplete: "off",
                maxlength: 100,
                oninput: move |event| name.set(event.value()),
                onkeydown: move |event| {
                    if event.key() == Key::Enter && !event.is_composing() {
                        event.prevent_default();
                        create.call(());
                    }
                },
            }
            div { class: "chips line",
                for fact in Fact::ALL {
                    FactButton {
                        key: "{fact.id()}",
                        fact,
                        facts: facts(),
                        onpick: move |to| facts.set(to),
                    }
                }
            }
            Failure { calls }
            div { class: "actions",
                button { r#type: "button", class: "quiet", onclick: move |_| onclose.call(()), "Cancel" }
                button {
                    r#type: "button",
                    class: "main",
                    disabled: waits,
                    onclick: move |_| create.call(()),
                    "Create project"
                }
            }
        }
    }
}

fn new_project(name: Name, facts: Facts) -> NewProject {
    NewProject {
        id: None.into(),
        name,
        teams: facts.teams.into_iter().map(Ref::from).collect(),
        status: Some(facts.status).into(),
        lead: Some(facts.lead.map(Ref::from)).into(),
        start_date: Some(facts.start).into(),
        target_date: Some(facts.target).into(),
        description: None.into(),
    }
}

#[component]
pub fn Projects(workspace: String) -> Element {
    let session: Workspace = use_context();
    use_commands(Place::Other, |_| false);
    use_effect(|| platform::set_title("Projects · Topos"));
    let mut creating = use_signal(|| false);
    let counted = use_memo(move || progress(&session.replica.read(), |issue| issue.project_id));
    let replica = session.replica.read();
    let projects = &replica.names().projects;
    let groups = STATUSES.map(|(status, name)| {
        let here = projects.iter().filter(|project| project.status == status);
        (name, here.cloned().collect::<Vec<_>>())
    });
    rsx! {
        header {
            MenuButton {}
            h1 { "Projects" }
            if session.is_loaded() {
                button { class: "act", onclick: move |_| creating.set(true), "New project" }
            }
            Connection {}
        }
        Main {
            div { class: "narrow",
                if !session.is_loaded() {
                    p { class: "quiet", "Loading…" }
                } else if projects.is_empty() {
                    div {
                        p { class: "quiet", "No projects yet. Group related issues across teams into a project." }
                        button { class: "main", onclick: move |_| creating.set(true), "Create project" }
                    }
                }
                for (name, projects) in groups {
                    if !projects.is_empty() {
                        section { key: "{name}",
                            h2 { "{name}" }
                            ul { class: "lines",
                                for project in projects {
                                    ProjectLine {
                                        key: "{project.id}",
                                        progress: counted.read().get(&project.id).copied().unwrap_or_default(),
                                        project,
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if creating() {
            CreateProject { onclose: move |()| creating.set(false) }
        }
    }
}

#[component]
fn ProjectLine(project: Project, progress: Progress) -> Element {
    let session: Workspace = use_context();
    let to = Route::ProjectPage {
        workspace: session.slug(),
        project: project.id.to_string(),
    };
    let replica = session.replica.read();
    let mut users = replica.names().users.iter();
    let lead = users.find(|user| project.lead.as_ref() == Some(&user.username));
    rsx! {
        li { class: "item",
            Link { to,
                span { class: "title", "{project.name}" }
                if let Some(lead) = lead {
                    small { title: "Lead: {lead.name}",
                        Avatar { name: lead.name.clone(), username: lead.username.clone() }
                    }
                }
                if let Some(day) = project.target_date {
                    small { "by {date(day)}" }
                }
            }
            Done { progress }
            FavoriteButton { favorite: Favorite::project(project.id) }
        }
    }
}
