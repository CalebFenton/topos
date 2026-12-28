//! The fields of a project, as `issue_fields` has those of an issue.

use dioxus::prelude::*;
use jiff::civil::Date;
use topos_api::{Name, Names, NewProject, Project, ProjectPatch, ProjectStatus, Ref, Team};

use crate::chooser::{Choice, Mark};
use crate::field_picker::{Choices, FieldButton, day_choices};
use crate::format::date;
use crate::icons::Avatar;
use crate::session::Workspace;

pub const STATUSES: [(ProjectStatus, &str); 6] = [
    (ProjectStatus::Started, "Started"),
    (ProjectStatus::Planned, "Planned"),
    (ProjectStatus::Paused, "Paused"),
    (ProjectStatus::Backlog, "Backlog"),
    (ProjectStatus::Completed, "Completed"),
    (ProjectStatus::Canceled, "Canceled"),
];

/// What a person sets on a project beside its name and its text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectDraft {
    status: ProjectStatus,
    /// A username.
    lead: Option<String>,
    /// Team keys, at least one.
    teams: Vec<String>,
    start_date: Option<Date>,
    target_date: Option<Date>,
}

impl From<&Project> for ProjectDraft {
    fn from(project: &Project) -> Self {
        Self {
            status: project.status,
            lead: project.lead.clone(),
            teams: project.teams.clone(),
            start_date: project.start_date,
            target_date: project.target_date,
        }
    }
}

impl ProjectDraft {
    pub fn of_team(team: Option<&Team>) -> Self {
        Self {
            teams: team.map(|team| team.key.clone()).into_iter().collect(),
            ..Self::default()
        }
    }

    /// Takes in a patch that [`ProjectField::choices`] made.
    pub fn apply(&mut self, patch: ProjectPatch) {
        let ProjectPatch {
            status,
            lead,
            teams,
            start_date,
            target_date,
            ..
        } = patch;
        let written = |handle: Ref| handle.to_string();
        if let Some(lead) = lead.0 {
            self.lead = lead.map(written);
        }
        if let Some(teams) = teams.0 {
            self.teams = teams.into_iter().map(written).collect();
        }
        self.status = status.or(self.status);
        self.start_date = start_date.or(self.start_date);
        self.target_date = target_date.or(self.target_date);
    }

    pub fn named(self, name: Name) -> NewProject {
        NewProject {
            id: None.into(),
            name,
            teams: self.teams.into_iter().map(Ref::from).collect(),
            status: Some(self.status).into(),
            lead: Some(self.lead.map(Ref::from)).into(),
            start_date: Some(self.start_date).into(),
            target_date: Some(self.target_date).into(),
            description: None.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectField {
    Status,
    Lead,
    Teams,
    Start,
    Target,
}

struct Words {
    id: &'static str,
    name: &'static str,
    title: &'static str,
    empty: &'static str,
}

impl ProjectField {
    pub const ALL: [Self; 5] = [
        Self::Status,
        Self::Lead,
        Self::Teams,
        Self::Start,
        Self::Target,
    ];

    #[rustfmt::skip]
    const fn words(self) -> Words {
        let (id, name, title, empty) = match self {
            Self::Status => ("project-status", "Status", "Change status", "No status"),
            Self::Lead => ("project-lead", "Lead", "Change lead", "No lead"),
            Self::Teams => ("project-teams", "Teams", "Change teams", "No teams"),
            Self::Start => ("project-start", "Start", "Set start date", "No start date"),
            Self::Target => ("project-target", "Target", "Set target date", "No target date"),
        };
        Words { id, name, title, empty }
    }

    pub const fn name(self) -> &'static str {
        self.words().name
    }

    fn value(self, project: &ProjectDraft, names: &Names) -> Option<String> {
        match self {
            Self::Status => {
                let mut statuses = STATUSES.iter();
                let status = statuses.find(|(status, _)| *status == project.status);
                status.map(|(_, name)| (*name).to_owned())
            }
            Self::Lead => {
                let lead = project.lead.as_ref()?;
                let mut users = names.users.iter();
                let user = users.find(|user| user.username == *lead);
                Some(user.map_or(lead, |user| &user.name).clone())
            }
            Self::Teams => (!project.teams.is_empty()).then(|| project.teams.join(", ")),
            Self::Start => project.start_date.map(date),
            Self::Target => project.target_date.map(date),
        }
    }

    /// Each choice changes this field alone, so that what others change meanwhile stays.
    fn choices(self, project: &ProjectDraft, names: &Names) -> Choices<ProjectPatch> {
        match self {
            Self::Status => {
                let choice = |(status, name)| {
                    let patch = ProjectPatch {
                        status: Some(status).into(),
                        ..ProjectPatch::default()
                    };
                    Choice::plain(patch, name, "", project.status == status)
                };
                Vec::from(STATUSES.map(choice)).into()
            }
            Self::Lead => {
                let choice = |lead: Option<&str>, name: &str, mark: Mark| {
                    let patch = ProjectPatch {
                        lead: Some(lead.map(Ref::from)).into(),
                        ..ProjectPatch::default()
                    };
                    let now = project.lead.as_deref() == lead;
                    Choice {
                        mark,
                        ..Choice::plain(patch, name, lead.unwrap_or_default(), now)
                    }
                };
                let users = names.users.iter().filter(|user| user.active);
                let users = users.map(|user| choice(Some(&user.username), &user.name, user.into()));
                let nobody = choice(None, "No lead", Mark::Nobody);
                let all: Vec<_> = std::iter::once(nobody).chain(users).collect();
                all.into()
            }
            Self::Teams => {
                let choice = |team: &Team| {
                    let has = project.teams.contains(&team.key);
                    let mut teams = project.teams.clone();
                    if !has {
                        teams.push(team.key.clone());
                    } else if teams.len() > 1 {
                        teams.retain(|key| *key != team.key);
                    }
                    let teams = teams.into_iter().map(Ref::from).collect();
                    let patch = ProjectPatch {
                        teams: Some(teams).into(),
                        ..ProjectPatch::default()
                    };
                    Choice::plain(patch, &team.name, &team.key, has)
                };
                names.teams.iter().map(choice).collect::<Vec<_>>().into()
            }
            Self::Start => day_choices(&[project.start_date], "Remove start date", |day| {
                ProjectPatch {
                    start_date: Some(day).into(),
                    ..ProjectPatch::default()
                }
            }),
            Self::Target => day_choices(&[project.target_date], "Remove target date", |day| {
                ProjectPatch {
                    target_date: Some(day).into(),
                    ..ProjectPatch::default()
                }
            }),
        }
    }
}

#[component]
pub fn ProjectFieldButton(
    field: ProjectField,
    project: ProjectDraft,
    onpick: EventHandler<ProjectPatch>,
) -> Element {
    let Workspace { replica, .. } = use_context();
    // Ahead of `project` while the picker is open: a second team may be toggled before the sync
    // stream brings the first one back.
    let mut now = use_signal(|| project.clone());
    use_effect(use_reactive!(|project| now.set(project)));
    let value = field.value(&project, replica.read().names());
    let lead = project.lead.clone().filter(|_| field == ProjectField::Lead);
    let words = field.words();
    rsx! {
        FieldButton {
            id: words.id,
            title: words.title,
            label: "{words.name}: {value.as_deref().unwrap_or(\"none\")}",
            choices: move |()| field.choices(&now.read(), replica.read().names()),
            stays_open: field == ProjectField::Teams,
            onpick: move |patch: ProjectPatch| {
                now.write().apply(patch.clone());
                onpick.call(patch);
            },
            onclose: move |()| now.set(project.clone()),
            if let Some(value) = value {
                if let Some(username) = lead {
                    Avatar { name: value.clone(), username }
                }
                "{value}"
            } else {
                span { class: "quiet", {words.empty} }
            }
        }
    }
}
