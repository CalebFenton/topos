use dioxus::prelude::*;
use topos_api::replica::{Address, Group, List, Listing, Replica};
use topos_api::{
    CommandTrigger, FieldViolation, Filter, IssueId, IssuePatch, IssueRow, Layout, Place,
    SearchResult, Sort,
};

use crate::board::Board;
use crate::chooser::At;
use crate::commands::{Commands, use_commands};
use crate::drag::Drag;
use crate::filter_box::FILTER;
use crate::filter_presets::FilterTerms;
use crate::issue_fields::Field;
use crate::keys::{self, Command};
use crate::list_cursor::ListCursor;
use crate::list_header::ListHeader;
use crate::platform;
use crate::preferences::{Preferences, Switch};
use crate::route::Route;
use crate::rows::Rows;
use crate::search::{Asked, use_asked};
use crate::session::Workspace;
use crate::text_matches;
use crate::views::{NameView, Naming};

#[derive(Clone, Copy, PartialEq)]
pub struct Screen {
    pub workspace: Workspace,
    pub cursor: Signal<ListCursor>,
    pub address: ReadSignal<Address>,
    /// The search for the words of the filter in more than the titles.
    pub asked: Asked,
    pub drag: Signal<Option<Drag>>,
    pub naming: Signal<Option<Naming>>,
}

pub fn element(issue: IssueId) -> String {
    format!("issue-{issue}")
}

/// Element ID of the button that shows `field` in the row of `issue`.
pub fn cell(issue: IssueId, field: Field) -> String {
    format!("{}-{}", element(issue), field.id())
}

fn bulk(field: Field) -> String {
    format!("selected-{}", field.id())
}

impl Screen {
    pub fn listing(self) -> Listing {
        let replica = self.workspace.replica.read();
        self.address.read().listing(replica.names())
    }

    pub fn show(self, listing: Listing) {
        navigator().push(self.route(listing));
    }

    pub fn route(self, listing: Listing) -> Route {
        Route::Issues {
            workspace: self.workspace.slug(),
            address: Address {
                view: self.address.peek().view,
                listing: Some(listing),
            },
        }
    }

    pub fn open(self, issue: IssueId) {
        let replica = self.workspace.replica.peek();
        if let Some(row) = replica.issue(issue) {
            navigator().push(self.route_to(row));
        }
    }

    /// Leads to the comment that the search matched, if it was one.
    pub fn route_to(self, row: &IssueRow) -> Route {
        let cursor = self.cursor.peek();
        let comment = cursor.hit(row.id).and_then(|one| one.comment);
        self.workspace.route_at(row, comment)
    }

    /// The matches to show below the rows of `own`, the filter of `listing`.
    fn found(self, replica: &Replica, listing: &Listing, own: &Filter) -> Vec<SearchResult> {
        let Some(query) = self.asked.query() else {
            return Vec::new();
        };
        let found = self.asked.last().unwrap_or_else(|| {
            // Back from an issue the rows are there before the answer, so the cursor finds its row.
            let cursor = self.cursor.peek();
            let is_same = self.asked.is_waiting() && cursor.list().listing == *listing;
            if is_same {
                cursor.found.clone()
            } else {
                Vec::new()
            }
        });
        let rest = query.filter.as_deref().unwrap_or_default();
        let rest = replica.filter(rest, platform::clock());
        rest.map_or_default(|rest| text_matches::beside(replica, &query, found, own, &rest))
    }

    pub fn put(
        mut self,
        issues: &[IssueId],
        current: IssueId,
        group: Option<&Group>,
        place: Option<Place<IssueId>>,
    ) {
        let mut patch = IssuePatch::default();
        let named = |issue: Option<IssueId>| Some(issue.map(|issue| issue.to_string().into()));
        match place {
            Some(Place::After(issue)) => patch.rank_after = named(issue).into(),
            Some(Place::Before(issue)) => patch.rank_before = named(issue).into(),
            None => {}
        }
        let mut with = issues.to_vec();
        if let Some(group) = group {
            let has = |issue: &IssueId| self.status_in(*issue, group).is_some();
            let (can, cannot) = issues.iter().partition::<Vec<_>, _>(|issue| has(issue));
            with = can;
            if !cannot.is_empty() {
                let count = counted(cannot.len());
                let name = &group.name;
                let text = format!("{count} in a team without status “{name}”.");
                self.workspace.say(text);
            }
            if with
                .iter()
                .any(|issue| self.status_in(*issue, group) == Some(false))
            {
                patch.status = Some(group.name.as_str().into()).into();
            }
        }
        if !with.is_empty() && patch != IssuePatch::default() {
            self.cursor.write().moved(&with, current);
            self.workspace.edit(&with, &patch);
        }
    }

    fn status_in(self, issue: IssueId, group: &Group) -> Option<bool> {
        let replica = self.workspace.replica.peek();
        let row = replica.issue(issue)?;
        let status = group.status_in(replica.names().team_of(row.team_id)?)?;
        Some(status.id == row.status_id)
    }

    fn nudge(self, down: bool) {
        let (to, issues) = {
            let cursor = self.cursor.peek();
            if cursor.list().listing.sort != Sort::Rank {
                let text = "Switch sort order to Manual to reorder issues.";
                return self.workspace.say(text.to_owned());
            }
            (cursor.nudge(down).zip(cursor.current()), cursor.targets())
        };
        if let Some((place, current)) = to {
            self.put(&issues, current, None, Some(place));
        }
    }

    fn push(self, forward: bool) {
        let beside = {
            let cursor = self.cursor.peek();
            let groups = &cursor.list().groups;
            let beside = if forward {
                cursor.pane().checked_add(1)
            } else {
                cursor.pane().checked_sub(1)
            };
            beside.and_then(|pane| groups.get(pane)).cloned()
        };
        let current = self.cursor.peek().current();
        if let (Some(group), Some(current)) = (beside, current) {
            let issues = self.cursor.peek().targets();
            self.put(&issues, current, Some(&group), None);
        }
    }

    fn switch_layout(self) {
        let listing = self.listing();
        let layout = match listing.layout {
            Layout::List => Layout::Board,
            Layout::Board => Layout::List,
        };
        self.show(Listing { layout, ..listing });
    }

    fn run(mut self, command: Command) -> bool {
        let board = self.cursor.peek().list().listing.layout == Layout::Board;
        let mut cursor = self.cursor;
        match command {
            Command::Down => cursor.write().step(1),
            Command::Up => cursor.write().step(-1),
            Command::ScreenDown => cursor.write().step_screen(true),
            Command::ScreenUp => cursor.write().step_screen(false),
            Command::First => cursor.write().jump(false),
            Command::Last => cursor.write().jump(true),
            Command::Left if board => cursor.write().step_across(false),
            Command::Right if board => cursor.write().step_across(true),
            Command::PushLeft if board => self.push(false),
            Command::PushRight if board => self.push(true),
            Command::Left | Command::Right | Command::PushLeft | Command::PushRight => {
                return false;
            }
            Command::NudgeUp => self.nudge(false),
            Command::NudgeDown => self.nudge(true),
            Command::ExtendDown => cursor.write().extend(1),
            Command::ExtendUp => cursor.write().extend(-1),
            Command::SelectAll => cursor.write().select_all(),
            Command::Select => {
                let current = cursor.peek().current();
                if let Some(issue) = current {
                    cursor.write().toggle(issue);
                }
            }
            Command::Dismiss => {
                self.drag.set(None);
                self.workspace.dismiss();
                cursor.write().select_none();
                // Return false so Escape also closes any open native popover.
                return false;
            }
            Command::Open => {
                let current = cursor.peek().current();
                if let Some(issue) = current {
                    self.open(issue);
                }
            }
            Command::Filter => platform::focus(FILTER),
            Command::SwitchLayout => self.switch_layout(),
            _ => return false,
        }
        true
    }
}

fn counted(issues: usize) -> String {
    match issues {
        1 => "1 issue is".to_owned(),
        n => format!("{n} issues are"),
    }
}

/// The search for the words of the filter. A board has a column for each status and none for these.
fn use_text_search(workspace: Workspace, address: ReadSignal<Address>) -> Asked {
    use_asked(move || {
        let replica = workspace.replica.read();
        let listing = address.read().listing(replica.names());
        if listing.layout == Layout::Board || !workspace.is_loaded() {
            return None;
        }
        let terms = FilterTerms::read(&replica, &listing.filter, platform::clock());
        text_matches::query(&terms?)
    })
}

/// Keeps `ListCursor` at what the address, the replica and the search say.
fn use_list(screen: &Screen, mut wrong: Signal<Vec<FieldViolation>>) {
    let preferences: Signal<Preferences> = use_context();
    let screen = *screen;
    let Screen {
        workspace, cursor, ..
    } = screen;
    use_effect(move || {
        let listing = screen.listing();
        let row_height = match listing.layout {
            Layout::Board => 88.0,
            Layout::List if preferences.read().is_on(Switch::TallRows) => 44.0,
            Layout::List => 34.0,
        };
        let replica = workspace.replica.read();
        // Suppress filter parse errors until `Names` has loaded.
        let loading = !workspace.is_loaded();
        let filter = match replica.filter(&listing.filter, platform::clock()) {
            _ if loading => Err(Vec::new()),
            filter => filter,
        };
        let empty = List {
            listing: listing.clone(),
            ..List::default()
        };
        let (mut list, found) = match &filter {
            Ok(filter) => (
                List::new(&replica, &listing, filter),
                screen.found(&replica, &listing, filter),
            ),
            Err(_) => (empty, Vec::new()),
        };
        text_matches::add(&mut list, &found);
        let errors = filter.err().unwrap_or_default();
        if *wrong.peek() != errors {
            wrong.set(errors);
        }
        let follow = preferences.peek().is_on(Switch::FollowIssue);
        let mut cursor = cursor;
        let mut cursor = cursor.write();
        cursor.set_row_height(row_height);
        cursor.found = found;
        cursor.show(list, follow);
    });
}

#[component]
pub fn IssueList(address: ReadSignal<Address>) -> Element {
    let workspace: Workspace = use_context();
    let cursor: Signal<ListCursor> = use_context();
    let commands: Commands = use_context();
    let wrong = use_signal(Vec::new);
    let screen = Screen {
        workspace,
        cursor,
        address,
        asked: use_text_search(workspace, address),
        drag: use_signal(|| None),
        naming: use_signal(|| None),
    };

    use_list(&screen, wrong);
    use_effect(move || {
        commands.comes_from(Route::Issues {
            workspace: workspace.slug(),
            address: address(),
        });
    });
    use_commands(keys::Place::List, move |command| screen.run(command));

    let layout = use_memo(move || cursor.read().list().listing.layout);
    rsx! {
        ListHeader { screen, wrong }
        // Hide list/board on parse error so it does not show an empty-state message.
        if wrong.read().is_empty() {
            match layout() {
                Layout::List => rsx! {
                    Rows { screen }
                },
                Layout::Board => rsx! {
                    Board { screen }
                },
            }
        }
        Selected { screen }
        if let Some(naming) = (screen.naming)() {
            NameView { screen, naming }
        }
    }
}

/// What can be set on several issues at once.
const SELECTED: [Field; 8] = [
    Field::Status,
    Field::Priority,
    Field::Assignee,
    Field::Labels,
    Field::Project,
    Field::Milestone,
    Field::Cycle,
    Field::Team,
];

#[component]
fn Selected(screen: Screen) -> Element {
    let commands: Commands = use_context();
    let mut cursor = screen.cursor;
    let count = use_memo(move || cursor.read().selected().len());
    if count() == 0 {
        return rsx! {};
    }
    rsx! {
        div { class: "selected", role: "toolbar", "aria-label": "Selected issues",
            strong { "{count} selected" }
            for field in SELECTED {
                button {
                    id: bulk(field),
                    title: field.hint(),
                    onclick: move |_| {
                        commands.ask_at(field, commands.targets(), At::below(&[&bulk(field)]));
                    },
                    if field == Field::Team { "Move" } else { {field.name()} }
                }
            }
            button { onclick: move |_| _ = commands.run(Command::Trash, CommandTrigger::Button), "Move to trash" }
            button { onclick: move |_| _ = cursor.write().select_none(), "Clear" }
        }
    }
}
