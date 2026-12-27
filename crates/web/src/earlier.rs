//! The texts that an edit of a description or a comment replaced.

use dioxus::prelude::*;
use jiff::Timestamp;
use topos_api::{Actor, ClientError, CommentId, CommentVersion, DescriptionVersion, Project, Ref};

use crate::description::Of;
use crate::fields::PAGE;
use crate::markdown::Markdown;
use crate::platform;
use crate::session::Workspace;
use crate::written::{When, Who};

#[derive(Clone, Copy, PartialEq)]
pub enum Texts {
    Description(Of),
    Comment(CommentId),
}

#[derive(Clone, PartialEq)]
struct Old {
    version: i32,
    /// Key of the merged issue whose description it was.
    from_issue: Option<String>,
    actor: Actor,
    at: Timestamp,
}

impl From<DescriptionVersion> for Old {
    fn from(old: DescriptionVersion) -> Self {
        Self {
            version: old.version,
            from_issue: old.from_issue,
            actor: old.actor,
            at: old.at,
        }
    }
}

impl From<CommentVersion> for Old {
    fn from(old: CommentVersion) -> Self {
        Self {
            version: old.version,
            from_issue: None,
            actor: old.actor,
            at: old.at,
        }
    }
}

impl Texts {
    async fn list(self, workspace: Workspace) -> Result<Vec<Old>, ClientError> {
        let call = match self {
            Self::Comment(id) => {
                let page = workspace.read(CommentVersion::list(&id.to_string().into()));
                return Ok(page.await?.items.into_iter().map(Old::from).collect());
            }
            Self::Description(of @ Of::Issue(_)) => DescriptionVersion::list(&of.named()),
            Self::Description(of @ Of::Project(_)) => Project::description_versions(&of.named()),
        };
        let page = workspace.read(call).await?;
        Ok(page.items.into_iter().map(Old::from).collect())
    }

    async fn read(self, workspace: Workspace, old: Old) -> Result<String, ClientError> {
        let version = old.version.to_string().into();
        let call = match self {
            Self::Comment(id) => {
                let call = CommentVersion::get(&id.to_string().into(), &version);
                return Ok(workspace.read(call).await?.body);
            }
            Self::Description(of @ Of::Issue(_)) => {
                let issue = old.from_issue.map_or_else(|| of.named(), Ref::from);
                DescriptionVersion::get(&issue, &version)
            }
            Self::Description(of @ Of::Project(_)) => {
                Project::description_version(&of.named(), &version)
            }
        };
        Ok(workspace.read(call).await?.description)
    }
}

/// Closes the earlier texts instead of leaving the page.
fn on_escape(event: &KeyboardEvent, mut older: Signal<bool>) {
    if older() && event.key() == Key::Escape {
        event.prevent_default();
        older.set(false);
        platform::focus(PAGE);
    }
}

#[component]
pub fn EarlierButton(older: Signal<bool>) -> Element {
    let mut older = older;
    rsx! {
        button {
            class: "quiet",
            "aria-expanded": older(),
            onclick: move |_| older.toggle(),
            onkeydown: move |event| on_escape(&event, older),
            "Version history"
        }
    }
}

/// Reads the list again when `edition` changes: the present version, and how
/// many issues were merged into this one. Without `onagain` the reader may not
/// write the text.
#[component]
pub fn Earlier(
    of: Texts,
    edition: ReadSignal<(i32, usize)>,
    older: Signal<bool>,
    onagain: Option<EventHandler<String>>,
) -> Element {
    let workspace: Workspace = use_context();
    let read = use_resource(move || {
        edition.read();
        of.list(workspace)
    });
    let read = read.read();
    rsx! {
        ol {
            class: "versions",
            "aria-label": "Version history",
            // A click on a text puts the focus here, where Escape is heard.
            tabindex: -1,
            onkeydown: move |event| on_escape(&event, older),
            match &*read {
                None => rsx! {
                    li { class: "quiet", "Loading…" }
                },
                Some(Err(error)) => rsx! {
                    li { class: "failure", "{error}" }
                },
                Some(Ok(all)) if all.is_empty() => rsx! {
                    li { class: "quiet", "No previous versions." }
                },
                Some(Ok(all)) => rsx! {
                    for old in all.iter().rev().cloned() {
                        EarlierText {
                            key: "{old.from_issue:?} {old.version}",
                            of,
                            old,
                            onagain,
                        }
                    }
                },
            }
        }
    }
}

#[component]
fn EarlierText(of: Texts, old: Old, onagain: Option<EventHandler<String>>) -> Element {
    let workspace: Workspace = use_context();
    let mut open = use_signal(|| false);
    let asked = old.clone();
    let text = use_resource(move || {
        let asked = open().then(|| asked.clone());
        async move {
            let text = of.read(workspace, asked?).await;
            Some(text.map_err(|error| error.to_string()))
        }
    });
    let text = text.read().clone().flatten();
    let again = "Restore version";
    let name = match &old.from_issue {
        Some(key) => format!("{key}, version {}", old.version),
        None => format!("Version {}", old.version),
    };
    rsx! {
        li {
            button {
                class: "quiet",
                "aria-expanded": open(),
                onclick: move |_| open.toggle(),
                "{name}"
            }
            " "
            Who { actor: old.actor }
            " "
            When { at: old.at }
            match text {
                None => rsx! {},
                Some(Err(why)) => rsx! {
                    p { class: "failure", "{why}" }
                },
                Some(Ok(text)) => rsx! {
                    Markdown { text: text.clone() }
                    if let Some(onagain) = onagain {
                        button { onclick: move |_| onagain.call(text.clone()), {again} }
                    }
                },
            }
        }
    }
}
