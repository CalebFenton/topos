use dioxus::prelude::*;
use topos_api::{Favorite, Issue, IssueId, IssuePatch, IssueRow, Ref, RelationType, Title};

use crate::browse::Browse;
use crate::comment::NEW_COMMENT;
use crate::description::{Description, Of};
use crate::details::{Details, use_details};
use crate::favorites::FavoriteButton;
use crate::fields::{self, Fields};
use crate::files::Files;
use crate::icons::StatusIcon;
use crate::inbox::{Here, use_seen};
use crate::issue_link::IssueItem;
use crate::keys::{Command, Place};
use crate::overlay::{Above, Back, Commands, use_commands};
use crate::picker::Field;
use crate::platform;
use crate::reader::ReadBy;
use crate::route::{Anchor, Route};
use crate::session::{Connection, Workspace};
use crate::shell::MenuButton;
use crate::similar::SimilarIssues;
use crate::ties::{AddTie, Links, Relations, Tie};
use crate::trail::Trail;

#[component]
pub fn IssuePage(
    workspace: String,
    issue: ReadSignal<String>,
    comment: ReadSignal<Anchor>,
) -> Element {
    let session: Workspace = use_context();
    // The issue, and its present key if the address has an id or a former key.
    let found = use_memo(move || {
        let replica = session.replica.read();
        let named = issue.read();
        let row = replica.issue_by_key(&Ref::from(named.as_str()))?;
        let key = replica.key_of(row);
        // The number is 0 until the server gives one after a change of team.
        let has_moved = row.number != 0 && !key.eq_ignore_ascii_case(&named);
        Some((row.id, has_moved.then_some(key)))
    });
    use_effect(move || {
        if let Some((_, Some(issue))) = found() {
            navigator().replace(Route::IssuePage {
                workspace: session.slug(),
                issue,
                comment: *comment.peek(),
            });
        }
    });
    let known = use_memo(move || Some(found()?.0));
    let loaded = use_memo(move || session.is_loaded());
    rsx! {
        // Key on `issue` to remount `OpenIssue` and reset all per-issue signals on navigation.
        for issue in known() {
            OpenIssue { key: "{issue}", issue, comment }
        }
        if known().is_none() {
            Bar {}
            main { class: "reading", id: fields::PAGE, tabindex: -1,
                if loaded() {
                    Elsewhere { issue }
                } else {
                    p { class: "quiet", "Loading…" }
                }
            }
        }
    }
}

/// Fallback when a key is absent from the replica: shows trashed issues, or
/// waits for sync.
#[component]
fn Elsewhere(issue: ReadSignal<String>) -> Element {
    let workspace: Workspace = use_context();
    let commands: Commands = use_context();
    use_commands(Place::Other, |_| false);
    let answer = use_resource(move || {
        let named = Ref::from(issue());
        async move { workspace.read(Issue::get(&named)).await }
    });
    let answer = answer.read();
    rsx! {
        match &*answer {
            Some(Err(error)) => rsx! {
                div { class: "notice",
                    h1 { "{issue} not found" }
                    p { "{error}" }
                    Link { to: commands.list(), "Go back" }
                }
            },
            Some(Ok(found)) if found.trashed_at.is_some() => rsx! {
                Trashed { issue: found.clone() }
            },
            // Issue exists on the server; wait for the sync stream to deliver its row.
            Some(Ok(_)) | None => rsx! {
                p { class: "quiet", "Loading…" }
            },
        }
    }
}

#[component]
fn Trashed(issue: Issue) -> Element {
    let workspace: Workspace = use_context();
    let commands: Commands = use_context();
    let id = issue.id;
    use_seen(id);
    let restore = move |_| {
        let named = Ref::from(id.to_string());
        workspace.change(Some(id), Issue::restore(&named));
    };
    rsx! {
        div { class: "notice",
            h1 { "{issue.key} is in trash" }
            p { "“{issue.title}”. Permanently deleted after 30 days." }
            button {
                onmounted: move |event| async move {
                    _ = event.set_focus(true).await;
                },
                onclick: restore,
                "Restore"
            }
            Link { to: commands.list(), "Go back" }
        }
    }
}

#[component]
fn Bar(children: Element) -> Element {
    let commands: Commands = use_context();
    let name = if commands.is_from_inbox() {
        "Inbox"
    } else {
        "Issues"
    };
    rsx! {
        header {
            MenuButton {}
            Back { to: commands.list(), name }
            {children}
            Connection {}
        }
    }
}

#[component]
fn OpenIssue(issue: IssueId, comment: ReadSignal<Anchor>) -> Element {
    let workspace: Workspace = use_context();
    let commands: Commands = use_context();
    let browse: Signal<Browse> = use_context();
    let row = use_memo(move || workspace.replica.read().issue(issue).cloned());
    let details = use_details(issue);
    let page = OpenPage {
        issue,
        workspace,
        commands,
        browse,
        here: use_context(),
        writing: use_signal(|| false),
        details,
        linking: use_signal(|| false),
        opening: use_signal(|| false),
    };
    let mut waited = use_signal(Vec::new);
    use_commands(Place::Issue, move |command| page.run(command));
    use_effect(move || {
        if let Some(row) = &*row.read() {
            let key = workspace.replica.peek().key_of(row);
            platform::set_title(&format!("{key} {} · Topos", row.title));
        }
    });
    use_hook(|| {
        let mut browse = browse;
        if browse.peek().current().is_none() {
            browse.write().go_to(issue);
        }
        waited.set(workspace.new_comments(issue));
    });
    let seen = use_seen(issue);
    let Some(row) = row() else {
        return rsx! {};
    };
    let key = workspace.replica.read().key_of(&row);
    rsx! {
        Bar {
            span { class: "key", "{key}" }
            FavoriteButton { favorite: Favorite::issue(issue) }
        }
        main {
            class: "reading",
            id: fields::PAGE,
            tabindex: -1,
            // Mark notifications arriving while this page is open as read on next interaction.
            onkeydown: move |_| seen.call(()),
            onpointerdown: move |_| seen.call(()),
            onmounted: move |event| async move {
                _ = event.set_focus(true).await;
            },
            article {
                Heading { row: row.clone() }
                Fields { row, details }
                div { class: "text",
                    IssueText { issue, details, writing: page.writing }
                    SubIssues { issue }
                    Relations { issue }
                    Links { issue, details, adding: page.linking }
                    Files { issue, details, opening: page.opening }
                    AddTie { issue, linking: page.linking }
                    SimilarIssues { issue }
                    Trail { issue, details, waited, comment }
                }
            }
        }
    }
}

#[component]
fn IssueText(issue: IssueId, details: Details, writing: Signal<bool>) -> Element {
    let version = details.text.read().as_ref().map(|text| text.version);
    rsx! {
        Description {
            of: Of::Issue(issue),
            text: details.text,
            refused: details.refused,
            by: version.and_then(|version| details.text_written(issue, version)),
            writing,
            merged: details.merged(issue),
            if let Some(version) = version {
                ReadBy { issue, version }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct OpenPage {
    issue: IssueId,
    workspace: Workspace,
    commands: Commands,
    browse: Signal<Browse>,
    here: Here,
    writing: Signal<bool>,
    details: Details,
    linking: Signal<bool>,
    opening: Signal<bool>,
}

impl OpenPage {
    fn run(mut self, command: Command) -> bool {
        let issue = self.issue;
        if let Some(field) = command.field() {
            self.commands.ask(field, issue);
            return true;
        }
        match command {
            Command::Down => self.go(1),
            Command::Up => self.go(-1),
            Command::Rename => platform::focus(TITLE),
            Command::EditDescription => self.writing.set(true),
            Command::AssignToMe => self.workspace.assign_to_me(&[issue]),
            Command::Follow => self.workspace.toggle_follow(issue, self.details),
            Command::MarkRead => match &*self.details.text.peek() {
                Some(text) => self.workspace.toggle_read_mark(issue, text.version),
                None => return false,
            },
            Command::Merge => self.tie(Tie::Merge),
            Command::Comment => platform::write_in(NEW_COMMENT),
            Command::SetParent => self.tie(Tie::Parent),
            Command::AddBlocker => self.tie(Tie::Relation(RelationType::BlockedBy)),
            Command::AddBlocked => self.tie(Tie::Relation(RelationType::Blocks)),
            Command::AddRelated => self.tie(Tie::Relation(RelationType::Related)),
            Command::MarkDuplicate => self.tie(Tie::Relation(RelationType::DuplicateOf)),
            Command::AddLink => self.linking.set(true),
            Command::OpenFile => self.opening.set(true),
            Command::NewSubIssue => self.commands.show(Above::NewIssue(Some(issue))),
            Command::CopyKey => copy(self.workspace, issue, false),
            Command::CopyLink => copy(self.workspace, issue, true),
            Command::Trash => {
                self.workspace.trash(&[issue]);
                navigator().push(self.commands.list());
            }
            Command::Favorite => self.workspace.toggle_favorite(Favorite::issue(issue)),
            _ => return false,
        }
        true
    }

    fn tie(self, tie: Tie) {
        self.commands.show(Above::Tie(self.issue, tie));
    }

    /// Steps through the frozen `Browse` snapshot from when the list was left,
    /// so edits to this issue do not reshuffle j/k order.
    fn go(mut self, by: isize) {
        let next = if self.commands.is_from_inbox() {
            let replica = self.workspace.replica.peek();
            replica.waits_beside(self.issue, by > 0)
        } else {
            self.browse.write().step(by);
            self.browse.peek().current()
        };
        if let Some(next) = next.filter(|next| *next != self.issue)
            && let Some(to) = self.workspace.route_in_inbox(next)
        {
            // Replace history entry so browser Back returns to the list rather than prior issues.
            self.here.0.set(Some(next));
            navigator().replace(to);
        } else if by > 0 && self.commands.is_from_inbox() {
            self.workspace.say("No unread notifications.".to_owned());
        }
    }
}

pub fn copy(workspace: Workspace, issue: IssueId, address: bool) {
    let replica = workspace.replica.peek();
    if let Some(row) = replica.issue(issue) {
        let key = replica.key_of(row);
        let (text, copied) = if address {
            let address = format!("{}{}", platform::server(), workspace.route(row));
            (address, format!("Copied link to {key}"))
        } else {
            (key.clone(), format!("Copied {key}"))
        };
        spawn(async move {
            workspace.say(if platform::copy(&text).await {
                copied
            } else {
                "Could not copy to clipboard.".to_owned()
            });
        });
    }
}

#[component]
fn Heading(row: IssueRow) -> Element {
    let workspace: Workspace = use_context();
    let commands: Commands = use_context();
    let replica = workspace.replica.read();
    let parent = row.parent_id.and_then(|parent| replica.issue(parent));
    let status = replica.names().status_of(row.status_id);
    let issue = row.id;
    let onstatus = move |_| {
        let (x, y) = platform::corner(STATUS).unwrap_or_else(platform::middle);
        commands.show(Above::Value {
            field: Field::Status,
            issue,
            x,
            y: y + 4.0,
        });
    };
    rsx! {
        div { class: "heading-of-page",
            if let Some(parent) = parent {
                p { class: "parent",
                    "Sub-issue of "
                    Link { to: workspace.route(parent),
                        "{replica.key_of(parent)} {parent.title}"
                    }
                }
            }
            div { class: "issue-line",
                if let Some(status) = status {
                    button {
                        id: STATUS,
                        class: "quiet",
                        title: "Change status (S)",
                        "aria-label": "Status: {status.name}",
                        onclick: onstatus,
                        StatusIcon { category: status.category, color: status.color.clone() }
                    }
                }
                span { class: "key", "{replica.key_of(&row)}" }
            }
            Titled { issue, title: row.title }
        }
    }
}

const STATUS: &str = "heading-status";
const TITLE: &str = "title";

/// Always a box. Saves when the person leaves it, and not before: a half-typed title is not for
/// the lists of others.
#[component]
fn Titled(issue: IssueId, title: String) -> Element {
    let workspace: Workspace = use_context();
    let mut typed = use_signal(|| None::<String>);
    let shown = typed().unwrap_or_else(|| title.clone());
    let saved = title.clone();
    rsx! {
        h1 {
            textarea {
                id: TITLE,
                class: "title-edit",
                "aria-label": "Title",
                title: "Rename (R)",
                rows: 1,
                maxlength: 255,
                // The words of the heading, which a value alone does not give it.
                initial_value: "{title}",
                value: "{shown}",
                // A pasted title can have line breaks.
                oninput: move |event| typed.set(Some(event.value().replace(['\r', '\n'], " "))),
                onblur: move |_| {
                    let title = typed.take().map(Title::try_from);
                    if let Some(Ok(title)) = title && title.as_str() != saved {
                        let patch = IssuePatch {
                            title: Some(title).into(),
                            ..IssuePatch::default()
                        };
                        workspace.edit(&[issue], &patch);
                    }
                },
                onkeydown: move |event| {
                    if event.is_composing() {
                        return;
                    }
                    match event.key() {
                        Key::Enter => {}
                        Key::Escape => typed.set(None),
                        _ => return,
                    }
                    event.prevent_default();
                    // Leaving the box saves what is typed.
                    platform::focus(fields::PAGE);
                },
            }
        }
    }
}

#[component]
fn SubIssues(issue: IssueId) -> Element {
    let workspace: Workspace = use_context();
    let children = use_memo(move || {
        let replica = workspace.replica.read();
        let children = replica.sub_issues(issue);
        let is_closed =
            |row: &&&IssueRow| row.times.completed_at.or(row.times.canceled_at).is_some();
        let closed = children.iter().filter(is_closed).count();
        (
            closed,
            children.iter().map(|row| row.id).collect::<Vec<_>>(),
        )
    });
    let (closed, children) = children();
    if children.is_empty() {
        return rsx! {};
    }
    rsx! {
        section { class: "sub-issues",
            h2 {
                "Sub-issues "
                span { class: "count", "{closed} of {children.len()} closed" }
            }
            ul {
                for child in children {
                    IssueItem { key: "{child}", issue: child }
                }
            }
        }
    }
}
