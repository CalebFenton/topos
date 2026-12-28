use dioxus::prelude::*;
use topos_api::replica::Listing;
use topos_api::{Favorite, FieldViolation, Project};

use crate::display_menu::DisplayMenu;
use crate::favorites::FavoriteButton;
use crate::filter_box::FilterBox;
use crate::filter_presets::{FilterTerms, ListScope, Stage};
use crate::issue_list::Screen;
use crate::keys::shown;
use crate::platform;
use crate::projects::ProjectProgress;
use crate::route::Route;
use crate::rows::grouped;
use crate::session::Connection;
use crate::shell::MenuButton;
use crate::views::SaveViewButton;

#[component]
pub fn ListHeader(screen: Screen, wrong: ReadSignal<Vec<FieldViolation>>) -> Element {
    let replica = screen.workspace.replica;
    let cursor = screen.cursor;
    let count = use_memo(move || cursor.read().count());
    let loaded = use_memo(move || screen.workspace.is_loaded());
    let listing = use_memo(move || screen.listing());
    let view = use_memo(move || {
        let address = screen.address.read();
        address.view(replica.read().names()).cloned()
    });
    // `None` while the filter cannot be read, or has names in it that are not loaded yet.
    let terms = use_memo(move || {
        let filter = &listing.read().filter;
        FilterTerms::read(&replica.read(), filter, platform::clock())
    });
    let scope = use_memo(move || {
        let terms = terms.read();
        let terms = terms.as_ref().filter(|_| view.read().is_none());
        terms.map(FilterTerms::scope)
    });
    let title = use_memo(move || match (view(), scope()) {
        (Some(view), _) => view.name,
        (None, Some(scope)) => scope.title(replica.read().names()),
        (None, None) => "Issues".to_owned(),
    });
    let project = use_memo(move || match scope() {
        Some(ListScope::Project(id)) => replica.read().names().project_of(id).cloned(),
        _ => None,
    });
    use_effect(move || platform::set_title(&format!("{} · Topos", title())));
    let stages = use_memo(move || {
        let replica = replica.read();
        let names = replica.names();
        let has_cycles = match scope()? {
            ListScope::Team(id) => {
                let team = names.team_of(id);
                team.is_some_and(|team| names.open_cycle(&team.key).is_some())
            }
            _ => false,
        };
        terms.read().as_ref()?.stages(has_cycles)
    });
    rsx! {
        header {
            MenuButton {}
            h1 { "{title}" }
            if let Some(view) = view() {
                FavoriteButton { favorite: Favorite::view(view.id) }
            }
            if let Some(project) = project() {
                FavoriteButton { favorite: Favorite::project(project.id) }
            }
            if let Some(stages) = stages() {
                StageTabs { screen, stages, project: project() }
            }
            if loaded() && wrong.read().is_empty() {
                span { class: "count", title: "Issue count", "{grouped(count())}" }
            }
            if let Some(project) = project() {
                ProjectProgress { project }
            }
            FilterBox { screen, filter: listing().filter }
            Connection {}
            if wrong.read().is_empty() {
                SaveViewButton {
                    screen,
                    view: view(),
                    listing: listing(),
                    is_preset: terms.read().as_ref().is_some_and(FilterTerms::is_preset),
                }
            }
            DisplayMenu { screen, view: view(), listing: listing() }
        }
        if !wrong.read().is_empty() {
            p { class: "wrong", role: "note",
                for error in wrong() {
                    FilterError { error }
                }
            }
        }
    }
}

#[component]
fn StageTabs(screen: Screen, stages: Vec<Stage>, project: Option<Project>) -> Element {
    let listing = screen.listing();
    rsx! {
        div { class: "stages",
            if let Some(project) = project {
                Link {
                    to: Route::ProjectPage {
                        workspace: screen.workspace.slug(),
                        project: project.id.to_string(),
                    },
                    title: shown("g o"),
                    "Overview"
                }
            }
            for Stage { name, filter, now } in stages {
                Link {
                    key: "{name}",
                    class: if now { "here" },
                    to: screen.route(Listing { filter, ..listing.clone() }),
                    "{name}"
                }
            }
        }
    }
}

#[component]
fn FilterError(error: FieldViolation) -> Element {
    let FieldViolation {
        message,
        candidates,
        allowed,
        ..
    } = error;
    let instead = [candidates, allowed].concat().join(", ");
    rsx! {
        span {
            "{message} "
            if !instead.is_empty() {
                "Available: {instead}."
            }
        }
    }
}
