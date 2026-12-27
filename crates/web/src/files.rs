use dioxus::prelude::*;
use topos_api::{File, FileId, IssueId, Role};

use crate::chooser::{At, Choice, Chooser, Mark, matching};
use crate::delete::Delete;
use crate::details::Details;
use crate::platform;
use crate::session::Workspace;
use crate::written::{When, Who};

#[component]
pub fn Files(issue: IssueId, details: Details, opening: Signal<bool>) -> Element {
    let workspace: Workspace = use_context();
    let mut opening = opening;
    let open = move |file: FileId| {
        platform::open_beside(&File::address(file, &workspace.slug()));
    };
    use_effect(move || {
        if opening()
            && let [only] = details.files.read().as_slice()
        {
            opening.set(false);
            open(only.id);
        }
    });
    let files = details.files.read();
    rsx! {
        if !files.is_empty() {
            section { class: "files", "aria-label": "Files",
                h2 { "Files" }
                ul {
                    for file in files.iter().cloned() {
                        FileItem { key: "{file.id}", issue, file }
                    }
                }
            }
        }
        if opening() && files.len() != 1 {
            Chooser {
                title: "Open file",
                at: At::Middle,
                find: move |words: String| matching(&choices(&details.files.read()), &words),
                onpick: move |file| {
                    opening.set(false);
                    open(file);
                },
                onclose: move |()| opening.set(false),
            }
        }
    }
}

/// Newest first so the most recently attached file sits at the top.
fn choices(files: &[File]) -> Vec<Choice<FileId>> {
    let choice = |file: &File| Choice {
        value: file.id,
        name: file.name.clone(),
        detail: format!(
            "{}, {}",
            platform::local(file.created_at).strftime("%-d %b %H:%M"),
            file.shown_size()
        ),
        why: None,
        mark: Mark::None,
        now: false,
    };
    files.iter().rev().map(choice).collect()
}

#[component]
fn FileItem(issue: IssueId, file: File) -> Element {
    let workspace: Workspace = use_context();
    let replica = workspace.replica.read();
    let names = replica.names();
    let me = names.me.and_then(|me| names.user_of(me));
    let may_delete = me.is_some_and(|me| {
        me.role == Role::Admin || file.created_by.user.as_ref() == Some(&me.username)
    });
    let id = file.id;
    let ondelete = move |()| {
        workspace.change(Some(issue), File::delete(&id.to_string().into()));
    };
    rsx! {
        li { class: "web",
            a {
                href: File::address(id, &workspace.slug()),
                title: "{file.name}",
                target: "_blank",
                rel: "noopener noreferrer",
                "{file.name}"
            }
            span { class: "by",
                span { "{file.shown_size()}" }
                Who { actor: file.created_by.clone() }
                When { at: file.created_at }
            }
            if may_delete {
                Delete {
                    what: file.name.clone(),
                    ondelete,
                    "Kept in trash for 30 days."
                }
            }
        }
    }
}
