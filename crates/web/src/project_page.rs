use std::collections::BTreeMap;

use dioxus::prelude::*;
use jiff::civil::Date;
use topos_api::filter::quoted;
use topos_api::{
    Favorite, IssueRow, Milestone, MilestoneId, MilestonePatch, Name, NewMilestone, Position,
    Progress, Project, ProjectId, ProjectPatch, Ref,
};

use crate::commands::{Back, use_commands};
use crate::delete::Delete;
use crate::description::Description;
use crate::favorites::FavoriteButton;
use crate::field_picker::{FieldButton, day_choices};
use crate::filter_presets::{ListScope, STAGES};
use crate::format::{When, Who, date};
use crate::icons::{Glyph, Icon};
use crate::inline_field::InlineField;
use crate::keys::{Command, Place};
use crate::platform;
use crate::project_fields::{ProjectDraft, ProjectField, ProjectFieldButton};
use crate::projects::{ProgressBar, progress};
use crate::route::Route;
use crate::saved_text::{Text, take};
use crate::session::{Connection, Workspace};
use crate::shell::{Main, MenuButton};
use crate::text_of::TextOf;

#[component]
pub fn ProjectPage(workspace: String, project: ReadSignal<String>) -> Element {
    let session: Workspace = use_context();
    let found = use_memo(move || {
        let replica = session.replica.read();
        let found = replica.names().project(&Ref::from(project()));
        found.ok().cloned()
    });
    rsx! {
        // Key on `project.id` to remount `OpenProject` and reset per-project signals on navigation.
        for project in found() {
            OpenProject { key: "{project.id}", project }
        }
        if found.read().is_none() {
            Missing { workspace }
        }
    }
}

#[component]
fn Missing(workspace: String) -> Element {
    let session: Workspace = use_context();
    use_commands(Place::Other, |_| false);
    rsx! {
        header {
            MenuButton {}
            Back { to: Route::Projects { workspace: workspace.clone() }, name: "Projects" }
            Connection {}
        }
        Main {
            if session.is_loaded() {
                div { class: "notice",
                    h1 { "Project not found" }
                    p { "This project was deleted or the URL is invalid." }
                    Link { to: Route::Projects { workspace }, "Back to projects" }
                }
            } else {
                p { class: "quiet", "Loading…" }
            }
        }
    }
}

#[component]
fn OpenProject(project: Project) -> Element {
    let workspace: Workspace = use_context();
    let id = project.id;
    let mut writing = use_signal(|| false);
    let text = use_signal(|| None::<Text>);
    let mut refused = use_signal(|| None::<String>);
    use_commands(Place::Project, move |command| {
        match command {
            Command::EditDescription => writing.set(true),
            Command::Favorite => workspace.toggle_favorite(Favorite::project(id)),
            _ => return false,
        }
        true
    });
    let name = project.name.clone();
    use_effect(use_reactive!(|name| {
        platform::set_title(&format!("{name} · Topos"));
    }));
    let version = project.description_version;
    // Replica syncs `descriptionVersion` without the body; refetch only when a newer version arrives.
    use_resource(use_reactive!(|version| async move {
        let is_here = |text: &Text| text.version >= version;
        if text.peek().as_ref().is_some_and(is_here) {
            return;
        }
        match workspace.read(Project::get(&id.to_string().into())).await {
            Ok(read) => {
                refused.set(None);
                take(
                    text,
                    Text {
                        markdown: read.description.unwrap_or_default(),
                        version: read.description_version,
                    },
                );
            }
            Err(error) => refused.set(Some(format!("Could not load description: {error}"))),
        }
    }));
    let shown = use_memo(move || {
        let text = text.read();
        text.as_ref()
            .filter(|text| !text.markdown.is_empty())
            .map(|text| text.version)
    });
    let written = use_resource(move || async move {
        let version = shown()?.to_string().into();
        let call = Project::description_version(&id.to_string().into(), &version);
        // The text itself says when it cannot be loaded. Without this there is no author line.
        workspace.read(call).await.ok()
    });
    let written = written.read().clone().flatten();
    let written = written.filter(|written| Some(written.version) == shown());
    let by = written.map(|written| (written.actor, written.at));
    rsx! {
        Bar { project: project.clone() }
        Main {
            article {
                div { class: "heading-of-page",
                    InlineField {
                        class: "title",
                        label: "Project name",
                        value: project.name.clone(),
                        onsave: move |typed: String| {
                            workspace.save_name(&typed, |name| {
                                let patch = ProjectPatch { name: Some(name).into(), ..ProjectPatch::default() };
                                Project::update(&id.to_string().into(), &patch)
                            }, |project| project.name)
                        },
                    }
                }
                Rail { project: project.clone() }
                div { class: "text",
                    Description { of: TextOf::Project(id), text, refused, by, writing }
                    Milestones { project }
                }
            }
        }
    }
}

fn use_progress<K: Ord + 'static>(
    project: ProjectId,
    of: impl Fn(&IssueRow) -> K + Copy + 'static,
) -> Memo<BTreeMap<K, Progress>> {
    let workspace: Workspace = use_context();
    use_memo(move || {
        let own = |issue: &IssueRow| (issue.project_id == Some(project)).then(|| of(issue));
        progress(&workspace.replica.read(), own)
    })
}

#[component]
fn Bar(project: Project) -> Element {
    let workspace: Workspace = use_context();
    let progress = use_progress(project.id, |_| ());
    let progress = progress.read().get(&()).copied().unwrap_or_default();
    let counts = [
        progress.started + progress.unstarted,
        progress.backlog,
        progress.total() + progress.canceled,
    ];
    let scope = ListScope::Project(project.id);
    let replica = workspace.replica.read();
    let names = replica.names();
    rsx! {
        header {
            MenuButton {}
            Back { to: Route::Projects { workspace: workspace.slug() }, name: "Projects" }
            h1 { "{project.name}" }
            FavoriteButton { favorite: Favorite::project(project.id) }
            div { class: "stages",
                Link {
                    class: "here",
                    to: Route::ProjectPage { workspace: workspace.slug(), project: project.id.to_string() },
                    "Overview"
                }
                for (place, ((name, _), count)) in STAGES.into_iter().zip(counts).enumerate() {
                    Link { key: "{name}", to: Route::issues(workspace.slug(), &scope.stage(place, names)),
                        "{name} "
                        span { class: "count", "{count}" }
                    }
                }
            }
            ProgressBar { progress }
            Connection {}
        }
    }
}

#[component]
fn Rail(project: Project) -> Element {
    let workspace: Workspace = use_context();
    let id = project.id;
    let go = navigator();
    let delete = move |()| {
        let call = Project::delete(&id.to_string().into());
        workspace.change_then(None, call, move |()| {
            let workspace = workspace.slug();
            go.push(Route::Projects { workspace });
        });
    };
    rsx! {
        dl { class: "fields",
            for field in ProjectField::ALL {
                dt { key: "{field:?}", class: "stays", {field.name()} }
                dd {
                    ProjectFieldButton {
                        field,
                        project: ProjectDraft::from(&project),
                        onpick: move |patch| {
                            workspace.change(None, Project::update(&id.to_string().into(), &patch));
                        },
                    }
                }
            }
            dt { class: "less", "Created" }
            dd { class: "less",
                Who { actor: project.created_by.clone() }
                When { at: project.created_at }
            }
            dt {}
            dd {
                Delete { what: project.name.clone(), ondelete: delete, Leaves { project: id } }
            }
        }
    }
}

/// A component of its own because the count reads every issue: it mounts only
/// when `Delete` asks.
#[component]
fn Leaves(project: ProjectId) -> Element {
    let counted = use_progress(project, |_| ());
    let progress = counted.read().get(&()).copied().unwrap_or_default();
    match progress.total() + progress.canceled {
        0 => rsx! { "Deletes description and milestones. This cannot be undone." },
        1 => rsx! { "1 issue is assigned to this project. Reassign it first." },
        n => rsx! { "{n} issues are assigned to this project. Reassign them first." },
    }
}

#[component]
fn Milestones(project: Project) -> Element {
    let workspace: Workspace = use_context();
    let counted = use_progress(project.id, |issue| issue.milestone_id);
    let done = move |milestone: MilestoneId| {
        let counted = counted.read();
        counted.get(&Some(milestone)).copied().unwrap_or_default()
    };
    let all = {
        let replica = workspace.replica.read();
        ListScope::Project(project.id).stage(STAGES.len() - 1, replica.names())
    };
    let last = project.milestones.len().saturating_sub(1);
    rsx! {
        section { "aria-label": "Milestones",
            h2 { "Milestones" }
            ul { class: "lines",
                for (place, milestone) in project.milestones.into_iter().enumerate() {
                    MilestoneLine {
                        key: "{milestone.id}",
                        project: project.id,
                        to: Route::issues(
                            workspace.slug(),
                            &format!("{all} milestone:{}", quoted(milestone.name.clone())),
                        ),
                        progress: done(milestone.id),
                        milestone,
                        place,
                        is_last: place == last,
                    }
                }
            }
            AddMilestone { project: project.id }
        }
    }
}

#[component]
fn MilestoneLine(
    project: ProjectId,
    milestone: Milestone,
    place: usize,
    is_last: bool,
    to: Route,
    progress: Progress,
) -> Element {
    let workspace: Workspace = use_context();
    let id = milestone.id;
    let name = milestone.name;
    let change = use_callback(move |patch: MilestonePatch| {
        let (project, milestone) = (project.to_string().into(), id.to_string().into());
        workspace.change(None, Milestone::update(&project, &milestone, &patch));
    });
    let go = move |to: usize| {
        change.call(MilestonePatch {
            position: u32::try_from(to).ok().map(Position).into(),
            ..MilestonePatch::default()
        });
    };
    let delete = move |()| {
        let (project, milestone) = (project.to_string().into(), id.to_string().into());
        workspace.change(None, Milestone::delete(&project, &milestone));
    };
    rsx! {
        li { class: "item milestone",
            InlineField {
                label: "Milestone name: {name}",
                value: name.clone(),
                onsave: move |typed: String| {
                    workspace.save_name(&typed, |name| {
                        let patch = MilestonePatch { name: Some(name).into(), ..MilestonePatch::default() };
                        Milestone::update(&project.to_string().into(), &id.to_string().into(), &patch)
                    }, |milestone| milestone.name)
                },
            }
            span {
                TargetDate {
                    id: "milestone-{id}-target",
                    now: milestone.target_date,
                    onpick: move |day| {
                        let target_date = Some(day).into();
                        change.call(MilestonePatch { target_date, ..MilestonePatch::default() });
                    },
                }
            }
            Link { to, title: "Issues in {name}", ProgressBar { progress } }
            span { class: "tools",
                button {
                    class: "quiet",
                    disabled: place == 0,
                    "aria-label": "Move {name} up",
                    title: "Move up",
                    onclick: move |_| go(place.saturating_sub(1)),
                    Icon { glyph: Glyph::Up }
                }
                button {
                    class: "quiet",
                    disabled: is_last,
                    "aria-label": "Move {name} down",
                    title: "Move down",
                    onclick: move |_| go(place + 1),
                    Icon { glyph: Glyph::Down }
                }
                Delete { what: name.clone(), ondelete: delete, "Removed from all issues." }
            }
        }
    }
}

#[component]
fn AddMilestone(project: ProjectId) -> Element {
    let workspace: Workspace = use_context();
    let mut name = use_signal(String::new);
    let mut target = use_signal(|| None::<Date>);
    rsx! {
        form {
            class: "line new",
            onsubmit: move |event| {
                event.prevent_default();
                let named = match Name::try_from(name.peek().as_str()) {
                    Ok(named) => named,
                    Err(why) => return workspace.refuse(why),
                };
                let new = NewMilestone {
                    id: None.into(),
                    name: named,
                    target_date: Some(target()).into(),
                    position: None.into(),
                };
                let made = workspace.write(None, Milestone::create(&project.to_string().into(), &new));
                spawn(async move {
                    if made.await.is_some() {
                        name.set(String::new());
                        target.set(None);
                    }
                });
            },
            input {
                "aria-label": "New milestone name",
                placeholder: "New milestone",
                required: true,
                maxlength: 100,
                value: "{name}",
                oninput: move |event| name.set(event.value()),
            }
            TargetDate {
                id: "new-milestone-target",
                now: target(),
                onpick: move |day| target.set(day),
            }
            button { "Add milestone" }
        }
    }
}

#[component]
fn TargetDate(id: String, now: Option<Date>, onpick: EventHandler<Option<Date>>) -> Element {
    let words = now.map_or_else(|| "No target date".to_owned(), date);
    rsx! {
        FieldButton {
            id,
            title: "Set target date",
            label: "Target date: {words}",
            choices: move |()| day_choices(&[now], "Remove target date", |day| day),
            onpick,
            if now.is_some() {
                "{words}"
            } else {
                span { class: "quiet", "{words}" }
            }
        }
    }
}
