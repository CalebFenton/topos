use dioxus::prelude::*;
use topos_api::{Label, LabelPatch, Name, NewLabel, NewTeam, Ref, Team, TeamKey, TeamPatch};

use crate::delete::Delete;
use crate::inline_field::InlineField;
use crate::session::Workspace;

mod statuses;

use statuses::Statuses;

#[component]
pub fn Teams() -> Element {
    let session: Workspace = use_context();
    let replica = session.replica.read();
    rsx! {
        section {
            h2 { "Teams" }
            for team in replica.names().teams.clone() {
                TeamSettings { key: "{team.id}", team }
            }
            NewTeamForm {}
        }
        section {
            h2 { "Labels" }
            p { class: "quiet", "Shared across all teams." }
            ul { class: "lines",
                for label in replica.names().labels.clone() {
                    LabelLine { key: "{label.id}", label }
                }
            }
            NewLabelForm {}
        }
    }
}

/// The form keeps what is typed until the server has taken it.
fn read_name(workspace: Workspace, typed: &str) -> Option<Name> {
    Name::try_from(typed)
        .map_err(|why| workspace.refuse(why))
        .ok()
}

#[component]
fn TeamSettings(team: Team) -> Element {
    let workspace: Workspace = use_context();
    let id = team.id;
    let update = move |patch: &TeamPatch| Team::update(&id.to_string().into(), patch);
    rsx! {
        section { class: "team", "aria-label": "Team {team.name}",
            div { class: "line",
                InlineField {
                    label: "Team name",
                    value: team.name.clone(),
                    onsave: move |typed: String| {
                        workspace.save_name(&typed, |name| {
                            update(&TeamPatch { name: Some(name).into(), ..TeamPatch::default() })
                        }, |team| team.name)
                    },
                }
                InlineField {
                    label: "Team key (previous keys continue to redirect)",
                    value: team.key.clone(),
                    onsave: move |typed: String| {
                        let key = Some(TeamKey::from(typed)).into();
                        let patch = TeamPatch { key, ..TeamPatch::default() };
                        workspace.save(update(&patch), |team| team.key)
                    },
                }
                label {
                    "Default status "
                    select {
                        onchange: move |event| {
                            let default_status = Some(Ref::from(event.value())).into();
                            let patch = TeamPatch { default_status, ..TeamPatch::default() };
                            workspace.change(None, update(&patch));
                        },
                        for status in &team.statuses {
                            option {
                                value: "{status.id}",
                                selected: status.name == team.default_status,
                                "{status.name}"
                            }
                        }
                    }
                }
            }
            Statuses { team: team.clone() }
        }
    }
}

#[component]
fn NewTeamForm() -> Element {
    let workspace: Workspace = use_context();
    let mut key = use_signal(String::new);
    let mut name = use_signal(String::new);
    rsx! {
        form {
            class: "line new",
            onsubmit: move |event| {
                event.prevent_default();
                let Some(named) = read_name(workspace, &name.peek()) else {
                    return;
                };
                let new = NewTeam {
                    id: None.into(),
                    key: TeamKey::from(key()),
                    name: named,
                };
                let made = workspace.write(None, Team::create(&new));
                spawn(async move {
                    if made.await.is_some() {
                        name.set(String::new());
                        key.set(String::new());
                    }
                });
            },
            input {
                "aria-label": "New team name",
                placeholder: "New team",
                required: true,
                value: "{name}",
                oninput: move |event| name.set(event.value()),
            }
            input {
                "aria-label": "New team key",
                placeholder: "KEY",
                required: true,
                maxlength: 10,
                value: "{key}",
                oninput: move |event| key.set(event.value()),
            }
            button { "Add team" }
        }
    }
}

#[component]
fn LabelLine(label: Label) -> Element {
    let workspace: Workspace = use_context();
    let id = label.id;
    let update = move |patch: &LabelPatch| Label::update(&id.to_string().into(), patch);
    rsx! {
        li { class: "line",
            InlineField {
                label: "Color for {label.name}",
                kind: "color",
                value: label.color.0.clone(),
                onsave: move |typed: String| {
                    let color = typed.parse().ok().into();
                    let patch = LabelPatch { color, ..LabelPatch::default() };
                    workspace.save(update(&patch), |label| label.color.0)
                },
            }
            InlineField {
                label: "Label name: {label.name}",
                value: label.name.clone(),
                onsave: move |typed: String| {
                    workspace.save_name(&typed, |name| {
                        update(&LabelPatch { name: Some(name).into(), ..LabelPatch::default() })
                    }, |label| label.name)
                },
            }
            Delete {
                what: label.name.clone(),
                ondelete: move |()| workspace.change(None, Label::delete(&id.to_string().into())),
                "Removed from all issues."
            }
        }
    }
}

#[component]
fn NewLabelForm() -> Element {
    let workspace: Workspace = use_context();
    let mut name = use_signal(String::new);
    rsx! {
        form {
            class: "line new",
            onsubmit: move |event| {
                event.prevent_default();
                let Some(named) = read_name(workspace, &name.peek()) else {
                    return;
                };
                let new = NewLabel { id: None.into(), name: named, color: None.into() };
                let made = workspace.write(None, Label::create(&new));
                spawn(async move {
                    if made.await.is_some() {
                        name.set(String::new());
                    }
                });
            },
            input {
                "aria-label": "New label name",
                placeholder: "New label",
                required: true,
                value: "{name}",
                oninput: move |event| name.set(event.value()),
            }
            button { "Add label" }
        }
    }
}
