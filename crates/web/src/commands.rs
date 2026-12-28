//! What a command does, from whichever key, button or menu it comes.

use dioxus::prelude::*;
use jiff::{SignedDuration, Timestamp};
use topos_api::{Account, ClientEventKind, CommandTrigger, Favorite, IssueId, IssuePatch, SignOut};

use crate::chooser::At;
use crate::icons::{Glyph, Icon};
use crate::inbox::{self, InboxCursor};
use crate::issue_details::Details;
use crate::issue_fields::Field;
use crate::issue_list::cell;
use crate::keys::{self, Command, Place, Press, command, shown};
use crate::list_cursor::ListCursor;
use crate::navigation::leads_to;
use crate::platform;
use crate::relations::RelationKind;
use crate::route::Route;
use crate::session::Workspace;
use crate::telemetry;

/// Timeout for the second key of a `g <key>` chord.
const PAIR: SignedDuration = SignedDuration::from_secs(2);

#[derive(Clone, Copy, PartialEq)]
pub struct Commands {
    workspace: Workspace,
    screen: Signal<Option<Screen>>,
    /// The dialog that is open.
    pub open: Signal<Option<OpenDialog>>,
    next: Signal<Option<Command>>,
    pub created: Signal<Option<String>>,
    from: Signal<Route>,
    began: Signal<Option<Timestamp>>,
    pub cursor: Signal<ListCursor>,
    here: InboxCursor,
    /// Refreshed every 30 s for relative timestamps (`When`).
    pub now: Signal<Timestamp>,
}

/// `run` does what only this screen can do, and returns false for the rest.
#[derive(Clone, Copy, PartialEq)]
struct Screen {
    place: Place,
    run: Callback<Command, bool>,
    /// Of the open issue.
    details: Option<Details>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum OpenDialog {
    Palette,
    Keys,
    NewIssue(Option<IssueId>),
    Field {
        field: Field,
        issues: Vec<IssueId>,
        at: At,
    },
    Relate(IssueId, RelationKind),
    Merge {
        issue: IssueId,
        into: IssueId,
    },
}

pub fn use_commands(place: Place, run: impl FnMut(Command) -> bool + 'static) {
    let mut commands: Commands = use_context();
    let run = use_callback(run);
    use_hook(|| {
        let details = try_consume_context();
        commands.screen.set(Some(Screen {
            place,
            run,
            details,
        }));
    });
}

/// The longest branch name to copy; a title is cut after a whole word.
const BRANCH: usize = 60;

/// `ENG-12` and its title as `eng-12-fix-the-login`.
fn branch(key: &str, title: &str) -> String {
    let mut branch = key.to_lowercase();
    let title = title.to_lowercase();
    let words = title.split(|c: char| !c.is_ascii_alphanumeric());
    for word in words.filter(|word| !word.is_empty()) {
        if branch.len() + 1 + word.len() > BRANCH {
            break;
        }
        branch.push('-');
        branch.push_str(word);
    }
    branch
}

impl Commands {
    /// Call below the providers of `ListCursor` and `InboxCursor`.
    pub fn new(workspace: Workspace) -> Self {
        Self {
            workspace,
            screen: Signal::new(None),
            open: Signal::new(None),
            next: Signal::new(None),
            created: Signal::new(None),
            from: Signal::new(Route::first(workspace.slug.peek().clone())),
            began: Signal::new(None),
            cursor: consume_context(),
            here: consume_context(),
            now: Signal::new(Timestamp::now()),
        }
    }

    pub fn place(self) -> Place {
        self.screen
            .peek()
            .map_or(Place::Other, |screen| screen.place)
    }

    /// Details of the open issue, loaded or not.
    pub fn details(self) -> Option<Details> {
        self.screen.peek().and_then(|screen| screen.details)
    }

    /// The issue that a command without a selection acts on.
    pub fn current(self) -> Option<IssueId> {
        let replica = self.workspace.replica.peek();
        let issue = match self.place() {
            Place::List => self.cursor.peek().current(),
            Place::Inbox => {
                let here = (*self.here.0.peek())?;
                let inbox = replica.inbox();
                inbox.iter().any(|item| item.issue == here).then_some(here)
            }
            Place::Issue => match router().current() {
                Route::IssuePage { issue, .. } => {
                    replica.issue_by_key(&issue.into()).map(|row| row.id)
                }
                _ => None,
            },
            Place::Project | Place::Other => None,
        };
        // The inbox shows trashed issues too, and no command changes those.
        issue.filter(|issue| replica.issue(*issue).is_some())
    }

    /// The selected issues, or else the current one.
    pub fn targets(self) -> Vec<IssueId> {
        if self.place() == Place::List {
            return self.cursor.peek().targets();
        }
        self.current().into_iter().collect()
    }

    pub fn comes_from(mut self, list: Route) {
        self.from.set(list);
    }

    pub fn list(self) -> Route {
        self.from.read().clone()
    }

    pub fn is_from_inbox(self) -> bool {
        matches!(*self.from.read(), Route::Inbox { .. })
    }

    pub fn show(mut self, dialog: OpenDialog) {
        self.open.set(Some(dialog));
    }

    /// Opens the picker of `field` for `issue`, or for the selected issues when it is one of them
    /// or when none is given. It stands below the place that shows the field.
    pub fn ask(self, field: Field, issue: Option<IssueId>) {
        let issues = match issue {
            Some(issue) if !self.targets().contains(&issue) => vec![issue],
            _ => self.targets(),
        };
        // A selection of all issues needs no current one.
        let shown = issue.or_else(|| self.current());
        if let Some(issue) = shown.or_else(|| issues.first().copied()) {
            let ids = [
                field.id().to_owned(),
                cell(issue, field),
                // Not every page and row shows every field.
                Field::Status.id().to_owned(),
                cell(issue, Field::Status),
                inbox::element(issue),
            ];
            self.ask_at(
                field,
                issues,
                At::below(&ids.each_ref().map(String::as_str)),
            );
        }
    }

    pub fn ask_at(self, field: Field, issues: Vec<IssueId>, at: At) {
        if !issues.is_empty() {
            self.show(OpenDialog::Field { field, issues, at });
        }
    }

    pub fn close(mut self) {
        self.open.set(None);
    }

    /// Queues a command to run after the dialog closes so focus returns to the page first.
    pub fn run_below(mut self, command: Command) {
        self.next.set(Some(command));
    }

    pub fn take_next(mut self) -> Option<Command> {
        self.next.take()
    }

    pub fn created(mut self, key: String) {
        self.created.set(Some(key));
    }

    pub fn press(mut self, press: &Press) -> bool {
        let open = self.open.peek().clone();
        let is_covered = open.is_some() || platform::has_open_dialog();
        let began = self.began.take();
        let after_first = began.is_some_and(|at| Timestamp::now().duration_since(at) < PAIR);
        if !is_covered && !after_first && keys::is_first(press) {
            self.began.set(Some(Timestamp::now()));
            return true;
        }
        let Some(command) = command(press, self.place(), after_first) else {
            return false;
        };
        match open {
            None if !is_covered => self.run(command, CommandTrigger::Key),
            Some(OpenDialog::Palette) if command == Command::Palette => {
                self.close();
                true
            }
            // Swallow keys while a dialog is open, including before it gains focus.
            Some(_) => true,
            // The browser closes a dialog of the page itself.
            None => press.key != Key::Escape,
        }
    }

    /// Returns false to leave the key to the browser.
    pub fn run(self, command: Command, trigger: CommandTrigger) -> bool {
        let acted = self.act(command);
        if !command.is_movement() {
            telemetry::record(ClientEventKind::Command {
                command: format!("{command:?}"),
                trigger,
                acted,
            });
        }
        acted
    }

    fn act(self, command: Command) -> bool {
        if let Some(route) = leads_to(command, self.workspace) {
            navigator().push(route);
            return true;
        }
        let screen = *self.screen.peek();
        if screen.is_some_and(|screen| screen.run.call(command)) {
            return true;
        }
        if let Some(field) = command.field() {
            self.ask(field, None);
            return true;
        }
        self.run_on_page(command) || self.run_on_issues(command)
    }

    /// Commands that need no issue.
    fn run_on_page(self, command: Command) -> bool {
        match command {
            Command::Palette => self.show(OpenDialog::Palette),
            Command::Keys => self.show(OpenDialog::Keys),
            Command::NewIssue => self.show(OpenDialog::NewIssue(None)),
            Command::Undo => self.undo(),
            Command::SignOut => {
                let call = Account::sign_out(&SignOut::default());
                self.workspace
                    .change_then(None, call, |()| platform::open("/"));
            }
            Command::Leave if self.workspace.replica.peek().refusals().is_empty() => {
                navigator().push(if self.place() == Place::Project {
                    let workspace = self.workspace.slug();
                    Route::Projects { workspace }
                } else {
                    self.list()
                });
            }
            Command::Leave => {
                let mut replica = self.workspace.replica;
                replica.write().dismiss_refusals();
            }
            Command::Down | Command::Up => platform::step_line(command == Command::Down),
            Command::Project => self.workspace.say("No project assigned.".to_owned()),
            _ => return false,
        }
        true
    }

    fn run_on_issues(self, command: Command) -> bool {
        match command {
            Command::Trash => {
                let issues = self.targets();
                self.will_change(&issues);
                self.workspace.trash(&issues);
                if self.place() == Place::Issue {
                    navigator().push(self.list());
                }
                return true;
            }
            Command::AssignToMe => {
                let me = IssuePatch {
                    assignee: Some(Some("me".into())).into(),
                    ..IssuePatch::default()
                };
                self.edit(&self.targets(), &me);
                return true;
            }
            _ => {}
        }
        let Some(issue) = self.current() else {
            return false;
        };
        match command {
            Command::Favorite => self.workspace.toggle_favorite(Favorite::issue(issue)),
            Command::CopyKey | Command::CopyLink | Command::CopyBranch => self.copy(command, issue),
            _ => return false,
        }
        true
    }

    /// Edits issues of this screen. A list keeps its cursor in place when one of them leaves it.
    pub fn edit(self, issues: &[IssueId], patch: &IssuePatch) {
        self.will_change(issues);
        self.workspace.edit(issues, patch);
    }

    fn will_change(mut self, issues: &[IssueId]) {
        if self.place() == Place::List {
            self.cursor.write().changed(issues);
        }
    }

    fn undo(mut self) {
        let back = self.workspace.undo();
        if self.place() == Place::List {
            match back[..] {
                [] => {}
                [issue] => self.cursor.write().moved(&back, issue),
                _ => self.cursor.write().changed(&back),
            }
        }
    }

    fn copy(self, command: Command, issue: IssueId) {
        let workspace = self.workspace;
        let (text, copied) = {
            let replica = workspace.replica.peek();
            let Some(row) = replica.issue(issue) else {
                return;
            };
            let key = replica.key_of(row);
            match command {
                Command::CopyLink => {
                    let address = format!("{}{}", platform::server(), workspace.route(row));
                    (address, format!("Copied link to {key}"))
                }
                Command::CopyBranch => {
                    let branch = branch(&key, &row.title);
                    (branch.clone(), format!("Copied branch {branch}"))
                }
                _ => (key.clone(), format!("Copied {key}")),
            }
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

/// The way back from the page of one thing to the list that it is in.
#[component]
pub fn Back(to: Route, name: &'static str) -> Element {
    rsx! {
        Link { class: "back", to, title: "Back to {name} ({shown(\"Escape\")})",
            Icon { glyph: Glyph::Back }
            "{name}"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_branch_has_the_key_and_whole_words_of_the_title() {
        let name = branch("ENG-12", "Fix: the “login” page (again)!");
        assert_eq!(name, "eng-12-fix-the-login-page-again");
        assert_eq!(branch("ENG-12", "Вход"), "eng-12");
        let long = branch("ENG-12", &"word ".repeat(40));
        assert!(long.len() <= BRANCH && long.ends_with("-word"), "{long}");
    }
}
