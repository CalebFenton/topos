use dioxus::prelude::*;
use topos_api::replica::{Address, Replica};
use topos_api::{
    Category, Color, CommandTrigger, Favorite, IssueId, Layout, Names, ObjectKind, Project,
    ProjectId, ProjectStatus, View,
};

use crate::commands::Commands;
use crate::dialogs::Dialogs;
use crate::filter_presets::{FilterTerms, ListScope};
use crate::icons::{Glyph, Icon, StatusIcon};
use crate::inbox::InboxCursor;
use crate::keys::{Command, shown};
use crate::list_cursor::ListCursor;
use crate::platform;
use crate::route::Route;
use crate::session::{Notice, Workspace};
use crate::settings::WorkspaceMenu;
use crate::telemetry::PageVisits;

pub const SIDEBAR: &str = "sidebar";

/// Scroll container ID; focused after closing inputs so arrows and Space scroll the page.
pub const PAGE: &str = "page";

#[component]
pub fn Shell() -> Element {
    let session: Workspace = use_context();
    // Provided above `Outlet` so list and inbox scroll/cursor survive navigating to an issue and back.
    use_context_provider(|| Signal::new(ListCursor::default()));
    use_context_provider(|| InboxCursor(Signal::new(None)));
    let commands = use_context_provider(|| Commands::new(session));
    platform::use_keys(move |press| commands.press(&press));
    rsx! {
        Sidebar {}
        div { class: "page",
            Outlet::<Route> {}
        }
        Dialogs {}
        Notice {}
        PageVisits {}
    }
}

/// Opens the sidebar on a narrow screen, where every page needs it to lead anywhere else.
#[component]
pub fn MenuButton() -> Element {
    rsx! {
        button {
            class: "menu",
            popovertarget: SIDEBAR,
            title: "Menu",
            "aria-label": "Menu",
            Icon { glyph: Glyph::Menu }
        }
    }
}

/// Focuses `<main>` on mount so arrow keys scroll it and Tab starts from the page body.
#[component]
pub fn Main(#[props(default = "reading")] class: &'static str, children: Element) -> Element {
    rsx! {
        main {
            class,
            id: PAGE,
            tabindex: -1,
            onmounted: move |event| async move {
                _ = event.set_focus(true).await;
            },
            {children}
        }
    }
}

#[derive(Clone, PartialEq)]
enum Sign {
    Glyph(Glyph),
    Status(Category, Color),
}

#[derive(Clone, PartialEq)]
struct Line {
    to: Route,
    name: String,
    sign: Sign,
    waits: usize,
    here: bool,
}

#[component]
fn Sidebar() -> Element {
    let session: Workspace = use_context();
    let route = use_route::<Route>();
    let lines = use_memo(use_reactive!(|route| {
        let replica = session.replica.read();
        let names = replica.names();
        let view = |view: &View| Line {
            to: list(names, Address::saved(view.id)),
            name: view.name.clone(),
            sign: Sign::Glyph(match view.layout {
                Layout::List => Glyph::List,
                Layout::Board => Glyph::Board,
            }),
            waits: 0,
            here: route
                .address()
                .is_some_and(|here| here.view == Some(view.id)),
        };
        let here = scope_of(&replica, &route);
        let whose = |scope: ListScope| Line {
            to: list(names, Address::filter(&scope.first(names))),
            name: scope.title(names),
            sign: Sign::Glyph(match scope {
                ListScope::Everyone => Glyph::Issues,
                ListScope::Mine => Glyph::Mine,
                ListScope::Agents => Glyph::Agent,
                ListScope::Team(_) => Glyph::Team,
                ListScope::Project(_) => Glyph::Project,
            }),
            waits: 0,
            here: here == Some(scope),
        };
        let teams = names.teams.iter();
        let teams = teams.map(|team| whose(ListScope::Team(team.id)));
        let started = names.projects.iter();
        let started = started.filter(|project| project.status == ProjectStatus::Started);
        let started = started.map(|project| goal(names, &route, here, project));
        let all = Route::Projects {
            workspace: names.workspace.slug.clone(),
        };
        let all = Line {
            here: route == all,
            to: all,
            name: "All projects".to_owned(),
            sign: Sign::Glyph(Glyph::Project),
            waits: 0,
        };
        let projects = started.chain([all]).collect();
        let favorites = replica.favorites().iter().copied();
        [
            (
                "",
                vec![
                    inbox(&replica, &route),
                    whose(ListScope::Mine),
                    whose(ListScope::Agents),
                    whose(ListScope::Everyone),
                ],
            ),
            (
                "Favorites",
                favorites
                    .filter_map(|of| favorite(&replica, &route, here, of, view))
                    .collect(),
            ),
            ("Views", names.views.iter().map(view).collect()),
            ("Teams", teams.collect::<Vec<_>>()),
            ("Projects", projects),
        ]
    }));
    rsx! {
        nav { id: SIDEBAR, popover: "auto", "aria-label": "Navigation",
            WorkspaceMenu {}
            section { class: "asks",
                CommandButton { command: Command::NewIssue, glyph: Glyph::Create, name: "Create issue", keys: "c" }
                CommandButton { command: Command::Palette, glyph: Glyph::Find, name: "Search", keys: "Mod+k" }
            }
            for (title, lines) in lines() {
                if !lines.is_empty() {
                    section { key: "{title}",
                        if !title.is_empty() {
                            h2 { "{title}" }
                        }
                        for line in lines {
                            ToList { key: "{line.to}", line }
                        }
                    }
                }
            }
            Last { route }
        }
    }
}

#[component]
fn Last(route: Route) -> Element {
    let session: Workspace = use_context();
    let last = use_memo(move || {
        let workspace = session.slug();
        let trash = Route::Trash {
            workspace: workspace.clone(),
        };
        [
            (trash, "Trash", Glyph::Trash),
            (Route::Teams { workspace }, "Settings", Glyph::Settings),
        ]
    });
    let is_here = |to: &Route| match (&route, to) {
        (
            Route::People { .. } | Route::Tokens { .. } | Route::Integrations { .. },
            Route::Teams { .. },
        ) => true,
        (route, to) => route == to,
    };
    rsx! {
        section { class: "last",
            for (to , name , glyph) in last() {
                Link {
                    to: to.clone(),
                    class: if is_here(&to) { "here" },
                    onclick: move |_| platform::hide_popover(SIDEBAR),
                    Icon { glyph }
                    span { "{name}" }
                }
            }
        }
    }
}

fn inbox(replica: &Replica, route: &Route) -> Line {
    let to = Route::Inbox {
        workspace: replica.names().workspace.slug.clone(),
    };
    Line {
        here: *route == to,
        to,
        name: "Inbox".to_owned(),
        sign: Sign::Glyph(Glyph::Inbox),
        waits: replica.inbox().iter().filter(|told| told.is_unread).count(),
    }
}

#[component]
fn ToList(line: Line) -> Element {
    rsx! {
        Link {
            to: line.to,
            class: if line.here { "here" },
            onclick: move |_| platform::hide_popover(SIDEBAR),
            match line.sign {
                Sign::Glyph(glyph) => rsx! {
                    Icon { glyph }
                },
                Sign::Status(category, color) => rsx! {
                    StatusIcon { category, color }
                },
            }
            span { "{line.name}" }
            if line.waits > 0 {
                b { class: "waits", "{line.waits}" }
            }
        }
    }
}

#[component]
fn CommandButton(
    command: Command,
    glyph: Glyph,
    name: &'static str,
    keys: &'static str,
) -> Element {
    let commands: Commands = use_context();
    rsx! {
        button {
            onclick: move |_| {
                platform::hide_popover(SIDEBAR);
                commands.run(command, CommandTrigger::Button);
            },
            Icon { glyph }
            span { "{name}" }
            kbd { "{shown(keys)}" }
        }
    }
}

fn list(names: &Names, address: Address) -> Route {
    Route::Issues {
        workspace: names.workspace.slug.clone(),
        address,
    }
}

/// Whose issues the list on the page has, unless it is a saved view.
fn scope_of(replica: &Replica, route: &Route) -> Option<ListScope> {
    let address = route.address().filter(|address| address.view.is_none())?;
    let filter = address.listing(replica.names()).filter;
    Some(FilterTerms::read(replica, &filter, platform::clock())?.scope())
}

fn goal(names: &Names, route: &Route, here: Option<ListScope>, project: &Project) -> Line {
    let to = Route::ProjectPage {
        workspace: names.workspace.slug.clone(),
        project: project.id.to_string(),
    };
    let listed = here == Some(ListScope::Project(project.id));
    Line {
        here: listed || *route == to,
        to,
        name: project.name.clone(),
        sign: Sign::Glyph(Glyph::Project),
        waits: 0,
    }
}

fn favorite(
    replica: &Replica,
    route: &Route,
    here: Option<ListScope>,
    of: Favorite,
    view: impl Fn(&View) -> Line,
) -> Option<Line> {
    let names = replica.names();
    match of.object {
        ObjectKind::View => names.views.iter().find(|view| view.id.0 == of.id).map(view),
        ObjectKind::Project => {
            let project = names.project_of(ProjectId(of.id))?;
            Some(goal(names, route, here, project))
        }
        ObjectKind::Issue => {
            let issue = replica.issue(IssueId(of.id))?;
            let key = replica.key_of(issue);
            let to = Route::issue(names.workspace.slug.clone(), key.clone());
            let status = names.status_of(issue.status_id)?;
            Some(Line {
                name: format!("{key} {}", issue.title),
                sign: Sign::Status(status.category, status.color.clone()),
                waits: 0,
                // At one of its comments too.
                here: matches!(route, Route::IssuePage { issue, .. } if *issue == key),
                to,
            })
        }
        _ => None,
    }
}
