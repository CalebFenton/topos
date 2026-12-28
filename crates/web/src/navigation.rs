use dioxus::prelude::*;
use topos_api::replica::{Address, Listing};
use topos_api::{Names, ProjectId, Ref};

use crate::filter_presets::{FilterTerms, ListScope, STAGES};
use crate::keys::Command;
use crate::platform;
use crate::route::Route;
use crate::session::Workspace;
use crate::settings::pages;

pub fn leads_to(command: Command, workspace: Workspace) -> Option<Route> {
    let slug = workspace.slug();
    let list = |scope: ListScope| {
        let replica = workspace.replica.peek();
        Route::issues(workspace.slug(), &scope.first(replica.names()))
    };
    Some(match command {
        Command::Inbox => Route::Inbox { workspace: slug },
        Command::MyIssues => list(ListScope::Mine),
        Command::FromAgents => list(ListScope::Agents),
        Command::AllTeams => list(ListScope::Everyone),
        Command::Active => stage(0, workspace),
        Command::Backlog => stage(1, workspace),
        Command::AllIssues => stage(2, workspace),
        Command::Projects => Route::Projects { workspace: slug },
        Command::Project => Route::ProjectPage {
            workspace: slug,
            project: project(workspace)?.to_string(),
        },
        Command::TrashPage => Route::Trash { workspace: slug },
        Command::Settings => Route::Teams { workspace: slug },
        _ => return None,
    })
}

/// The list that the page shows or belongs to, on another stage.
fn stage(place: usize, workspace: Workspace) -> Route {
    let replica = workspace.replica.peek();
    let names = replica.names();
    match router().current() {
        Route::Issues { address, .. } if address.view.is_none() => {
            let listing = address.listing(names);
            let terms = FilterTerms::read(&replica, &listing.filter, platform::clock());
            let stages = terms.and_then(|terms| terms.stages(false));
            if let Some(stage) = stages.and_then(|stages| stages.into_iter().nth(place)) {
                let filter = stage.filter;
                let address = Address::of(Listing { filter, ..listing });
                let workspace = workspace.slug();
                return Route::Issues { workspace, address };
            }
        }
        Route::ProjectPage { project, .. } => {
            if let Ok(project) = names.project(&Ref::from(project)) {
                let filter = ListScope::Project(project.id).stage(place, names);
                return Route::issues(workspace.slug(), &filter);
            }
        }
        _ => {}
    }
    Route::issues(workspace.slug(), STAGES[place].1)
}

/// The project of the list or the issue on the page.
fn project(workspace: Workspace) -> Option<ProjectId> {
    let replica = workspace.replica.peek();
    match router().current() {
        Route::Issues { address, .. } => {
            let filter = address.listing(replica.names()).filter;
            match FilterTerms::read(&replica, &filter, platform::clock())?.scope() {
                ListScope::Project(id) => Some(id),
                _ => None,
            }
        }
        Route::IssuePage { issue, .. } => replica.issue_by_key(&issue.into())?.project_id,
        _ => None,
    }
}

/// A page that a person finds by its name.
pub struct Named {
    pub name: String,
    pub what: String,
    pub route: Route,
}

pub fn named(names: &Names) -> Vec<Named> {
    let slug = || names.workspace.slug.clone();
    let place = |name: &str, what: &str, route| Named {
        name: name.to_owned(),
        what: what.to_owned(),
        route,
    };
    let teams = names.teams.iter().map(|team| {
        let route = Route::issues(slug(), &ListScope::Team(team.id).first(names));
        place(&team.name, &format!("Team {}", team.key), route)
    });
    let views = names.views.iter().map(|view| {
        let address = Address::saved(view.id);
        let workspace = slug();
        place(&view.name, "View", Route::Issues { workspace, address })
    });
    let projects = names.projects.iter().map(|project| {
        let (workspace, project_id) = (slug(), project.id.to_string());
        let route = Route::ProjectPage {
            workspace,
            project: project_id,
        };
        place(&project.name, "Project", route)
    });
    let settings = pages(&names.workspace.slug).into_iter();
    let settings = settings.map(|(name, route)| place(name, "Settings", route));
    teams.chain(projects).chain(views).chain(settings).collect()
}
