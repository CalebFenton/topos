mod account;
mod attach;
mod autosave;
mod board;
mod browse;
mod call;
mod chooser;
mod comment;
mod create;
mod delete;
mod description;
mod details;
mod drag;
mod earlier;
mod editor;
mod favorites;
mod fields;
mod files;
mod filter_box;
mod find;
mod github;
mod header;
mod history;
mod icons;
mod inbox;
mod issue_link;
mod issue_list;
mod issue_page;
mod keys;
mod lists;
mod markdown;
mod options;
mod overlay;
mod palette;
mod people;
mod picker;
mod places;
mod platform;
mod project_page;
mod projects;
mod reader;
mod route;
mod rows;
mod search;
mod session;
mod settings;
mod shell;
mod similar;
mod teams;
mod text_box;
mod text_matches;
mod ties;
mod tokens;
mod trail;
mod trash;
mod views;
mod written;

use dioxus::prelude::*;

use account::Gate;
use options::Preferences;
use route::Route;

/// `dx build` also links it in the built `index.html`, so that the browser reads it before the
/// program loads. `App` links it again to keep it ahead of `issue.css`.
const APP_STYLE: Asset = asset!(
    "/assets/app.css",
    AssetOptions::css().with_static_head(true)
);

fn main() {
    dioxus::launch(App);
}

#[component]
fn App() -> Element {
    use_context_provider(|| Signal::new(Preferences::stored()));
    rsx! {
        document::Link { rel: "icon", r#type: "image/svg+xml", href: platform::ICON }
        document::Stylesheet { href: APP_STYLE }
        document::Stylesheet { href: asset!("/assets/controls.css") }
        document::Stylesheet { href: asset!("/assets/issue.css") }
        Gate { Router::<Route> {} }
    }
}
