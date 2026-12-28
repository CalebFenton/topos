use dioxus::prelude::*;
use topos_api::replica::RequestError;
use topos_api::{Issue, IssueQuery, Ref, Sort};

use crate::commands::use_commands;
use crate::format::When;
use crate::keys::Place;
use crate::platform;
use crate::session::{Connection, Workspace};
use crate::shell::{Main, MenuButton};

/// Issues that the page asks for at once.
const PAGE: u32 = 50;

#[component]
pub fn Trash(workspace: String) -> Element {
    let session: Workspace = use_context();
    use_commands(Place::Other, |_| false);
    use_effect(|| platform::set_title("Trash · Topos"));
    // The replica knows which issues are in the trash, and not what they say.
    let trashed = use_memo(move || session.replica.read().trashed());
    let mut pages = use_signal(|| 1);
    let found = use_resource(move || {
        trashed.read();
        let pages = pages();
        async move {
            let mut query = IssueQuery {
                filter: Some("trashed:yes".to_owned()),
                sort: Some(Sort::UpdatedDown),
                limit: Some(PAGE),
                ..IssueQuery::default()
            };
            let mut issues = Vec::new();
            for _ in 0..pages {
                let page = session.read(Issue::list(&query)).await?;
                issues.extend(page.items);
                query.cursor = page.next_cursor;
                if query.cursor.is_none() {
                    break;
                }
            }
            Ok::<_, RequestError>((issues, query.cursor.is_some()))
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
                        Some(Err(error)) => rsx! {
                            p { class: "failure", role: "alert", "Could not load the trash: {error}" }
                        },
                        Some(Ok((issues, _))) if issues.is_empty() => rsx! {
                            p { class: "quiet", "Trash is empty." }
                        },
                        Some(Ok((issues, has_more))) => rsx! {
                            p { class: "quiet", "Items in trash are permanently deleted after 30 days." }
                            ul { class: "lines",
                                for issue in issues.iter().cloned() {
                                    Trashed { key: "{issue.id}", issue }
                                }
                            }
                            if *has_more {
                                button {
                                    disabled: found.pending(),
                                    onclick: move |_| pages += 1,
                                    "Load more"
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
