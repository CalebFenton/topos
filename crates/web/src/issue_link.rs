use dioxus::prelude::*;
use topos_api::{CommentId, IssueId, Ref};

use crate::icons::{Avatar, StatusIcon};
use crate::session::Workspace;

/// Renders as plain text when unknown so non-issue tokens like `UTF-8` stay plain.
#[component]
pub fn IssueRef(written: String) -> Element {
    let workspace: Workspace = use_context();
    let named = Ref::from(written.as_str());
    let issue = use_memo(use_reactive!(|named| {
        workspace.replica.read().issue_by_key(&named).cloned()
    }));
    let Some(issue) = issue() else {
        return rsx! { "{written}" };
    };
    let replica = workspace.replica.read();
    let status = replica.names().status_of(issue.status_id);
    rsx! {
        Link { class: "issue-ref", to: workspace.route(&issue), title: "{issue.title}",
            if let Some(status) = status {
                StatusIcon { category: status.category, color: status.color.clone() }
            }
            "{written}"
        }
    }
}

#[component]
pub fn UserRef(written: String) -> Element {
    let workspace: Workspace = use_context();
    let replica = workspace.replica.read();
    let name = written.trim_start_matches('@').to_lowercase();
    let mut users = replica.names().users.iter();
    match users.find(|user| user.active && user.username == name) {
        Some(user) => rsx! {
            strong { class: "mention", title: "{user.name}", "{written}" }
        },
        None => rsx! { "{written}" },
    }
}

/// Leads to `comment`, if one is given. `why` says what the issue is here for.
#[component]
pub fn IssueItem(
    issue: IssueId,
    comment: Option<CommentId>,
    why: Option<String>,
    #[props(default)] onopen: EventHandler,
    #[props(default)] children: Element,
) -> Element {
    let workspace: Workspace = use_context();
    let replica = workspace.replica.read();
    let Some(row) = replica.issue(issue) else {
        return rsx! {};
    };
    let status = replica.names().status_of(row.status_id);
    let assignee = row.assignee_id.and_then(|id| replica.names().user_of(id));
    rsx! {
        li { class: "item",
            Link { to: workspace.route_at(row, comment), onclick: move |_| onopen.call(()),
                if let Some(status) = status {
                    StatusIcon { category: status.category, color: status.color.clone() }
                }
                span { class: "key", "{replica.key_of(row)}" }
                span { class: "title", "{row.title}" }
                if let Some(why) = why {
                    span { class: "why", "{why}" }
                }
                if let Some(user) = assignee {
                    small { title: "Assigned to {user.name}",
                        Avatar { name: user.name.clone(), username: user.username.clone() }
                    }
                }
            }
            {children}
        }
    }
}
