mod account;
mod activity;
mod api;
mod attach;
mod board;
mod chooser;
mod commands;
mod comment;
mod conflict;
mod create;
mod delete;
mod description;
mod dialog;
mod dialogs;
mod display_menu;
mod draft;
mod drag;
mod favorites;
mod field_picker;
mod files;
mod filter_box;
mod filter_presets;
mod format;
mod fuzzy;
mod github;
mod icons;
mod inbox;
mod inline_field;
mod issue_details;
mod issue_fields;
mod issue_link;
mod issue_list;
mod issue_page;
mod keys;
mod list_cursor;
mod list_header;
mod markdown;
mod markdown_keys;
mod navigation;
mod palette;
mod people;
mod platform;
mod preferences;
mod project_fields;
mod project_page;
mod projects;
mod read_mark;
mod relations;
mod route;
mod rows;
mod saved_text;
mod search;
mod session;
mod settings;
mod shell;
mod similar;
mod teams;
mod telemetry;
mod text_box;
mod text_matches;
mod text_of;
mod tokens;
mod trash;
mod version_history;
mod views;

use dioxus::prelude::*;

use account::Gate;
use preferences::Preferences;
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
    use_hook(telemetry::keep_faults);
    use_context_provider(|| Signal::new(Preferences::stored()));
    rsx! {
        document::Link { rel: "icon", r#type: "image/svg+xml", href: platform::ICON }
        document::Stylesheet { href: APP_STYLE }
        document::Stylesheet { href: asset!("/assets/controls.css") }
        document::Stylesheet { href: asset!("/assets/issue.css") }
        Gate { Router::<Route> {} }
    }
}
