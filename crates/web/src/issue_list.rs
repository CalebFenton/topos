use dioxus::prelude::*;
use topos_api::filter::Clock;
use topos_api::replica::{Address, Group, List, Listing, Replica};
use topos_api::{
    Favorite, FieldViolation, Filter, IssueId, IssuePatch, IssueRow, Layout, Place, SearchResult,
    Sort,
};

use crate::board::Board;
use crate::browse::Browse;
use crate::drag::Drag;
use crate::fields;
use crate::filter_box::FILTER;
use crate::header::Header;
use crate::issue_page::copy;
use crate::keys::{self, Command};
use crate::options::{Preferences, Switch};
use crate::overlay::{Commands, use_commands};
use crate::picker::{Field, Picker};
use crate::platform;
use crate::route::Route;
use crate::rows::Rows;
use crate::search::{Asked, use_asked};
use crate::session::Workspace;
use crate::text_matches;
use crate::views::{NameView, Naming};

#[derive(Clone, Copy, PartialEq)]
pub struct Screen {
    pub workspace: Workspace,
    pub browse: Signal<Browse>,
    pub address: ReadSignal<Address>,
    /// The search for the words of the filter in more than the titles.
    pub asked: Asked,
    asking: Signal<Option<Asking>>,
    pub drag: Signal<Option<Drag>>,
    pub naming: Signal<Option<Naming>>,
}

#[derive(Clone, PartialEq)]
struct Asking {
    field: Field,
    issues: Vec<IssueId>,
    x: f64,
    y: f64,
}

pub fn element(issue: IssueId) -> String {
    format!("issue-{issue}")
}

/// Element ID of the button that shows `field` in the row of `issue`.
pub fn cell(issue: IssueId, field: Field) -> String {
    format!("{}-{}", element(issue), fields::id(field))
}

fn bulk(field: Field) -> String {
    format!("selected-{}", fields::id(field))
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

    /// Anchors below the cell of `field`, or below the status when the row does not show the field.
    pub fn ask(self, field: Field, row: Option<IssueId>) {
        let at = row.or(self.browse.peek().current());
        let corner = at.and_then(|issue| {
            let mut cells = [field, Field::Status].into_iter();
            cells.find_map(|field| platform::corner(&cell(issue, field)))
        });
        self.ask_at(field, row, corner);
    }

    fn ask_at(mut self, field: Field, row: Option<IssueId>, corner: Option<(f64, f64)>) {
        let issues = match row {
            Some(row) if !self.browse.peek().selected().contains(&row) => vec![row],
            _ => self.browse.peek().targets(),
        };
        let (x, y) = corner.unwrap_or_else(platform::middle);
        if !issues.is_empty() {
            let asking = Asking {
                field,
                issues,
                x,
                y,
            };
            self.asking.set(Some(asking));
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
        let browse = self.browse.peek();
        let comment = browse.hit(row.id).and_then(|one| one.comment);
        self.workspace.route_at(row, comment)
    }

    /// The matches to show below the rows of `own`, the filter of `listing`.
    fn found(self, replica: &Replica, listing: &Listing, own: &Filter) -> Vec<SearchResult> {
        let Some(query) = self.asked.query() else {
            return Vec::new();
        };
        let found = self.asked.last().unwrap_or_else(|| {
            // Back from an issue the rows are there before the answer, so the cursor finds its row.
            let browse = self.browse.peek();
            let is_same = self.asked.is_waiting() && browse.list().listing == *listing;
            if is_same {
                browse.found.clone()
            } else {
                Vec::new()
            }
        });
        let rest = query.filter.as_deref().unwrap_or_default();
        read_filter(replica, rest)
            .map_or_default(|rest| text_matches::beside(replica, &query, found, own, &rest))
    }

    fn change(mut self, issues: &[IssueId], change: &IssuePatch) {
        self.browse.write().changed(issues);
        self.workspace.edit(issues, change);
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
            self.browse.write().moved(&with, current);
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
            let browse = self.browse.peek();
            if browse.list().listing.sort != Sort::Rank {
                let text = "Switch sort order to Manual to reorder issues.";
                return self.workspace.say(text.to_owned());
            }
            (browse.nudge(down).zip(browse.current()), browse.targets())
        };
        if let Some((place, current)) = to {
            self.put(&issues, current, None, Some(place));
        }
    }

    fn trash(mut self) {
        let issues = self.browse.peek().targets();
        self.browse.write().changed(&issues);
        self.workspace.trash(&issues);
    }

    fn push(self, forward: bool) {
        let beside = {
            let browse = self.browse.peek();
            let groups = &browse.list().groups;
            let beside = if forward {
                browse.pane().checked_add(1)
            } else {
                browse.pane().checked_sub(1)
            };
            beside.and_then(|pane| groups.get(pane)).cloned()
        };
        let current = self.browse.peek().current();
        if let (Some(group), Some(current)) = (beside, current) {
            let issues = self.browse.peek().targets();
            self.put(&issues, current, Some(&group), None);
        }
    }

    fn undo(mut self) {
        let back = self.workspace.undo();
        match back[..] {
            [] => {}
            [issue] => self.browse.write().moved(&back, issue),
            _ => self.browse.write().changed(&back),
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
        // Swallow keys while a picker is open, including before its dialog gains focus.
        if self.asking.peek().is_some() {
            return true;
        }
        let board = self.browse.peek().list().listing.layout == Layout::Board;
        let mut browse = self.browse;
        if let Some(field) = command.field() {
            self.ask(field, None);
            return true;
        }
        match command {
            Command::Down => browse.write().step(1),
            Command::Up => browse.write().step(-1),
            Command::ScreenDown => browse.write().step_screen(true),
            Command::ScreenUp => browse.write().step_screen(false),
            Command::First => browse.write().jump(false),
            Command::Last => browse.write().jump(true),
            Command::Left if board => browse.write().step_across(false),
            Command::Right if board => browse.write().step_across(true),
            Command::PushLeft if board => self.push(false),
            Command::PushRight if board => self.push(true),
            Command::Left | Command::Right | Command::PushLeft | Command::PushRight => {
                return false;
            }
            Command::NudgeUp => self.nudge(false),
            Command::NudgeDown => self.nudge(true),
            Command::Trash => self.trash(),
            Command::ExtendDown => browse.write().extend(1),
            Command::ExtendUp => browse.write().extend(-1),
            Command::SelectAll => browse.write().select_all(),
            Command::Select => {
                let current = browse.peek().current();
                if let Some(issue) = current {
                    browse.write().toggle(issue);
                }
            }
            Command::Dismiss => {
                self.drag.set(None);
                self.workspace.dismiss();
                browse.write().select_none();
                // Return false so Escape also closes any open native popover.
                return false;
            }
            Command::Open => {
                let current = browse.peek().current();
                if let Some(issue) = current {
                    self.open(issue);
                }
            }
            Command::CopyKey | Command::CopyLink => {
                if let Some(issue) = browse.peek().current() {
                    copy(self.workspace, issue, command == Command::CopyLink);
                }
            }
            Command::AssignToMe => {
                let issues = browse.peek().targets();
                browse.write().changed(&issues);
                self.workspace.assign_to_me(&issues);
            }
            Command::Undo => self.undo(),
            Command::Filter => platform::focus(FILTER),
            Command::SwitchLayout => self.switch_layout(),
            Command::Favorite => {
                let current = browse.peek().current();
                if let Some(issue) = current {
                    self.workspace.toggle_favorite(Favorite::issue(issue));
                }
            }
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

pub fn read_filter(replica: &Replica, text: &str) -> Result<Filter, Vec<FieldViolation>> {
    let clock = Clock {
        today: platform::today(),
        day_start: &platform::day_start,
    };
    replica.filter(text, clock)
}

/// The search for the words of the filter. A board has a column for each status and none for these.
fn use_text_search(workspace: Workspace, address: ReadSignal<Address>) -> Asked {
    use_asked(move || {
        let replica = workspace.replica.read();
        let listing = address.read().listing(replica.names());
        if listing.layout == Layout::Board || !workspace.is_loaded() {
            return None;
        }
        text_matches::query(&listing.filter, |text| read_filter(&replica, text).ok())
    })
}

/// Keeps `Browse` at what the address, the replica and the search say.
fn use_list(screen: &Screen, mut wrong: Signal<Vec<FieldViolation>>) {
    let preferences: Signal<Preferences> = use_context();
    let screen = *screen;
    let Screen {
        workspace, browse, ..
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
        let filter = match read_filter(&replica, &listing.filter) {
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
        let mut browse = browse;
        let mut browse = browse.write();
        browse.set_row_height(row_height);
        browse.found = found;
        browse.show(list, follow);
    });
}

#[component]
pub fn IssueList(address: ReadSignal<Address>) -> Element {
    let workspace: Workspace = use_context();
    let browse: Signal<Browse> = use_context();
    let commands: Commands = use_context();
    let mut asking = use_signal(|| None);
    let wrong = use_signal(Vec::new);
    let screen = Screen {
        workspace,
        browse,
        address,
        asked: use_text_search(workspace, address),
        asking,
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

    let layout = use_memo(move || browse.read().list().listing.layout);
    rsx! {
        Header { screen, wrong }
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
        if let Some(Asking { field, issues, x, y }) = asking() {
            Picker {
                field,
                issues: issues.clone(),
                x,
                y,
                onpick: move |to| {
                    // Keep label picker open so multiple labels can be toggled in one pass.
                    if field != Field::Labels {
                        asking.set(None);
                    }
                    screen.change(&issues, &to);
                },
                onclose: move |()| asking.set(None),
            }
        }
    }
}

#[component]
fn Selected(screen: Screen) -> Element {
    let mut browse = screen.browse;
    let count = use_memo(move || browse.read().selected().len());
    if count() == 0 {
        return rsx! {};
    }
    rsx! {
        div { class: "selected", role: "toolbar", "aria-label": "Selected issues",
            strong { "{count} selected" }
            for (field, name) in [
                (Field::Status, "Status"),
                (Field::Priority, "Priority"),
                (Field::Assignee, "Assignee"),
                (Field::Labels, "Labels"),
                (Field::Project, "Project"),
                (Field::Milestone, "Milestone"),
                (Field::Cycle, "Cycle"),
                (Field::Team, "Move"),
            ]
            {
                button {
                    id: bulk(field),
                    title: field.hint(),
                    onclick: move |_| screen.ask_at(field, None, platform::corner(&bulk(field))),
                    "{name}"
                }
            }
            button { onclick: move |_| screen.trash(), "Move to trash" }
            button { onclick: move |_| _ = browse.write().select_none(), "Clear" }
        }
    }
}
