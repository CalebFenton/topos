use std::ops::Range;

use topos_api::replica::Row;
use topos_api::{IssueId, Layout, Place};

use super::{ListCursor, issues};

impl ListCursor {
    pub fn pane_of(&self, issue: IssueId) -> Option<usize> {
        let place = self.list.place(issue)?;
        self.panes
            .iter()
            .position(|pane| pane.rows.contains(&place))
    }

    pub fn row_at(&self, pane: usize, height: f64) -> Option<usize> {
        let rows = &self.panes.get(pane)?.rows;
        // Nothing goes above the first heading.
        let heading = matches!(self.list.rows.get(rows.start), Some(Row::Heading(_)));
        let first = rows.start + usize::from(heading);
        let row = rows.start + self.rows_in(height + self.row_height / 2.0);
        // The matches of a search are in no order of their own.
        Some(row.min(rows.end).min(self.own()).max(first))
    }

    /// Strict `< row` assigns a drop before a group heading to the previous group.
    fn group_at(&self, pane: usize, row: usize) -> (Option<usize>, Range<usize>) {
        let groups = &self.list.groups;
        if self.list.listing.layout == Layout::Board {
            let rows = self.panes.get(pane).map(|pane| pane.rows.clone());
            return (Some(pane), rows.unwrap_or_default());
        }
        let shown = |place: &usize| groups[*place].count > 0;
        let mut found = (0..groups.len()).rev().filter(shown);
        match found.find(|place| groups[*place].start < row) {
            Some(place) => {
                let first = groups[place].start + 1;
                (Some(place), first..first + groups[place].count)
            }
            None => (None, 0..self.own()),
        }
    }

    pub fn slot(
        &self,
        pane: usize,
        row: usize,
        moving: &[IssueId],
    ) -> (Option<usize>, Option<Place<IssueId>>) {
        let (group, rows) = self.group_at(pane, row);
        let stays = |issue: &IssueId| !moving.contains(issue);
        let row = row.clamp(rows.start, rows.end);
        let above = issues(&self.list.rows[rows.start..row])
            .filter(stays)
            .last();
        let place = above.map(|above| Place::After(Some(above))).or_else(|| {
            let below = issues(&self.list.rows[row..rows.end]).find(stays)?;
            Some(Place::Before(Some(below)))
        });
        (group, place)
    }

    pub fn nudge(&self, down: bool) -> Option<Place<IssueId>> {
        let moving = self.targets();
        let edge = if down { moving.last() } else { moving.first() };
        let place = self.list.place(*edge?)?;
        if place >= self.own() {
            return None;
        }
        let pane = self.pane_of(*edge?)?;
        let (_, rows) = self.group_at(pane, place);
        let stays = |issue: &IssueId| !moving.contains(issue);
        if down {
            let next = issues(&self.list.rows[place..rows.end]).find(stays)?;
            Some(Place::After(Some(next)))
        } else {
            let before = issues(&self.list.rows[rows.start..place])
                .filter(stays)
                .last()?;
            Some(Place::Before(Some(before)))
        }
    }
}
