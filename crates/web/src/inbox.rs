use std::iter;

use dioxus::prelude::*;
use jiff::Timestamp;
use topos_api::replica::Told;
use topos_api::{
    Actor, CommentId, IssueId, NotificationReason, NotificationRow, NotificationsPatch, Priority,
};

use crate::icons::{PriorityIcon, StatusIcon};
use crate::issue_page::copy;
use crate::keys::{Command, Place, shown};
use crate::lists::Whose;
use crate::overlay::{Above, Commands, use_commands};
use crate::platform;
use crate::route::Route;
use crate::session::{Connection, Workspace};
use crate::shell::MenuButton;
use crate::written::{When, Who};

const SHOWN: usize = 3;

/// Inbox cursor stored in `Shell` context so returning from an issue restores position.
#[derive(Clone, Copy, PartialEq)]
pub struct Here(pub Signal<Option<IssueId>>);

impl Workspace {
    fn mark(mut self, read: bool, issues: impl Iterator<Item = IssueId>, until: Timestamp) {
        let mark = mark_of(read, issues, until);
        self.replica.write().marks_told(&mark);
        self.say_done(String::new());
        self.mark_told(&mark);
    }

    pub fn new_comments(self, issue: IssueId) -> Vec<CommentId> {
        let told = self.replica.peek().inbox().into_iter();
        let mut told = told.filter(|told| told.waits && told.issue == issue);
        let told = told.next().map_or_default(|told| told.notifications);
        let comments = told.iter().rev().filter_map(|told| told.comment_id);
        comments.collect()
    }
}

/// Marks the notifications of `issue` read, now and whenever the result is
/// called, if the tab has focus.
pub fn use_seen(issue: IssueId) -> Callback {
    let workspace: Workspace = use_context();
    // `read_at` arrives with the sync stream, so without this each key press until then asks again.
    let mut sent = use_signal(|| None);
    let seen = use_callback(move |()| {
        let until = workspace.replica.peek().waits_until(issue);
        if let Some(at) = until
            && until != *sent.peek()
            && platform::has_focus()
        {
            sent.set(until);
            workspace.mark_told(&mark_of(true, iter::once(issue), at));
        }
    });
    use_hook(|| seen.call(()));
    seen
}

fn mark_of(
    read: bool,
    issues: impl Iterator<Item = IssueId>,
    until: Timestamp,
) -> NotificationsPatch {
    let issues = issues.map(|issue| issue.to_string().into());
    NotificationsPatch {
        read,
        issues: Some(issues.collect()).into(),
        until: Some(until).into(),
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Screen {
    workspace: Workspace,
    commands: Commands,
    told: Memo<Vec<Told>>,
    here: Signal<Option<IssueId>>,
}

fn element(issue: IssueId) -> String {
    format!("told-{issue}")
}

impl Screen {
    fn go(mut self, issue: IssueId) {
        self.here.set(Some(issue));
        platform::reveal(&element(issue));
    }

    fn step(self, down: bool) {
        let told = self.told.peek();
        let at = told
            .iter()
            .position(|told| Some(told.issue) == *self.here.peek());
        let next = match at {
            None => Some(0),
            Some(at) if down => Some(at + 1),
            Some(at) => at.checked_sub(1),
        };
        if let Some(next) = next.and_then(|next| told.get(next)) {
            self.go(next.issue);
        }
    }

    fn toggle_read(self, issue: IssueId) {
        let told = self.told.peek();
        let Some(told) = told.iter().find(|told| told.issue == issue) else {
            return;
        };
        self.workspace
            .mark(told.waits, iter::once(issue), told.at());
        if told.waits
            && let Some(next) = self.next_waiting(issue)
        {
            self.go(next);
        }
    }

    fn next_waiting(self, issue: IssueId) -> Option<IssueId> {
        let replica = self.workspace.replica.peek();
        let below = replica.waits_beside(issue, true);
        below.or_else(|| replica.waits_beside(issue, false))
    }

    fn read_all(self) {
        let told = self.told.peek();
        let waiting = told.iter().take_while(|told| told.waits);
        // Relies on newest-first ordering: `first.at()` bounds every unread item.
        if let Some(first) = told.first().filter(|told| told.waits) {
            let issues = waiting.map(|told| told.issue);
            self.workspace.mark(true, issues, first.at());
            self.workspace.say_done("Marked all as read.".to_owned());
        }
    }

    fn run(self, command: Command) -> bool {
        match command {
            Command::Down => self.step(true),
            Command::Up => self.step(false),
            Command::ReadAll => self.read_all(),
            Command::Dismiss => self.workspace.dismiss(),
            command => {
                let current = *self.here.peek();
                let told = self.told.peek();
                let current = current.filter(|here| told.iter().any(|told| told.issue == *here));
                return current.is_some_and(|issue| self.act(command, issue));
            }
        }
        true
    }

    fn act(self, command: Command, issue: IssueId) -> bool {
        let workspace = self.workspace;
        // An issue in the trash opens and is marked, and nothing else.
        let is_trashed = workspace.replica.peek().issue(issue).is_none();
        if is_trashed && !matches!(command, Command::Open | Command::ToggleRead) {
            return false;
        }
        if let Some(field) = command.field() {
            let corner = platform::corner(&element(issue));
            let (x, y) = corner.unwrap_or_else(platform::middle);
            self.commands.show(Above::Value { field, issue, x, y });
            return true;
        }
        match command {
            Command::Open => {
                if let Some(route) = workspace.route_in_inbox(issue) {
                    navigator().push(route);
                }
            }
            Command::ToggleRead => self.toggle_read(issue),
            Command::AssignToMe => workspace.assign_to_me(&[issue]),
            Command::CopyKey | Command::CopyLink => {
                copy(workspace, issue, command == Command::CopyLink);
            }
            Command::Favorite => workspace.toggle_favorite(topos_api::Favorite::issue(issue)),
            Command::Trash => {
                self.step(true);
                workspace.trash(&[issue]);
            }
            _ => return false,
        }
        true
    }
}

#[component]
pub fn Inbox(workspace: String) -> Element {
    let session: Workspace = use_context();
    let commands: Commands = use_context();
    let Here(mut here) = use_context();
    let told = use_memo(move || session.replica.read().inbox());
    let screen = Screen {
        workspace: session,
        commands,
        told,
        here,
    };
    use_commands(Place::Inbox, move |command| screen.run(command));
    use_hook(|| {
        commands.comes_from(Route::Inbox { workspace });
        // Advance cursor if returning from an issue that was marked read while open.
        let read = here.peek().filter(|issue| {
            let told = told.peek();
            told.iter().any(|told| told.issue == *issue && !told.waits)
        });
        if let Some(next) = read.and_then(|issue| screen.next_waiting(issue)) {
            here.set(Some(next));
        }
    });
    use_effect(|| platform::set_title("Inbox · Topos"));
    let mut idle = use_signal(|| false);
    use_effect(move || {
        let told = told.read();
        let waits = told.first().is_some_and(|first| first.waits);
        // Jump cursor to the first new unread item when transitioning out of inbox zero.
        if (here.peek().is_none() || waits && *idle.peek())
            && let Some(first) = told.first()
        {
            here.set(Some(first.issue));
        }
        idle.set(!waits);
    });
    let loaded = use_memo(move || session.is_loaded());
    let told = told.read();
    let (waiting, read) = told.split_at(told.iter().take_while(|told| told.waits).count());
    rsx! {
        header {
            MenuButton {}
            h1 { "Inbox" }
            if !waiting.is_empty() {
                button { title: shown("Shift+u"), onclick: move |_| screen.read_all(), "Mark all as read" }
            }
            Connection {}
        }
        main { class: "inbox",
            if waiting.is_empty() {
                p { class: "quiet",
                    if loaded() { "No unread notifications." } else { "Loading…" }
                }
                if loaded() && read.is_empty() {
                    p {
                        Link { to: Route::issues(session.slug(), &Whose::Everyone.first()),
                            "View active issues"
                        }
                    }
                }
            } else {
                ul { "aria-label": "Unread",
                    for told in waiting.iter().cloned() {
                        Line { key: "{told.issue}", screen, told }
                    }
                }
            }
            if !read.is_empty() {
                h2 { "Read" }
                ul { "aria-label": "Read",
                    for told in read.iter().cloned() {
                        Line { key: "{told.issue}", screen, told }
                    }
                }
            }
        }
    }
}

#[component]
fn Line(screen: Screen, told: Told) -> Element {
    let workspace = screen.workspace;
    let issue = told.issue;
    let is_here = use_memo(move || *screen.here.read() == Some(issue));
    let replica = workspace.replica.read();
    let row = replica.issue(issue);
    let title = row.map(|row| &row.title);
    let title = title.or_else(|| Some(&told.trashed()?.title)).cloned();
    let (Some(title), Some(key), Some(to)) = (
        title,
        replica.key_in_inbox(issue),
        workspace.route_in_inbox(issue),
    ) else {
        return rsx! {};
    };
    let status = row.and_then(|row| replica.names().status_of(row.status_id));
    let priority = row.map(|row| row.priority);
    let more = told.notifications.len().saturating_sub(SHOWN);
    rsx! {
        li {
            id: element(issue),
            class: if is_here() { "current" },
            "aria-current": is_here(),
            Link { to, onclick: move |_| screen.go(issue),
                div { class: "what",
                    if let Some(status) = status {
                        StatusIcon { category: status.category, color: status.color.clone() }
                    }
                    if let Some(priority) = priority.filter(|priority| *priority != Priority::None) {
                        PriorityIcon { priority }
                    }
                    span { class: "key", "{key}" }
                    strong { "{title}" }
                    if row.is_none() {
                        small { "(in trash)" }
                    }
                }
                for told in told.notifications.iter().take(SHOWN).cloned() {
                    Happened { key: "{told.id}", told }
                }
                if more > 0 {
                    p { class: "quiet", "+{more} more" }
                }
            }
            button {
                class: "quiet",
                tabindex: -1,
                title: shown("u"),
                onclick: move |_| screen.toggle_read(issue),
                if told.waits { "Mark as read" } else { "Mark as unread" }
            }
        }
    }
}

#[component]
fn Happened(told: NotificationRow) -> Element {
    let Workspace { replica, .. } = use_context();
    let replica = replica.read();
    let user = told
        .created_by_user_id
        .and_then(|user| replica.names().user_of(user));
    let actor = Actor {
        user: user.map(|user| user.username.clone()),
        agent: told.created_by_is_agent,
        client: told.created_by_client,
    };
    let asks = told.reason == NotificationReason::Mentioned;
    let did = told.reason.did(told.comment_id.is_some());
    rsx! {
        p { class: "happened",
            Who { actor }
            // Explicit spaces so screen readers and copy-paste separate words despite CSS flex gap.
            " "
            span { class: if asks { "asks" }, "{did}" }
            " "
            When { at: told.created_at }
            if let Some(text) = told.text {
                q { "{text}" }
            }
        }
    }
}
