mod fields;

use dioxus::prelude::*;
use topos_api::replica::RequestError;
use topos_api::{
    Favorite, Issue, IssueId, IssuePatch, IssueRow, ProblemType, Ref, RelationType, Title,
};

use crate::activity::Activity;
use crate::chooser::At;
use crate::commands::{Back, Commands, OpenDialog, use_commands};
use crate::comment::NEW_COMMENT;
use crate::description::Description;
use crate::favorites::FavoriteButton;
use crate::files::Files;
use crate::icons::StatusIcon;
use crate::inbox::{InboxCursor, use_seen};
use crate::inline_field::use_inline_text;
use crate::issue_details::{Details, use_details};
use crate::issue_fields::Field;
use crate::issue_link::IssueItem;
use crate::keys::{Command, Place};
use crate::list_cursor::ListCursor;
use crate::platform;
use crate::read_mark::ReadBy;
use crate::relations::{AddToIssue, Links, RelationKind, Relations};
use crate::route::{Anchor, Route};
use crate::session::{Connection, Workspace};
use crate::shell::{MenuButton, PAGE};
use crate::similar::SimilarIssues;
use crate::text_of::TextOf;
use fields::Fields;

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
            main { class: "reading", id: PAGE, tabindex: -1,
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
                    h1 {
                        if is_missing(error) { "{issue} not found" } else { "Could not load {issue}" }
                    }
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

fn is_missing(error: &RequestError) -> bool {
    matches!(error, RequestError::Refused(problem) if problem.r#type == ProblemType::NotFound)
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
    let cursor: Signal<ListCursor> = use_context();
    let row = use_memo(move || workspace.replica.read().issue(issue).cloned());
    let details = use_details(issue);
    let page = OpenPage {
        issue,
        workspace,
        commands,
        cursor,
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
        let mut cursor = cursor;
        if cursor.peek().current().is_none() {
            cursor.write().go_to(issue);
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
            id: PAGE,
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
                    AddToIssue { issue, linking: page.linking }
                    SimilarIssues { issue }
                    Activity { issue, details, waited, comment }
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
            of: TextOf::Issue(issue),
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
    cursor: Signal<ListCursor>,
    here: InboxCursor,
    writing: Signal<bool>,
    details: Details,
    linking: Signal<bool>,
    opening: Signal<bool>,
}

impl OpenPage {
    fn run(mut self, command: Command) -> bool {
        let issue = self.issue;
        match command {
            Command::Down => self.go(1),
            Command::Up => self.go(-1),
            Command::Rename => platform::focus(TITLE),
            Command::EditDescription => self.writing.set(true),
            Command::Follow => self.workspace.toggle_follow(issue, self.details),
            Command::MarkRead => match &*self.details.text.peek() {
                Some(text) => self.workspace.toggle_read_mark(issue, text.version),
                None => return false,
            },
            Command::Merge => self.relate(RelationKind::Merge),
            Command::Comment => platform::write_in(NEW_COMMENT),
            Command::SetParent => self.relate(RelationKind::Parent),
            Command::AddBlocker => self.relate(RelationKind::Relation(RelationType::BlockedBy)),
            Command::AddBlocked => self.relate(RelationKind::Relation(RelationType::Blocks)),
            Command::AddRelated => self.relate(RelationKind::Relation(RelationType::Related)),
            Command::MarkDuplicate => {
                self.relate(RelationKind::Relation(RelationType::DuplicateOf));
            }
            Command::AddLink => self.linking.set(true),
            Command::OpenFile => self.opening.set(true),
            Command::NewSubIssue => self.commands.show(OpenDialog::NewIssue(Some(issue))),
            _ => return false,
        }
        true
    }

    fn relate(self, kind: RelationKind) {
        self.commands.show(OpenDialog::Relate(self.issue, kind));
    }

    /// Steps through the frozen `ListCursor` snapshot from when the list was left,
    /// so edits to this issue do not reshuffle j/k order.
    fn go(mut self, by: isize) {
        let next = if self.commands.is_from_inbox() {
            let replica = self.workspace.replica.peek();
            replica.unread_beside(self.issue, by > 0)
        } else {
            self.cursor.write().step(by);
            self.cursor.peek().current()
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

#[component]
fn Heading(row: IssueRow) -> Element {
    let workspace: Workspace = use_context();
    let commands: Commands = use_context();
    let replica = workspace.replica.read();
    let parent = row.parent_id.and_then(|parent| replica.issue(parent));
    let status = replica.names().status_of(row.status_id);
    let issue = row.id;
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
                        onclick: move |_| {
                            commands.ask_at(Field::Status, vec![issue], At::below(&[STATUS]));
                        },
                        StatusIcon { category: status.category, color: status.color.clone() }
                    }
                }
                span { class: "key", "{replica.key_of(&row)}" }
            }
            TitleField { issue, title: row.title }
        }
    }
}

const STATUS: &str = "heading-status";
const TITLE: &str = "title";

/// Saves when the person leaves it, and not before: a half-typed title is not for the lists of
/// others.
#[component]
fn TitleField(issue: IssueId, title: ReadSignal<String>) -> Element {
    let workspace: Workspace = use_context();
    let text = use_inline_text(title, move |typed| {
        let title = Title::try_from(typed).ok();
        // The page shows an edit before the server answers.
        if let Some(title) = title.clone() {
            let patch = IssuePatch {
                title: Some(title).into(),
                ..IssuePatch::default()
            };
            workspace.edit(&[issue], &patch);
        }
        Box::pin(async move { title.map(Title::into_inner) })
    });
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
                value: "{text.shown()}",
                // A pasted title can have line breaks.
                oninput: move |event| text.write(event.value().replace(['\r', '\n'], " ")),
                onblur: move |_| text.save(),
                onkeydown: move |event| text.onkeydown(&event),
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
