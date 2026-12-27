use std::collections::BTreeMap;

use dioxus::prelude::*;
use jiff::civil::Date;
use topos_api::filter::quoted;
use topos_api::{
    Favorite, IssueRow, Milestone, MilestoneId, MilestonePatch, Name, NewMilestone, Position,
    Progress, Project, ProjectId, ProjectPatch, Ref,
};

use crate::delete::Delete;
use crate::description::{Description, Of};
use crate::editor::{Text, take};
use crate::favorites::FavoriteButton;
use crate::fields::PAGE;
use crate::icons::{Glyph, Icon};
use crate::keys::{Command, Place};
use crate::lists::{STAGES, Whose};
use crate::overlay::{Back, use_commands};
use crate::picker::DayButton;
use crate::platform;
use crate::projects::{Done, Fact, FactButton, Facts, progress};
use crate::route::Route;
use crate::session::{Connection, Workspace};
use crate::shell::{Main, MenuButton};
use crate::written::{When, Who};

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
    // Replica syncs `description_version` without the body; refetch only when a newer version arrives.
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
            Err(error) => refused.set(Some(error.to_string())),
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
                    NameField {
                        class: "title",
                        label: "Project name",
                        value: project.name.clone(),
                        onsave: move |name: Name| {
                            let patch = ProjectPatch { name: Some(name).into(), ..ProjectPatch::default() };
                            workspace.change(None, Project::update(&id.to_string().into(), &patch));
                        },
                    }
                }
                Rail { project: project.clone() }
                div { class: "text",
                    Description { of: Of::Project(id), text, refused, by, writing }
                    Milestones { project }
                }
            }
        }
    }
}

/// Saves on blur or Enter; Escape puts the saved name back.
#[component]
fn NameField(
    label: String,
    value: String,
    #[props(default)] class: &'static str,
    onsave: EventHandler<Name>,
) -> Element {
    let workspace: Workspace = use_context();
    let mut typed = use_signal(|| None::<String>);
    let mut undone = use_signal(|| 0_usize);
    // A refusal, like Escape, remounts the uncontrolled input with the saved name.
    let refused = use_memo(move || workspace.replica.read().refusals().len());
    rsx! {
        for value in [value] {
            input {
                key: "{value} {refused} {undone}",
                class,
                "aria-label": "{label}",
                autocomplete: "off",
                maxlength: 100,
                initial_value: "{value}",
                onmounted: move |_| typed.set(None),
                oninput: move |event| typed.set(Some(event.value())),
                onblur: move |_| {
                    let Some(text) = typed.take().filter(|text| text.trim() != value) else {
                        return;
                    };
                    match Name::try_from(text) {
                        Ok(name) => onsave.call(name),
                        Err(why) => workspace.refuse(why),
                    }
                },
                onkeydown: move |event| {
                    if event.is_composing() {
                        return;
                    }
                    match event.key() {
                        Key::Enter => {}
                        Key::Escape => {
                            typed.set(None);
                            undone += 1;
                        }
                        _ => return,
                    }
                    event.prevent_default();
                    platform::focus(PAGE);
                },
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
    let whose = Whose::Project(project.name.clone());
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
                    Link { key: "{name}", to: Route::issues(workspace.slug(), &whose.stage(place)),
                        "{name} "
                        span { class: "count", "{count}" }
                    }
                }
            }
            Done { progress }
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
            for fact in Fact::ALL {
                dt { key: "{fact.name()}", class: "stays", {fact.name()} }
                dd {
                    FactButton {
                        fact,
                        facts: Facts::from(&project),
                        onpick: move |facts| {
                            let call = Project::update(&id.to_string().into(), &fact.patch(facts));
                            workspace.change(None, call);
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
    let whose = Whose::Project(project.name.clone()).stage(STAGES.len() - 1);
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
                            &format!("{whose} milestone:{}", quoted(milestone.name.clone())),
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
            NameField {
                label: "Milestone name: {name}",
                value: name.clone(),
                onsave: move |name: Name| {
                    change.call(MilestonePatch { name: Some(name).into(), ..MilestonePatch::default() });
                },
            }
            span {
                DayButton {
                    id: "milestone-{id}-target",
                    title: "Set target date",
                    clear: "Remove target date",
                    now: milestone.target_date,
                    onpick: move |day| {
                        let target_date = Some(day).into();
                        change.call(MilestonePatch { target_date, ..MilestonePatch::default() });
                    },
                }
            }
            Link { to, title: "Issues in {name}", Done { progress } }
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
                match Name::try_from(name.peek().as_str()) {
                    Ok(named) => {
                        let new = NewMilestone {
                            id: None.into(),
                            name: named,
                            target_date: Some(target.take()).into(),
                            position: None.into(),
                        };
                        workspace.change(None, Milestone::create(&project.to_string().into(), &new));
                    }
                    Err(why) => return workspace.refuse(why),
                }
                name.set(String::new());
            },
            input {
                "aria-label": "New milestone name",
                placeholder: "New milestone",
                required: true,
                maxlength: 100,
                value: "{name}",
                oninput: move |event| name.set(event.value()),
            }
            DayButton {
                id: "new-milestone-target",
                title: "Set target date",
                clear: "Remove target date",
                now: target(),
                onpick: move |day| target.set(day),
            }
            button { "Add milestone" }
        }
    }
}
