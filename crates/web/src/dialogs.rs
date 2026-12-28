//! The dialogs that a command opens, over whichever screen.

use std::time::Duration;

use dioxus::prelude::*;
use jiff::Timestamp;
use topos_api::CommandTrigger;

use crate::commands::{Commands, OpenDialog};
use crate::create::CreateIssue;
use crate::dialog::Dialog;
use crate::issue_fields::IssueFieldPicker;
use crate::keys::{self, BINDINGS, Binding, Place, shown};
use crate::palette::Palette;
use crate::platform;
use crate::relations::{ConfirmMerge, Relate};
use crate::route::Route;
use crate::session::Workspace;

#[component]
pub fn Dialogs() -> Element {
    let commands: Commands = use_context();
    let workspace: Workspace = use_context();
    let mut now = commands.now;
    use_future(move || async move {
        loop {
            platform::pause(Duration::from_secs(30)).await;
            now.set(Timestamp::now());
        }
    });
    use_effect(move || {
        // The dialog has given the focus back before the command, which can move it again.
        if commands.open.read().is_none()
            && let Some(command) = commands.take_next()
        {
            // Only the palette queues one.
            commands.run(command, CommandTrigger::Palette);
        }
    });
    let unread = use_memo(move || {
        let inbox = workspace.replica.read().inbox();
        inbox.iter().filter(|item| item.is_unread).count()
    });
    use_effect(move || platform::set_unread(unread()));
    let mut created = commands.created;
    rsx! {
        match (commands.open)() {
            None => rsx! {},
            Some(OpenDialog::Palette) => rsx! {
                Palette {}
            },
            Some(OpenDialog::Keys) => rsx! {
                KeySheet {}
            },
            Some(OpenDialog::NewIssue(parent)) => rsx! {
                CreateIssue { parent }
            },
            Some(OpenDialog::Field { field, issues, at }) => rsx! {
                IssueFieldPicker {
                    field,
                    issues: issues.clone(),
                    at,
                    onpick: move |patch| commands.edit(&issues, &patch),
                    onclose: move |()| commands.close(),
                }
            },
            Some(OpenDialog::Relate(issue, kind)) => rsx! {
                Relate { issue, kind }
            },
            Some(OpenDialog::Merge { issue, into }) => rsx! {
                ConfirmMerge { issue, into }
            },
        }
        if let Some(key) = created() {
            Created { issue: key, onclose: move |()| created.set(None) }
        }
    }
}

#[component]
fn KeySheet() -> Element {
    let commands: Commands = use_context();
    let only = |place: Place| {
        move |binding: &Binding| {
            let shared = [keys::EVERYWHERE, keys::ISSUE].contains(&binding.places);
            !shared && binding.places.contains(&place)
        }
    };
    let parts = [
        part("Global", |binding| binding.places == keys::EVERYWHERE),
        part("Issues", |binding| binding.places == keys::ISSUE),
        part("Issue list", only(Place::List)),
        part("Inbox", only(Place::Inbox)),
        part("Issue page", only(Place::Issue)),
        part("Project page", only(Place::Project)),
    ];
    rsx! {
        Dialog {
            class: "sheet",
            label: "Keyboard shortcuts",
            closes_outside: true,
            onclose: move |()| commands.close(),
            // Placed first so initial `autofocus` lands at the top of the dialog.
            p {
                button { autofocus: true, onclick: move |_| commands.close(), "Close" }
            }
            for (title, bindings) in parts {
                section {
                    h2 { "{title}" }
                    dl {
                        for binding in bindings {
                            dt {
                                for key in binding.keys {
                                    kbd { "{shown(key)}" }
                                }
                            }
                            dd {
                                "{binding.title}"
                                if let Some(title) = binding.title_on {
                                    " / {title}"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn part(
    title: &'static str,
    has: impl Fn(&Binding) -> bool,
) -> (&'static str, Vec<&'static Binding>) {
    let with_a_key = BINDINGS.iter().filter(|binding| !binding.keys.is_empty());
    (title, with_a_key.filter(|binding| has(binding)).collect())
}

/// Focuses the link so Enter opens the created issue; `onfocusout` dismisses
/// the toast on any other action.
#[component]
fn Created(issue: String, onclose: EventHandler) -> Element {
    let workspace: Workspace = use_context();
    let to = Route::issue(workspace.slug(), issue.clone());
    rsx! {
        div { class: "message", role: "status", onfocusout: move |_| onclose.call(()),
            "Created "
            Link {
                to,
                onclick: move |_| onclose.call(()),
                onmounted: move |event: MountedEvent| async move {
                    _ = event.set_focus(true).await;
                },
                "{issue}"
            }
        }
    }
}
