use std::collections::BTreeMap;

use dioxus::prelude::*;
use topos_api::replica::Replica;
use topos_api::{Favorite, IssueRow, Name, Progress, Project, ProjectId};

use crate::api::{Failure, use_form_request};
use crate::commands::use_commands;
use crate::dialog::Dialog;
use crate::favorites::FavoriteButton;
use crate::format::date;
use crate::icons::Avatar;
use crate::keys::Place;
use crate::platform;
use crate::project_fields::{ProjectDraft, ProjectField, ProjectFieldButton, STATUSES};
use crate::route::Route;
use crate::session::{Connection, Workspace};
use crate::shell::{Main, MenuButton};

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
pub fn ProjectProgress(project: Project) -> Element {
    let session: Workspace = use_context();
    let id = project.id;
    let done = use_memo(use_reactive!(|id| {
        let replica = session.replica.read();
        let own = |issue: &IssueRow| (issue.project_id == Some(id)).then_some(());
        progress(&replica, own).remove(&()).unwrap_or_default()
    }));
    rsx! {
        ProgressBar { progress: done() }
        if let Some(day) = project.target_date {
            span { class: "count", title: "Target date", "by {date(day)}" }
        }
    }
}

#[component]
pub fn ProgressBar(progress: Progress) -> Element {
    let (done, all) = (progress.completed, progress.total());
    rsx! {
        span { class: "done", title: "{done} of {all} issues completed",
            progress { max: "{all.max(1)}", value: "{done}" }
            "{done}/{all}"
        }
    }
}

#[component]
fn CreateProject(onclose: EventHandler) -> Element {
    let workspace: Workspace = use_context();
    let form = use_form_request();
    let go = navigator();
    let mut name = use_signal(String::new);
    let mut draft = use_signal(|| {
        let replica = workspace.replica.peek();
        ProjectDraft::of_team(replica.names().teams.first())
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
    let waits = form.busy() || made().is_some();
    let create = use_callback(move |()| {
        if form.busy() || made.peek().is_some() {
            return;
        }
        if let Some(name) = form.parse::<Name>(&name.peek()) {
            let new = draft.peek().clone().named(name);
            form.send(Project::create(&new), move |project| {
                made.set(Some(project.id));
            });
        }
    });
    rsx! {
        Dialog { class: "create", label: "New project", onclose,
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
                for field in ProjectField::ALL {
                    ProjectFieldButton {
                        key: "{field:?}",
                        field,
                        project: draft(),
                        onpick: move |patch| draft.write().apply(patch),
                    }
                }
            }
            Failure { form }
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
            ProgressBar { progress }
            FavoriteButton { favorite: Favorite::project(project.id) }
        }
    }
}
