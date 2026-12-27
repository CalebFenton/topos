use dioxus::prelude::*;
use topos_api::{
    Issue, IssueId, IssuePatch, Link as WebLink, LinkUrl, MergeIssue, PutLink, RelationType,
};

use crate::chooser::{At, Choice, Chooser, matching};
use crate::details::Details;
use crate::icons::{Glyph, Icon};
use crate::issue_link::IssueItem;
use crate::markdown::live;
use crate::overlay::{Above, Commands};
use crate::picker::plain;
use crate::platform;
use crate::search::{Hit, use_search};
use crate::session::Workspace;
use crate::written::{When, Who};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tie {
    Parent,
    Relation(RelationType),
    Merge,
}

impl Tie {
    const fn title(self) -> &'static str {
        match self {
            Self::Parent => "Set parent issue",
            Self::Merge => "Merge into issue",
            Self::Relation(RelationType::Blocks) => "Blocks issue",
            Self::Relation(RelationType::BlockedBy) => "Blocked by issue",
            Self::Relation(RelationType::DuplicateOf) => "Close as duplicate of",
            Self::Relation(RelationType::DuplicatedBy) => "Duplicated by",
            Self::Relation(RelationType::Related) => "Related issue",
        }
    }
}

#[component]
pub fn TieTo(issue: IssueId, tie: Tie) -> Element {
    let commands: Commands = use_context();
    let workspace: Workspace = use_context();
    let search = use_search();
    let pick = move |Hit { issue: other, .. }| {
        commands.close();
        match tie {
            Tie::Merge => commands.show(Above::Merge { issue, into: other }),
            Tie::Parent => {
                let patch = IssuePatch {
                    parent: Some(Some(other.to_string().into())).into(),
                    ..IssuePatch::default()
                };
                workspace.edit(&[issue], &patch);
            }
            Tie::Relation(how) => {
                let (named, other) = (issue.to_string().into(), other.to_string().into());
                workspace.change(Some(issue), how.add(&named, &other));
            }
        }
    };
    rsx! {
        Chooser {
            title: tie.title(),
            at: At::Middle,
            search,
            find: move |words: String| {
                let mut found = search.find(&words);
                found.retain(|choice| choice.value.issue != issue);
                found
            },
            onpick: pick,
            onclose: move |()| commands.close(),
        }
    }
}

#[component]
pub fn ConfirmMerge(issue: IssueId, into: IssueId) -> Element {
    let commands: Commands = use_context();
    let workspace: Workspace = use_context();
    let replica = workspace.replica.read();
    let (Some(gone), Some(kept)) = (replica.issue(issue), replica.issue(into)) else {
        return rsx! {};
    };
    let (gone, kept) = (replica.key_of(gone), replica.key_of(kept));
    let merge = move |_| {
        commands.close();
        let into = MergeIssue {
            into: into.to_string().into(),
        };
        // No manual navigation: once `issue` leaves the replica, its key names `into`, and `IssuePage` follows.
        workspace.change(Some(issue), Issue::merge(&issue.to_string().into(), &into));
    };
    rsx! {
        dialog {
            class: "ask",
            "aria-label": "Merge {gone} into {kept}",
            onmounted: move |event| platform::show_modal(&event.data()),
            oncancel: move |event| {
                event.prevent_default();
                commands.close();
            },
            div {
                h2 { "Merge {gone} into {kept}?" }
                p { "This cannot be undone." }
                ul {
                    li { "{gone} will be deleted and its key will redirect to {kept}." }
                    li {
                        "Comments, links, relations, sub-issues, and version history move to {kept}. The title and description become a comment."
                    }
                    li {
                        "Status, priority, assignee, labels, project, cycle, due date, and estimate are discarded."
                    }
                }
                div { class: "buttons",
                    button { autofocus: true, onclick: move |_| commands.close(), "Cancel" }
                    button { class: "danger", onclick: merge, "Merge" }
                }
            }
        }
    }
}

const fn heading(how: RelationType) -> &'static str {
    match how {
        RelationType::BlockedBy => "Blocked by",
        RelationType::Blocks => "Blocks",
        RelationType::DuplicateOf => "Duplicate of",
        RelationType::DuplicatedBy => "Duplicates",
        RelationType::Related => "Related",
    }
}

#[component]
pub fn Relations(issue: IssueId) -> Element {
    let workspace: Workspace = use_context();
    let relations = use_memo(move || {
        let replica = workspace.replica.read();
        let row = replica.issue(issue);
        row.map_or_default(|row| row.parts.relations.clone())
    });
    let relations = relations();
    let of = |how| {
        let some = relations.iter().filter(move |(kind, _)| *kind == how);
        some.map(|(_, other)| *other).collect::<Vec<_>>()
    };
    let groups = RelationType::ALL.map(|how| (how, of(how)));
    rsx! {
        for (how , others) in groups {
            if !others.is_empty() {
                section { "aria-label": heading(how),
                    h2 { {heading(how)} }
                    ul {
                        for other in others {
                            IssueItem { key: "{other}", issue: other,
                                button {
                                    class: "quiet",
                                    onclick: move |_| {
                                        let named = issue.to_string().into();
                                        let call = how.remove(&named, &other.to_string().into());
                                        workspace.change(Some(issue), call);
                                    },
                                    "Remove"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
pub fn Links(issue: IssueId, details: Details, adding: Signal<bool>) -> Element {
    let workspace: Workspace = use_context();
    let mut adding = adding;
    let links = details.links.read();
    if links.is_empty() && !adding() {
        return rsx! {};
    }
    rsx! {
        section { class: "links", "aria-label": "Links",
            h2 { "Links" }
            ul {
                for link in links.iter().cloned() {
                    WebItem { key: "{link.id}", issue, link }
                }
            }
            if adding() {
                AddLink {
                    onclose: move |()| adding.set(false),
                    onadd: move |url| {
                        adding.set(false);
                        let link = PutLink { url, title: None.into() };
                        let call = WebLink::put(&issue.to_string().into(), &link);
                        workspace.change(Some(issue), call);
                    },
                }
            }
        }
    }
}

#[component]
fn WebItem(issue: IssueId, link: WebLink) -> Element {
    let workspace: Workspace = use_context();
    let remove = move |url: &str| {
        if let Ok(url) = url.parse::<LinkUrl>() {
            let call = WebLink::delete(&issue.to_string().into(), url);
            workspace.change(Some(issue), call);
        }
    };
    let shown = link.title.clone().unwrap_or_else(|| link.url.clone());
    let url = link.url.clone();
    rsx! {
        li { class: "web",
            a {
                href: live(&link.url),
                title: "{link.url}",
                target: "_blank",
                rel: "noopener noreferrer nofollow",
                "{shown}"
            }
            if let Some(state) = link.pull_request {
                span { class: "state {state.name()}", "{state.name()}" }
            }
            span { class: "by",
                Who { actor: link.created_by }
                When { at: link.created_at }
            }
            button { class: "quiet", onclick: move |_| remove(&url), "Remove" }
        }
    }
}

/// Adds the scheme that people leave out. A port is not a scheme: `localhost:3000`.
fn whole_url(typed: &str) -> String {
    let typed = typed.trim();
    let has_scheme = typed.split_once(':').is_some_and(|(before, after)| {
        let is_port = after.starts_with(|c: char| c.is_ascii_digit());
        !is_port && !before.contains(['.', '/', '?', '#'])
    });
    if has_scheme {
        typed.to_owned()
    } else {
        format!("https://{typed}")
    }
}

#[component]
fn AddLink(onadd: EventHandler<LinkUrl>, onclose: EventHandler) -> Element {
    let mut typed = use_signal(String::new);
    let mut why = use_signal(String::new);
    rsx! {
        form {
            class: "line",
            onsubmit: move |event| {
                event.prevent_default();
                match whole_url(&typed.peek()).parse() {
                    Ok(url) => onadd.call(url),
                    Err(wrong) => why.set(wrong),
                }
            },
            input {
                "aria-label": "Link URL",
                placeholder: "https://…",
                autocomplete: "off",
                onmounted: move |event| async move {
                    _ = event.set_focus(true).await;
                },
                oninput: move |event| typed.set(event.value()),
                onkeydown: move |event| {
                    if event.key() == Key::Escape {
                        onclose.call(());
                    }
                },
            }
            button { "Add link" }
        }
        p { class: "failure", role: "alert", "{why}" }
    }
}

const RELATIONS: [(&str, Tie); 5] = [
    ("Blocked by…", Tie::Relation(RelationType::BlockedBy)),
    ("Blocks…", Tie::Relation(RelationType::Blocks)),
    ("Related to…", Tie::Relation(RelationType::Related)),
    ("Duplicate of…", Tie::Relation(RelationType::DuplicateOf)),
    ("Merge into…", Tie::Merge),
];

const RELATION: &str = "add-relation";

#[component]
pub fn AddTie(issue: IssueId, linking: Signal<bool>) -> Element {
    let commands: Commands = use_context();
    let mut linking = linking;
    let mut relating = use_signal(|| None::<(f64, f64)>);
    let relate = move |_| {
        let corner = platform::corner(RELATION).unwrap_or_else(platform::middle);
        relating.set(Some(corner));
    };
    rsx! {
        div { class: "add",
            button {
                class: "quiet",
                onclick: move |_| commands.show(Above::NewIssue(Some(issue))),
                Icon { glyph: Glyph::Create }
                "Sub-issue"
            }
            button { class: "quiet", onclick: move |_| linking.set(true),
                Icon { glyph: Glyph::Create }
                "Link"
            }
            button {
                id: RELATION,
                class: "quiet",
                "aria-haspopup": "dialog",
                onclick: relate,
                Icon { glyph: Glyph::Create }
                "Relation"
            }
        }
        if let Some((x, y)) = relating() {
            Chooser {
                title: "Add relation",
                at: At::Corner { x, y: y + 4.0 },
                find: move |words: String| matching(&relations(), &words),
                onpick: move |tie: Tie| {
                    relating.set(None);
                    commands.show(Above::Tie(issue, tie));
                },
                onclose: move |()| relating.set(None),
            }
        }
    }
}

fn relations() -> [Choice<Tie>; 5] {
    RELATIONS.map(|(name, tie)| plain(tie, name, String::new(), false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_gets_the_scheme_that_it_lacks_and_keeps_the_one_it_has() {
        for (typed, expected) in [
            (
                "github.com/acme/api/pull/7",
                "https://github.com/acme/api/pull/7",
            ),
            (
                " example.com:8080/a?at=1:2 ",
                "https://example.com:8080/a?at=1:2",
            ),
            ("localhost:3000/x", "https://localhost:3000/x"),
            ("http://example.com", "http://example.com"),
            ("javascript:alert(1)", "javascript:alert(1)"),
        ] {
            assert_eq!(whole_url(typed), expected);
        }
    }
}
