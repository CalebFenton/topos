use dioxus::prelude::*;
use topos_api::replica::{Address, Listing};
use topos_api::{Name, NewView, Ref, View, ViewId, ViewPatch};

use crate::call::{Failure, use_calls};
use crate::issue_list::Screen;
use crate::lists::{Whose, stages};
use crate::platform;
use crate::route::Route;

#[derive(Clone, Debug, PartialEq)]
pub enum Naming {
    New,
    Rename(View),
}

#[component]
pub fn Keep(screen: Screen, view: Option<View>, listing: Listing) -> Element {
    let mut naming = screen.naming;
    match view {
        Some(view) if Listing::from(&view) != listing => {
            let saved = screen.saved(&view);
            rsx! {
                button {
                    class: "act",
                    onclick: move |_| screen.save_view(&view, listing.clone()),
                    "Update view"
                }
                Link { class: "act", to: saved, "Reset" }
            }
        }
        None if !everybody_has(&listing.filter) => rsx! {
            button { class: "act", onclick: move |_| naming.set(Some(Naming::New)), "Save view" }
        },
        _ => rsx! {},
    }
}

fn everybody_has(filter: &str) -> bool {
    let first = stages(&Whose::of(filter).first(), true);
    first.is_some_and(|stages| stages.iter().any(|stage| stage.filter == filter))
}

#[component]
pub fn Kept(screen: Screen, view: Option<View>) -> Element {
    let mut naming = screen.naming;
    let renamed = view.clone();
    rsx! {
        div { class: "acts",
            button { onclick: move |_| naming.set(Some(Naming::New)), "Save view" }
            if let Some(view) = view {
                button { onclick: move |_| naming.set(renamed.clone().map(Naming::Rename)), "Rename view" }
                button {
                    onclick: move |_| {
                        screen.workspace.delete_view(view.clone());
                        let slug = screen.workspace.slug();
                        navigator().push(Route::issues(slug, &Whose::Everyone.first()));
                    },
                    "Delete view"
                }
            }
        }
    }
}

#[component]
pub fn NameView(screen: Screen, naming: Naming) -> Element {
    let mut open = screen.naming;
    let calls = use_calls();
    let (title, before) = match &naming {
        Naming::New => ("Save view", ""),
        Naming::Rename(view) => ("Rename view", view.name.as_str()),
    };
    let mut name = use_signal(|| before.to_owned());
    // Capture `navigator()` synchronously; async callbacks run outside the Router context.
    let go = navigator();
    rsx! {
        dialog {
            class: "ask",
            "aria-label": title,
            onmounted: move |event| platform::show_modal(&event.data()),
            oncancel: move |event| {
                event.prevent_default();
                open.set(None);
            },
            form {
                onsubmit: move |event| {
                    event.prevent_default();
                    let Some(name) = calls.read::<Name>(&name.peek()) else {
                        return;
                    };
                    let is_new = naming == Naming::New;
                    let call = match &naming {
                        Naming::New => View::create(&screen.new_view(name)),
                        Naming::Rename(view) => {
                            let patch = ViewPatch { name: Some(name).into(), ..ViewPatch::default() };
                            View::update(&Ref::from(view.id.to_string()), &patch)
                        }
                    };
                    calls.send(call, move |view| {
                        if is_new {
                            go.push(screen.saved(&view));
                        }
                        screen.workspace.saved_view(view);
                        open.set(None);
                    });
                },
                h2 { "{title}" }
                input {
                    r#type: "text",
                    autofocus: true,
                    autocomplete: "off",
                    "aria-label": "Name",
                    placeholder: "Name",
                    value: "{name}",
                    oninput: move |event| name.set(event.value()),
                }
                Failure { calls }
                div { class: "buttons",
                    button { r#type: "button", onclick: move |_| open.set(None), "Cancel" }
                    button { class: "main", disabled: calls.busy(), "Save" }
                }
            }
        }
    }
}

impl Screen {
    fn saved(self, view: &View) -> Route {
        Route::Issues {
            workspace: self.workspace.slug(),
            address: Address::saved(view.id),
        }
    }

    fn new_view(self, name: Name) -> NewView {
        let Listing {
            filter,
            sort,
            group_by,
            layout,
        } = self.listing();
        NewView {
            id: Some(ViewId::new()).into(),
            name,
            filter: Some(filter).into(),
            sort: Some(sort).into(),
            group_by: Some(group_by).into(),
            layout: Some(layout).into(),
        }
    }

    fn save_view(self, view: &View, listing: Listing) {
        let Listing {
            filter,
            sort,
            group_by,
            layout,
        } = listing;
        let patch = ViewPatch {
            filter: Some(filter).into(),
            sort: Some(sort).into(),
            group_by: Some(group_by).into(),
            layout: Some(layout).into(),
            ..ViewPatch::default()
        };
        let call = View::update(&Ref::from(view.id.to_string()), &patch);
        // Capture `navigator()` synchronously; async callbacks run outside the Router context.
        let go = navigator();
        self.workspace.change_then(None, call, move |view| {
            go.replace(self.saved(&view));
            self.workspace.saved_view(view);
        });
    }
}
