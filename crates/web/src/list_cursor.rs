//! List and board cursor, selection, and viewport state. Kept free of `dioxus`
//! so behavior is tested without a browser.

mod drop_slot;

use std::cell::Cell;
use std::collections::BTreeSet;
use std::ops::Range;

use topos_api::replica::{Group, List, Row};
use topos_api::{IssueId, Layout, SearchResult};

use crate::text_matches;

/// Overscan rows rendered beyond each viewport edge for fast scrolling.
const BEYOND: usize = 12;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ListCursor {
    list: List,
    /// What the last group of `list` shows, if that is the one of `text_matches`.
    pub found: Vec<SearchResult>,
    /// Cursor tracked by ID, not index, so remote row shifts do not retarget it.
    current: Option<IssueId>,
    /// Row index of `current`, or its last index after leaving the list so navigation resumes there.
    place: usize,
    pane: usize,
    selected: BTreeSet<IssueId>,
    changed: Changed,
    pub row_height: f64,
    height: f64,
    panes: Vec<Pane>,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Pane {
    rows: Range<usize>,
    /// `Cell` lets `scrolled` record every pixel without mutating the signal.
    top: Cell<f64>,
    /// Pending programmatic `scrollTop` for the DOM; `Cell` lets `take_scroll`
    /// consume it without mutating the signal.
    scroll_to: Cell<Option<f64>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Changed {
    issues: Vec<IssueId>,
    /// Overrides the follow preference so manual moves and undo stay in view.
    follow: bool,
}

impl ListCursor {
    pub const fn list(&self) -> &List {
        &self.list
    }

    /// Where the rows end that the filter matches by itself.
    fn own(&self) -> usize {
        let last = self.list.groups.last();
        let found = last.filter(|group| text_matches::is(group));
        found.map_or(self.list.rows.len(), |group| group.start)
    }

    /// How many issues the filter matches by itself.
    pub fn count(&self) -> usize {
        self.list.issues() - self.found.len()
    }

    /// The search result behind a row that the filter does not match by itself.
    pub fn hit(&self, issue: IssueId) -> Option<&SearchResult> {
        self.found.iter().find(|one| one.id == issue)
    }

    pub const fn current(&self) -> Option<IssueId> {
        self.current
    }

    pub const fn pane(&self) -> usize {
        self.pane
    }

    pub const fn selected(&self) -> &BTreeSet<IssueId> {
        &self.selected
    }

    pub fn targets(&self) -> Vec<IssueId> {
        if self.selected.is_empty() {
            return self.current.into_iter().collect();
        }
        let all = issues(&self.list.rows);
        all.filter(|issue| self.selected.contains(issue)).collect()
    }

    pub fn window(&self, pane: usize) -> Range<usize> {
        let Some(Pane { rows, top, .. }) = self.panes.get(pane) else {
            return 0..0;
        };
        let top = top.get();
        let first = self.rows_in(top).saturating_sub(BEYOND);
        let end = self.rows_in(top + self.height) + 1 + BEYOND;
        rows.start + first..rows.end.min(rows.start + end)
    }

    pub fn group_above(&self) -> Option<&Group> {
        let first = self.rows_in(self.panes.first()?.top.get());
        matches!(self.list.rows.get(first)?, Row::Issue(_)).then_some(())?;
        let mut groups = self.list.groups.iter();
        groups.rfind(|group| group.count > 0 && group.start < first)
    }

    #[expect(clippy::cast_precision_loss, reason = "rows are far fewer than 2^52")]
    pub fn height_of(&self, rows: usize) -> f64 {
        rows as f64 * self.row_height
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "rows are far fewer than 2^32"
    )]
    #[expect(clippy::cast_sign_loss, reason = "`max` keeps it positive")]
    fn rows_in(&self, height: f64) -> usize {
        (height / self.row_height).max(0.0) as usize
    }

    pub fn take_scroll(&self, pane: usize) -> Option<f64> {
        self.panes.get(pane)?.scroll_to.take()
    }

    /// Re-queues `top` after a pane remounts with DOM `scrollTop` reset to 0.
    pub fn resume(&self, pane: usize) {
        if let Some(pane) = self.panes.get(pane) {
            pane.scroll_to.set(Some(pane.top.get()));
        }
    }

    /// Returns true when the scroll changes what is drawn.
    pub fn scrolled(&self, number: usize, top: f64) -> bool {
        let Some(pane) = self.panes.get(number) else {
            return false;
        };
        let drawn = || (self.window(number), self.group_above());
        let before = drawn();
        pane.top.set(top);
        before != drawn()
    }

    pub fn resized(&mut self, height: f64) {
        self.height = height;
    }

    pub fn set_row_height(&mut self, height: f64) {
        let before = std::mem::replace(&mut self.row_height, height);
        if before > 0.0 {
            for pane in 0..self.panes.len() {
                self.scroll(pane, self.panes[pane].top.get() / before * height);
            }
        }
    }

    pub fn go_to(&mut self, issue: IssueId) {
        if let Some(place) = self.list.place(issue) {
            self.stand(place, issue);
        }
    }

    fn stand(&mut self, place: usize, issue: IssueId) {
        self.current = Some(issue);
        self.place = place;
        let pane = self.panes.iter().position(|p| p.rows.contains(&place));
        self.pane = pane.unwrap_or(self.pane);
    }

    pub fn step(&mut self, by: isize) {
        let forward = by > 0;
        // Without a current row, `place` already points at the row that replaced it.
        let (mut before, mut after) = (self.place, self.place + 1);
        if self.current.is_none() {
            after = self.place;
        }
        for _ in 0..by.unsigned_abs() {
            let Some((place, issue)) = self.issue_near(before, after, forward) else {
                break;
            };
            self.stand(place, issue);
            (before, after) = (place, place + 1);
        }
        self.reveal();
    }

    pub fn step_screen(&mut self, forward: bool) {
        let rows = self.rows_in(self.height).saturating_sub(1).max(1);
        let rows = isize::try_from(rows).unwrap_or(1);
        self.step(if forward { rows } else { -rows });
    }

    pub fn jump(&mut self, to_end: bool) {
        self.current = None;
        let rows = self.rows();
        self.place = if to_end { rows.end } else { rows.start };
        self.step(if to_end { -1 } else { 1 });
    }

    pub fn step_across(&mut self, forward: bool) {
        let filled = |pane: &usize| !self.panes[*pane].rows.is_empty();
        let next = if forward {
            (self.pane + 1..self.panes.len()).find(filled)
        } else {
            (0..self.pane.min(self.panes.len())).rev().find(filled)
        };
        let Some(next) = next else { return };
        let (from, to) = (&self.panes[self.pane], &self.panes[next]);
        let height = self.height_of(self.place.saturating_sub(from.rows.start)) - from.top.get();
        let half = self.row_height / 2.0;
        let place = to.rows.start + self.rows_in(to.top.get() + height.max(0.0) + half);
        let place = place.min(to.rows.end - 1);
        if let Row::Issue(issue) = self.list.rows[place] {
            self.stand(place, issue);
            self.reveal();
        }
    }

    fn rows(&self) -> Range<usize> {
        self.panes
            .get(self.pane)
            .map_or(0..0, |pane| pane.rows.clone())
    }

    fn issue_near(&self, before: usize, after: usize, forward: bool) -> Option<(usize, IssueId)> {
        let rows = self.rows();
        let issue = |place: usize| match self.list.rows[place] {
            Row::Issue(id) => Some((place, id)),
            Row::Heading(_) => None,
        };
        if forward {
            (after.max(rows.start)..rows.end).find_map(issue)
        } else {
            (rows.start..before.min(rows.end)).rev().find_map(issue)
        }
    }

    fn reveal(&mut self) {
        let Some(pane) = self.panes.get(self.pane) else {
            return;
        };
        let row = self.height_of(self.place.saturating_sub(pane.rows.start));
        let highest = row - self.row_height;
        let lowest = row + 2.0 * self.row_height - self.height;
        if pane.top.get() > highest {
            self.scroll(self.pane, highest);
        } else if pane.top.get() < lowest {
            self.scroll(self.pane, lowest);
        }
    }

    fn scroll(&mut self, pane: usize, top: f64) {
        let end = self.height_of(self.panes[pane].rows.len()) - self.height;
        let top = top.min(end).max(0.0);
        let pane = &self.panes[pane];
        if (top - pane.top.get()).abs() > 0.5 {
            pane.top.set(top);
            pane.scroll_to.set(Some(top));
        }
    }

    pub fn toggle(&mut self, issue: IssueId) {
        if !self.selected.remove(&issue) {
            self.selected.insert(issue);
        }
    }

    pub fn extend(&mut self, by: isize) {
        let from = self.current;
        self.step(by);
        let (Some(from), Some(to)) = (from, self.current) else {
            return;
        };
        if from != to && self.selected.contains(&to) {
            self.selected.remove(&from);
        } else {
            self.selected.extend([from, to]);
        }
    }

    pub fn extend_to(&mut self, issue: IssueId) {
        let Some(to) = self.list.place(issue) else {
            return;
        };
        let from = self.current.map_or(to, |_| self.place);
        let rows = &self.list.rows[from.min(to)..=from.max(to)];
        self.selected.extend(issues(rows));
        self.stand(to, issue);
    }

    /// Leaves out what the filter does not match by itself: a change of all must not reach further.
    pub fn select_all(&mut self) {
        self.selected = issues(&self.list.rows[..self.own()]).collect();
    }

    pub fn select_none(&mut self) -> bool {
        !std::mem::take(&mut self.selected).is_empty()
    }

    pub fn changed(&mut self, issues: &[IssueId]) {
        self.changed.issues.extend(issues);
    }

    pub fn moved(&mut self, issues: &[IssueId], current: IssueId) {
        self.changed(issues);
        self.changed.follow = true;
        self.current = Some(current);
    }

    pub fn open(&mut self, list: List) {
        let panes = list.panes().into_iter();
        self.panes = panes
            .map(|rows| Pane {
                rows,
                top: Cell::new(0.0),
                scroll_to: Cell::new(Some(0.0)),
            })
            .collect();
        self.list = list;
        self.changed = Changed::default();
        self.drop_gone();
        let current = self.current.take();
        (self.place, self.pane) = (0, 0);
        if let Some(current) = current {
            self.go_to(current);
            if self.current.is_some() {
                self.reveal();
            }
        }
        if self.current.is_none() {
            let first = self.panes.iter().position(|pane| !pane.rows.is_empty());
            self.pane = first.unwrap_or(0);
            self.place = self.rows().start;
        }
    }

    /// Clears `current` instead of selecting a neighbor when a remote change
    /// removes it, so the next keypress cannot hit an unintended issue.
    pub fn show(&mut self, list: List, follow: bool) {
        if list.listing != self.list.listing {
            return self.open(list);
        }
        let panes = self.carry(&list);
        let pane = self.pane_in(&list, self.pane);
        let after = pane.and_then(|pane| self.next_in(&list, &panes[pane].0.rows));
        let (panes, tops): (Vec<_>, Vec<_>) = panes.into_iter().unzip();
        self.list = list;
        self.panes = panes;
        for (pane, top) in tops.into_iter().enumerate() {
            self.scroll(pane, top);
        }
        self.pane = pane.unwrap_or(0);
        self.drop_gone();
        let own = std::mem::take(&mut self.changed);
        let rows = self.rows();
        let near = self.place.clamp(rows.start, rows.end);
        self.place = after.map_or(near, |(place, _)| place);
        let Some(current) = self.current else {
            return;
        };
        let now = self.list.place(current);
        let still = now
            .is_some_and(|now| rows.contains(&now) && self.issue_near(now, now + 1, true) == after);
        if !own.issues.contains(&current) || still {
            match now {
                Some(now) => self.stand(now, current),
                None => self.current = None,
            }
        } else if let Some(now) = now.filter(|_| follow || own.follow) {
            self.stand(now, current);
            self.reveal();
        } else {
            let next = after.or_else(|| self.issue_near(rows.end, rows.end, false));
            self.current = next.map(|(_, issue)| issue);
            self.place = next.map_or(rows.end, |(place, _)| place);
        }
    }

    fn carry(&self, list: &List) -> Vec<(Pane, f64)> {
        let panes = list.panes().into_iter().enumerate();
        panes
            .map(|(number, rows)| {
                let mut before = (0..self.panes.len()).zip(&self.panes);
                let old = before.find(|(old, _)| self.pane_in(list, *old) == Some(number));
                let Some((_, old)) = old else {
                    return (
                        Pane {
                            rows,
                            ..Pane::default()
                        },
                        0.0,
                    );
                };
                let first = self.rows_in(old.top.get());
                let now = first.saturating_add_signed(self.shift(old, list, &rows));
                let top = old.top.get() + self.height_of(now) - self.height_of(first);
                let old = Pane {
                    rows,
                    ..old.clone()
                };
                (old, top)
            })
            .collect()
    }

    fn pane_in(&self, list: &List, pane: usize) -> Option<usize> {
        if list.listing.layout == Layout::List {
            return Some(0);
        }
        let group = self.list.groups.get(pane)?;
        list.groups.iter().position(|other| other.is(group))
    }

    fn next_in(&self, list: &List, rows: &Range<usize>) -> Option<(usize, IssueId)> {
        let from = self.place + usize::from(self.current.is_some());
        let after = self.list.rows.get(from..self.rows().end)?;
        issues(after)
            .filter(|issue| !self.changed.issues.contains(issue))
            .find_map(|issue| Some((place_in(list, rows, issue)?, issue)))
    }

    /// Median shift of the first five visible rows (ignores single-row jumps);
    /// stays pinned at 0 when scrolled to top so new top issues appear.
    fn shift(&self, old: &Pane, list: &List, rows: &Range<usize>) -> isize {
        if old.top.get() <= 0.0 {
            return 0;
        }
        let first = old.rows.start + self.rows_in(old.top.get());
        let seen = (first..old.rows.end).take(5);
        let mut shifts: Vec<isize> = seen
            .filter_map(|place| {
                let Row::Issue(issue) = self.list.rows[place] else {
                    return None;
                };
                let now = place_in(list, rows, issue)? - rows.start;
                Some(now.cast_signed() - (place - old.rows.start).cast_signed())
            })
            .collect();
        shifts.sort_unstable();
        shifts.get(shifts.len() / 2).copied().unwrap_or(0)
    }

    fn drop_gone(&mut self) {
        if !self.selected.is_empty() {
            let there: BTreeSet<_> = issues(&self.list.rows).collect();
            self.selected.retain(|issue| there.contains(issue));
        }
    }
}

fn issues(rows: &[Row]) -> impl Iterator<Item = IssueId> {
    rows.iter().filter_map(|row| match row {
        Row::Issue(issue) => Some(*issue),
        Row::Heading(_) => None,
    })
}

fn place_in(list: &List, rows: &Range<usize>, issue: IssueId) -> Option<usize> {
    let mut part = list.rows[rows.clone()].iter();
    let place = part.position(|row| *row == Row::Issue(issue))?;
    Some(rows.start + place)
}

#[cfg(test)]
mod tests;
