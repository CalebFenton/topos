use dioxus::prelude::*;
use topos_api::replica::{Address, Listing};
use topos_api::{Names, Ref};

use crate::keys::Command;
use crate::lists::{STAGES, Whose, stages};
use crate::route::Route;
use crate::session::Workspace;
use crate::settings::pages;

pub fn leads_to(command: Command, workspace: Workspace) -> Option<Route> {
    let slug = workspace.slug();
    let list = |whose: &Whose| Route::issues(workspace.slug(), &whose.first());
    Some(match command {
        Command::Inbox => Route::Inbox { workspace: slug },
        Command::MyIssues => list(&Whose::Mine),
        Command::FromAgents => list(&Whose::Agents),
        Command::AllTeams => list(&Whose::Everyone),
        Command::Active => stage(0, workspace),
        Command::Backlog => stage(1, workspace),
        Command::AllIssues => stage(2, workspace),
        Command::Projects => Route::Projects { workspace: slug },
        Command::Project => Route::ProjectPage {
            workspace: slug,
            project: project(workspace)?,
        },
        Command::TrashPage => Route::Trash { workspace: slug },
        Command::Settings => Route::Teams { workspace: slug },
        _ => return None,
    })
}

fn stage(place: usize, workspace: Workspace) -> Route {
    let replica = workspace.replica.peek();
    let names = replica.names();
    match router().current() {
        Route::Issues { address, .. } => {
            let listing = address.listing(names);
            let stages = stages(&listing.filter, false).filter(|_| address.view.is_none());
            if let Some(stage) = stages.and_then(|stages| stages.into_iter().nth(place)) {
                let filter = stage.filter;
                let address = Address::of(Listing { filter, ..listing });
                let workspace = workspace.slug();
                return Route::Issues { workspace, address };
            }
        }
        Route::ProjectPage { project, .. } => {
            if let Ok(project) = names.project(&Ref::from(project)) {
                let whose = Whose::Project(project.name.clone());
                return Route::issues(workspace.slug(), &whose.stage(place));
            }
        }
        _ => {}
    }
    Route::issues(workspace.slug(), STAGES[place].1)
}

fn project(workspace: Workspace) -> Option<String> {
    let replica = workspace.replica.peek();
    let names = replica.names();
    let project = match router().current() {
        Route::Issues { address, .. } => match Whose::of(&address.listing(names).filter) {
            Whose::Project(name) => names.project(&name.into()).ok()?.id,
            _ => return None,
        },
        Route::IssuePage { issue, .. } => replica.issue_by_key(&issue.into())?.project_id?,
        _ => return None,
    };
    Some(project.to_string())
}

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
        let whose = Whose::Team(team.key.clone());
        let route = Route::issues(slug(), &whose.first());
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
