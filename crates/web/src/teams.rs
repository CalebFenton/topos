use dioxus::prelude::*;
use topos_api::{Label, LabelPatch, Name, NewLabel, NewTeam, Ref, Team, TeamKey, TeamPatch};

use crate::delete::Delete;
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

#[component]
fn Saved(
    label: String,
    value: String,
    #[props(default = "text")] kind: &'static str,
    onsave: EventHandler<String>,
) -> Element {
    let workspace: Workspace = use_context();
    // Key on `refused` count so a server refusal remounts the uncontrolled input with the confirmed `value`.
    let refused = use_memo(move || workspace.replica.read().refusals().len());
    rsx! {
        for value in [value] {
            input {
                key: "{value} {refused}",
                "aria-label": "{label}",
                title: "{label}",
                r#type: kind,
                initial_value: "{value}",
                onchange: move |event| {
                    if event.value() != value {
                        onsave.call(event.value());
                    }
                },
            }
        }
    }
}

fn read_name(workspace: Workspace, typed: String) -> Option<Name> {
    Name::try_from(typed)
        .map_err(|why| workspace.refuse(why))
        .ok()
}

#[component]
fn TeamSettings(team: Team) -> Element {
    let workspace: Workspace = use_context();
    let of = Ref::from(team.id.to_string());
    let change = use_callback(move |patch: TeamPatch| {
        workspace.change(None, Team::update(&of, &patch));
    });
    rsx! {
        section { class: "team", "aria-label": "Team {team.name}",
            div { class: "line",
                Saved {
                    label: "Team name",
                    value: team.name.clone(),
                    onsave: move |name: String| {
                        if let Some(name) = read_name(workspace, name) {
                            change.call(TeamPatch { name: Some(name).into(), ..TeamPatch::default() });
                        }
                    },
                }
                Saved {
                    label: "Team key (previous keys continue to redirect)",
                    value: team.key.clone(),
                    onsave: move |key: String| {
                        let key = Some(TeamKey::from(key)).into();
                        change.call(TeamPatch { key, ..TeamPatch::default() });
                    },
                }
                label {
                    "Default status "
                    select {
                        onchange: move |event| {
                            let default_status = Some(Ref::from(event.value())).into();
                            change.call(TeamPatch { default_status, ..TeamPatch::default() });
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
                if let Some(named) = read_name(workspace, name()) {
                    let new = NewTeam {
                        id: None.into(),
                        key: TeamKey::from(key.take()),
                        name: named,
                    };
                    name.set(String::new());
                    workspace.change(None, Team::create(&new));
                }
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
    let of = Ref::from(label.id.to_string());
    let gone = of.clone();
    let change = use_callback(move |patch: LabelPatch| {
        workspace.change(None, Label::update(&of, &patch));
    });
    rsx! {
        li { class: "line",
            Saved {
                label: "Color for {label.name}",
                kind: "color",
                value: label.color.0.clone(),
                onsave: move |color: String| {
                    let color = color.parse().ok().into();
                    change.call(LabelPatch { color, ..LabelPatch::default() });
                },
            }
            Saved {
                label: "Label name: {label.name}",
                value: label.name.clone(),
                onsave: move |name: String| {
                    if let Some(name) = read_name(workspace, name) {
                        change.call(LabelPatch { name: Some(name).into(), ..LabelPatch::default() });
                    }
                },
            }
            Delete {
                what: label.name.clone(),
                ondelete: move |()| workspace.change(None, Label::delete(&gone)),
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
                if let Some(named) = read_name(workspace, name()) {
                    name.set(String::new());
                    let new = NewLabel { id: None.into(), name: named, color: None.into() };
                    workspace.change(None, Label::create(&new));
                }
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
