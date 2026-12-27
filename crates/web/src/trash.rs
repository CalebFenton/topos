use dioxus::prelude::*;
use topos_api::{Issue, IssueQuery, Ref, Sort};

use crate::keys::Place;
use crate::overlay::use_commands;
use crate::platform;
use crate::session::{Connection, Workspace};
use crate::shell::{Main, MenuButton};
use crate::written::When;

#[component]
pub fn Trash(workspace: String) -> Element {
    let session: Workspace = use_context();
    use_commands(Place::Other, |_| false);
    use_effect(|| platform::set_title("Trash · Topos"));
    // The replica knows which issues are in the trash, and not what they say.
    let trashed = use_memo(move || session.replica.read().trashed());
    let found = use_resource(move || {
        trashed.read();
        async move {
            let query = IssueQuery {
                filter: Some("trashed:yes".to_owned()),
                sort: Some(Sort::UpdatedDown),
                limit: Some(200),
                ..IssueQuery::default()
            };
            let page = session.read(Issue::list(&query)).await;
            page.map(|page| page.items)
                .map_err(|error| error.to_string())
        }
    });
    rsx! {
        header {
            MenuButton {}
            h1 { "Trash" }
            Connection {}
        }
        Main {
            div { class: "narrow",
                section {
                    match &*found.read() {
                        None => rsx! {
                            p { class: "quiet", "Loading…" }
                        },
                        Some(Err(why)) => rsx! {
                            p { class: "failure", role: "alert", "{why}" }
                        },
                        Some(Ok(issues)) if issues.is_empty() => rsx! {
                            p { class: "quiet", "Trash is empty." }
                        },
                        Some(Ok(issues)) => rsx! {
                            p { class: "quiet", "Items in trash are permanently deleted after 30 days." }
                            ul { class: "lines",
                                for issue in issues.iter().cloned() {
                                    Trashed { key: "{issue.id}", issue }
                                }
                            }
                        },
                    }
                }
            }
        }
    }
}

#[component]
fn Trashed(issue: Issue) -> Element {
    let session: Workspace = use_context();
    let id = issue.id;
    let restore = move |_| {
        let named = Ref::from(id.to_string());
        session.change(Some(id), Issue::restore(&named));
    };
    rsx! {
        li { class: "item",
            span { class: "key", "{issue.key}" }
            span { class: "title", "{issue.title}" }
            if let Some(at) = issue.trashed_at {
                small {
                    When { at }
                }
            }
            button { onclick: restore, "Restore" }
        }
    }
}
