use std::time::Duration;

use dioxus::prelude::*;
use futures_timer::Delay;
use jiff::{SignedDuration, Timestamp};
use topos_api::{Account, IssueId, SignOut};

use crate::browse::Browse;
use crate::create::CreateIssue;
use crate::details::Details;
use crate::fields;
use crate::icons::{Glyph, Icon};
use crate::inbox::Here;
use crate::keys::{self, BINDINGS, Binding, Command, Place, Press, command, shown};
use crate::palette::Palette;
use crate::picker::{Field, Picker};
use crate::places::leads_to;
use crate::platform;
use crate::route::Route;
use crate::session::Workspace;
use crate::ties::{ConfirmMerge, Tie, TieTo};

/// Timeout for the second key of a `g <key>` chord.
const PAIR: SignedDuration = SignedDuration::from_secs(2);

#[derive(Clone, Copy, PartialEq)]
pub struct Commands {
    workspace: Workspace,
    screen: Signal<Option<Screen>>,
    above: Signal<Option<Above>>,
    next: Signal<Option<Command>>,
    created: Signal<Option<String>>,
    from: Signal<Route>,
    began: Signal<Option<Timestamp>>,
    /// What had the focus before the first of the dialogs that are open.
    focused: Signal<Option<platform::Focused>>,
    pub browse: Signal<Browse>,
    here: Here,
    /// Refreshed every 30 s for relative timestamps (`When`).
    pub now: Signal<Timestamp>,
}

/// `run` returns false to leave the key to the browser.
#[derive(Clone, Copy, PartialEq)]
struct Screen {
    place: Place,
    run: Callback<Command, bool>,
    /// Of the open issue.
    details: Option<Details>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Above {
    Palette,
    Keys,
    NewIssue(Option<IssueId>),
    Value {
        field: Field,
        issue: IssueId,
        x: f64,
        y: f64,
    },
    Tie(IssueId, Tie),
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
    /// Call below the providers of `Browse` and `Here`.
    pub fn new(workspace: Workspace) -> Self {
        Self {
            workspace,
            screen: Signal::new(None),
            above: Signal::new(None),
            next: Signal::new(None),
            created: Signal::new(None),
            from: Signal::new(Route::first(workspace.slug.peek().clone())),
            began: Signal::new(None),
            focused: Signal::new(None),
            browse: consume_context(),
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
            Place::List => self.browse.peek().current(),
            Place::Inbox => {
                let here = (*self.here.0.peek())?;
                let told = replica.inbox();
                told.iter().any(|told| told.issue == here).then_some(here)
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
            return self.browse.peek().targets();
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

    pub fn show(mut self, above: Above) {
        // From a dialog this is `None`, and what came before that dialog stays.
        if let Some(focused) = platform::focused() {
            self.focused.set(Some(focused));
        }
        self.above.set(Some(above));
    }

    /// Anchors under the field button, falling back to Status when the field is
    /// hidden (for example, no milestones) or viewport center when scrolled away.
    pub fn ask(self, field: Field, issue: IssueId) {
        let corner = platform::corner(fields::id(field));
        let corner = corner.or_else(|| platform::corner(fields::id(Field::Status)));
        let (x, y) = corner.map_or_else(platform::middle, |(x, y)| (x, y + 4.0));
        self.show(Above::Value { field, issue, x, y });
    }

    pub fn close(mut self) {
        self.above.set(None);
    }

    /// Queues a command to run after the overlay closes so focus returns to the page first.
    pub fn run_below(mut self, command: Command) {
        self.next.set(Some(command));
    }

    pub fn created(mut self, key: String) {
        self.created.set(Some(key));
    }

    pub fn press(mut self, press: &Press) -> bool {
        let above = *self.above.peek();
        let began = self.began.take();
        let after_first = began.is_some_and(|at| Timestamp::now().duration_since(at) < PAIR);
        if above.is_none() && !after_first && keys::is_first(press) {
            self.began.set(Some(Timestamp::now()));
            return true;
        }
        let Some(command) = command(press, self.place(), after_first) else {
            return false;
        };
        match above {
            None => self.run(command),
            Some(Above::Palette) if command == Command::Palette => {
                self.close();
                true
            }
            // Swallow keys while an overlay is open, including before its dialog gains focus.
            Some(_) => true,
        }
    }

    pub fn run(self, command: Command) -> bool {
        match command {
            Command::Palette => self.show(Above::Palette),
            Command::Keys => self.show(Above::Keys),
            Command::NewIssue => self.show(Above::NewIssue(None)),
            Command::CopyBranch => self.copy_branch(),
            Command::SignOut => {
                let sign_out = SignOut {
                    everywhere: Some(false).into(),
                };
                let call = Account::sign_out(&sign_out);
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
            Command::Down | Command::Up
                if matches!(self.place(), Place::Project | Place::Other) =>
            {
                platform::step_line(command == Command::Down);
            }
            Command::Project if leads_to(command, self.workspace).is_none() => {
                self.workspace.say("No project assigned.".to_owned());
            }
            command => {
                if let Some(route) = leads_to(command, self.workspace) {
                    navigator().push(route);
                    return true;
                }
                let screen = *self.screen.peek();
                let done = screen.is_some_and(|screen| screen.run.call(command));
                if !done && command == Command::Undo {
                    self.workspace.undo();
                    return true;
                }
                return done;
            }
        }
        true
    }

    fn copy_branch(self) {
        let workspace = self.workspace;
        let branch = self.current().and_then(|issue| {
            let replica = workspace.replica.peek();
            let row = replica.issue(issue)?;
            Some(branch(&replica.key_of(row), &row.title))
        });
        if let Some(branch) = branch {
            spawn(async move {
                workspace.say(if platform::copy(&branch).await {
                    format!("Copied branch {branch}")
                } else {
                    "Could not copy to clipboard.".to_owned()
                });
            });
        }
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

#[component]
pub fn Overlay() -> Element {
    let commands: Commands = use_context();
    let workspace: Workspace = use_context();
    let mut now = commands.now;
    use_future(move || async move {
        loop {
            Delay::new(Duration::from_secs(30)).await;
            now.set(Timestamp::now());
        }
    });
    let (mut next, mut focused) = (commands.next, commands.focused);
    use_effect(move || {
        if commands.above.read().is_none() {
            // Before the command, which can move the focus or open another dialog.
            platform::give_back(focused.take());
            if let Some(command) = next.take() {
                commands.run(command);
            }
        }
    });
    let unread = use_memo(move || {
        let inbox = workspace.replica.read().inbox();
        inbox.iter().filter(|told| told.waits).count()
    });
    use_effect(move || platform::set_unread(unread()));
    let mut created = commands.created;
    let above = commands.above.read();
    rsx! {
        match *above {
            None => rsx! {},
            Some(Above::Palette) => rsx! {
                Palette {}
            },
            Some(Above::Keys) => rsx! {
                Keys {}
            },
            Some(Above::NewIssue(parent)) => rsx! {
                CreateIssue { parent }
            },
            Some(Above::Value { field, issue, x, y }) => rsx! {
                Picker {
                    field,
                    issues: vec![issue],
                    x,
                    y,
                    onpick: move |to| {
                        // Keep label picker open so multiple labels can be toggled in one pass.
                        if field != Field::Labels {
                            commands.close();
                        }
                        workspace.edit(&[issue], &to);
                    },
                    onclose: move |()| commands.close(),
                }
            },
            Some(Above::Tie(issue, tie)) => rsx! {
                TieTo { issue, tie }
            },
            Some(Above::Merge { issue, into }) => rsx! {
                ConfirmMerge { issue, into }
            },
        }
        if let Some(key) = created() {
            Created { issue: key, onclose: move |()| created.set(None) }
        }
    }
}

#[component]
fn Keys() -> Element {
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
        dialog {
            class: "sheet",
            "aria-label": "Keyboard shortcuts",
            onmounted: move |event| platform::show_modal(&event.data()),
            oncancel: move |_| commands.close(),
            onclick: move |_| commands.close(),
            div { onclick: move |event| event.stop_propagation(),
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
    let to = Route::IssuePage {
        workspace: workspace.slug(),
        issue: issue.clone(),
    };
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
