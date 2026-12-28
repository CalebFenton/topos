use dioxus::prelude::*;
use topos_api::{Followers as Following, Issue, IssueId, MarkRead, Ref};

use crate::format::When;
use crate::issue_details::Details;
use crate::session::Workspace;

impl Workspace {
    pub fn toggle_read_mark(self, issue: IssueId, version: i32) {
        let (is_mine, title) = {
            let replica = self.replica.peek();
            let Some(row) = replica.issue(issue) else {
                return;
            };
            let is_mine = row.is_read() && row.read.read_by_user_id == replica.names().me;
            (is_mine, row.title.clone())
        };
        let named = Ref::from(issue.to_string());
        self.change(
            Some(issue),
            if is_mine {
                Issue::unmark_read(&named)
            } else {
                Issue::mark_read(&named, &MarkRead { version, title })
            },
        );
    }

    pub fn toggle_follow(self, issue: IssueId, details: Details) {
        let follows = details.followers.peek().contains(&self.username());
        let mut followers = details.followers;
        let call = Following::follow(&issue.to_string().into(), !follows);
        self.change_then(Some(issue), call, move |now| {
            // Issue page may have unmounted while the request was in flight.
            if let Ok(mut followers) = followers.try_write() {
                *followers = now.followers;
            }
        });
    }

    fn username(self) -> String {
        let replica = self.replica.read();
        let names = replica.names();
        let me = names.me.and_then(|me| names.user_of(me));
        me.map_or_else(String::new, |me| me.username.clone())
    }
}

#[component]
pub fn ReadBy(issue: IssueId, version: i32) -> Element {
    let workspace: Workspace = use_context();
    let replica = workspace.replica.read();
    let Some(row) = replica.issue(issue) else {
        return rsx! {};
    };
    let (read, is_now) = (row.read, row.is_read());
    let names = replica.names();
    let user = read.read_by_user_id.and_then(|user| names.user_of(user));
    let is_mine = is_now && read.read_by_user_id == names.me;
    let name = user.map(|user| user.name.as_str());
    let title = match read.read_version {
        _ if is_mine => "Clear read mark (V)".to_owned(),
        Some(old) if !is_now && old != version => {
            format!("Updated since v{old} (now v{version}). Mark read (V)")
        }
        _ => "Mark read (V)".to_owned(),
    };
    rsx! {
        button {
            class: "quiet read-by",
            title,
            "aria-pressed": is_mine,
            onclick: move |_| workspace.toggle_read_mark(issue, version),
            match (name, read.read_at) {
                (Some(name), Some(at)) if is_now => rsx! {
                    span { class: "read",
                        if is_mine { "Read by you " } else { "Read by {name} " }
                    }
                    When { at }
                },
                (Some(name), Some(_)) => rsx! {
                    span { class: "outdated",
                        if let Some(old) = read.read_version {
                            "Updated since {name} read v{old}"
                        } else {
                            "Updated since {name} read"
                        }
                    }
                },
                _ => rsx! { "Mark read" },
            }
        }
    }
}

#[component]
pub fn Followers(issue: IssueId, details: Details) -> Element {
    let workspace: Workspace = use_context();
    let me = workspace.username();
    let followers = details.followers.read();
    let replica = workspace.replica.read();
    let named = followers.iter().map(|username| {
        let mut users = replica.names().users.iter();
        let user = users.find(|user| user.username == *username);
        user.map_or(username.as_str(), |user| &user.name)
    });
    let named = named.collect::<Vec<_>>().join(", ");
    let follows = followers.contains(&me);
    rsx! {
        dt { class: "stays", "Subscribers" }
        dd {
            button {
                class: "chip",
                title: if follows { "Subscribed to comments and status changes. Unsubscribe (Shift S)" } else { "Subscribe to comments and status changes (Shift S)" },
                "aria-label": if follows { "Subscribers: {named}. Unsubscribe" } else { "Subscribe" },
                "aria-pressed": follows,
                onclick: move |_| workspace.toggle_follow(issue, details),
                if named.is_empty() {
                    span { class: "quiet", "None" }
                } else {
                    "{named}"
                }
            }
        }
    }
}
