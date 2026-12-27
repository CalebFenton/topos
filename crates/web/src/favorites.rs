use dioxus::prelude::*;
use topos_api::Favorite;

use crate::icons::Star;
use crate::session::Workspace;

impl Workspace {
    pub fn toggle_favorite(self, favorite: Favorite) {
        if self.replica.peek().favorites().contains(&favorite) {
            self.change(None, favorite.remove());
        } else {
            self.change(None, favorite.add());
        }
    }
}

#[component]
pub fn FavoriteButton(favorite: Favorite) -> Element {
    let workspace: Workspace = use_context();
    let on = use_memo(use_reactive!(|favorite| {
        workspace.replica.read().favorites().contains(&favorite)
    }));
    rsx! {
        button {
            class: "star",
            "aria-pressed": on(),
            title: if on() { "Remove from favorites" } else { "Add to favorites" },
            onclick: move |_| workspace.toggle_favorite(favorite),
            Star { on: on() }
        }
    }
}
