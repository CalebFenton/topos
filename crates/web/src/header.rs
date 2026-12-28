use dioxus::prelude::*;
use topos_api::replica::Listing;
use topos_api::{Favorite, FieldViolation, Ref};

use crate::favorites::FavoriteButton;
use crate::filter_box::FilterBox;
use crate::issue_list::Screen;
use crate::keys::shown;
use crate::lists::{Stage, Whose, stages};
use crate::options::Options;
use crate::platform;
use crate::projects::Goal;
use crate::route::Route;
use crate::rows::grouped;
use crate::session::Connection;
use crate::shell::MenuButton;
use crate::views::Keep;

#[component]
pub fn Header(screen: Screen, wrong: ReadSignal<Vec<FieldViolation>>) -> Element {
    let replica = screen.workspace.replica;
    let browse = screen.browse;
    let count = use_memo(move || browse.read().count());
    let loaded = use_memo(move || screen.workspace.is_loaded());
    let listing = use_memo(move || screen.listing());
    let view = use_memo(move || {
        let address = screen.address.read();
        address.view(replica.read().names()).cloned()
    });
    let title = use_memo(move || match view() {
        Some(view) => view.name,
        None => Whose::of(&listing.read().filter).title(replica.read().names()),
    });
    let project = use_memo(move || match Whose::of(&listing.read().filter) {
        Whose::Project(name) if view.read().is_none() => {
            let named = Ref::from(name.as_str());
            replica.read().names().project(&named).ok().cloned()
        }
        _ => None,
    });
    use_effect(move || platform::set_title(&format!("{} · Topos", title())));
    let stages = use_memo(move || {
        let free = view.read().is_none();
        let filter = &listing.read().filter;
        let cycles = match Whose::of(filter) {
            Whose::Team(key) => replica.read().names().open_cycle(&key).is_some(),
            _ => false,
        };
        free.then(|| stages(filter, cycles)).flatten()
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
                div { class: "stages",
                    if let Some(project) = project() {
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
                            to: screen.route(Listing { filter, ..listing() }),
                            "{name}"
                        }
                    }
                }
            }
            if loaded() && wrong.read().is_empty() {
                span { class: "count", title: "Issue count", "{grouped(count())}" }
            }
            if let Some(project) = project() {
                Goal { project }
            }
            FilterBox { screen, filter: listing().filter }
            Connection {}
            if wrong.read().is_empty() {
                Keep { screen, view: view(), listing: listing() }
            }
            Options { screen, view: view(), listing: listing() }
        }
        if !wrong.read().is_empty() {
            p { class: "wrong", role: "note",
                for error in wrong() {
                    Wrong { error }
                }
            }
        }
    }
}

#[component]
fn Wrong(error: FieldViolation) -> Element {
    let FieldViolation {
        message,
        candidates,
        allowed,
        ..
    } = error;
    // Strip trailing API endpoint hint (`GET ...`) meant for CLI/agent callers.
    let what = message
        .split(" `GET ")
        .next()
        .unwrap_or_default()
        .to_owned();
    let instead = [candidates, allowed].concat().join(", ");
    rsx! {
        span {
            "{what} "
            if !instead.is_empty() {
                "Available: {instead}."
            }
        }
    }
}
