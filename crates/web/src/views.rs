use dioxus::prelude::*;
use topos_api::replica::{Address, Listing};
use topos_api::{Name, NewView, Ref, View, ViewId, ViewPatch};

use crate::api::{Failure, use_form_request};
use crate::dialog::Dialog;
use crate::filter_presets::STAGES;
use crate::issue_list::Screen;
use crate::route::Route;

#[derive(Clone, Debug, PartialEq)]
pub enum Naming {
    New,
    Rename(View),
}

#[component]
pub fn SaveViewButton(
    screen: Screen,
    view: Option<View>,
    listing: Listing,
    is_preset: bool,
) -> Element {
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
        None if !is_preset => rsx! {
            button { class: "act", onclick: move |_| naming.set(Some(Naming::New)), "Save view" }
        },
        _ => rsx! {},
    }
}

#[component]
pub fn ViewActions(screen: Screen, view: Option<View>) -> Element {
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
                        navigator().push(Route::issues(slug, STAGES[0].1));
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
    let form = use_form_request();
    let (title, before) = match &naming {
        Naming::New => ("Save view", ""),
        Naming::Rename(view) => ("Rename view", view.name.as_str()),
    };
    let mut name = use_signal(|| before.to_owned());
    // Capture `navigator()` synchronously; async callbacks run outside the Router context.
    let go = navigator();
    rsx! {
        Dialog { class: "ask", label: title, onclose: move |()| open.set(None),
            form {
                onsubmit: move |event| {
                    event.prevent_default();
                    let Some(name) = form.parse::<Name>(&name.peek()) else {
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
                    form.send(call, move |view| {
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
                Failure { form }
                div { class: "buttons",
                    button { r#type: "button", onclick: move |_| open.set(None), "Cancel" }
                    button { class: "main", disabled: form.busy(), "Save" }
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
