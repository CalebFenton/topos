use dioxus::prelude::*;
use jiff::Timestamp;
use topos_api::{Account, Role};

use crate::account::SignOutButton;
use crate::commands::use_commands;
use crate::icons::{Glyph, Icon};
use crate::keys::Place;
use crate::platform;
use crate::preferences::PreferencesPage;
use crate::route::Route;
use crate::session::{Connection, Workspace};
use crate::shell::{Main, MenuButton};

pub fn pages(workspace: &str) -> [(&'static str, Route); 4] {
    let workspace = workspace.to_owned();
    [
        (
            "Teams and labels",
            Route::Teams {
                workspace: workspace.clone(),
            },
        ),
        (
            "People",
            Route::People {
                workspace: workspace.clone(),
            },
        ),
        (
            "Tokens",
            Route::Tokens {
                workspace: workspace.clone(),
            },
        ),
        ("Integrations", Route::Integrations { workspace }),
    ]
}

#[component]
pub fn Settings(workspace: String, children: Element) -> Element {
    use_commands(Place::Other, |_| false);
    use_effect(|| platform::set_title("Settings · Topos"));
    // A tab without an address: the preferences belong to the browser, not to the workspace.
    let mut preferences = use_signal(|| false);
    rsx! {
        header {
            MenuButton {}
            h1 { "Settings" }
            nav {
                for (name, page) in pages(&workspace) {
                    Link {
                        key: "{name}",
                        to: page,
                        active_class: if preferences() { "" } else { "here" },
                        onclick: move |_| preferences.set(false),
                        "{name}"
                    }
                }
                button {
                    class: if preferences() { "here" },
                    "aria-pressed": preferences(),
                    onclick: move |_| preferences.set(true),
                    "Preferences"
                }
            }
            Connection {}
        }
        Main {
            div { class: "narrow settings",
                if preferences() {
                    PreferencesPage {}
                } else {
                    {children}
                }
            }
        }
    }
}

#[component]
pub fn WorkspaceMenu() -> Element {
    let account: Signal<Account> = use_context();
    let Workspace { slug, .. } = use_context();
    let account = account.read();
    let (here, others): (Vec<_>, Vec<_>) = account
        .workspaces
        .iter()
        .partition(|workspace| workspace.slug == slug());
    let name = here
        .first()
        .map_or(slug(), |workspace| workspace.name.clone());
    rsx! {
        button { class: "workspace", popovertarget: "menu",
            span { "{name}" }
            Icon { glyph: Glyph::Down }
        }
        div { id: "menu", class: "popover", popover: "auto",
            nav {
                for (name, page) in pages(&slug()) {
                    Link { key: "{name}", to: page, "{name}" }
                }
            }
            if !others.is_empty() || !account.invitations.is_empty() {
                nav {
                    // Full page load so the current workspace's replica and tasks tear down cleanly.
                    for workspace in others {
                        a { key: "{workspace.slug}", href: "/{workspace.slug}", "{workspace.name}" }
                    }
                    if !account.invitations.is_empty() {
                        a { href: "/", "Invitations" }
                    }
                }
            }
            div {
                p { "{account.email}" }
                SignOutButton { everywhere: false }
                SignOutButton { everywhere: true }
            }
        }
    }
}

/// Defaults to `true` until `Names` loads so admin controls do not flash
/// hidden; the server enforces authorization.
pub fn use_admin() -> Memo<bool> {
    let Workspace { replica, .. } = use_context();
    use_memo(move || {
        let replica = replica.read();
        let names = replica.names();
        let me = names.me.and_then(|me| names.user_of(me));
        me.is_none_or(|me| me.role == Role::Admin)
    })
}

pub fn day(at: Timestamp) -> String {
    platform::local_day(at).strftime("%-d %b %Y").to_string()
}
