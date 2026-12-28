//! Client workspace replica. Kept free of `dioxus` so tests run with native
//! `cargo test`.

mod address;
mod api;
mod edit;
mod inbox;
mod list;
mod rows;
mod sync;
mod undo;

use std::cmp::Reverse;
use std::collections::{BTreeSet, VecDeque};
use std::ops::Range;

use crate::filter::{Clock, Scope, Term};
use crate::{
    Favorite, FieldViolation, Filter, IssueId, IssuePatch, IssueRow, Names, Ref, SyncRows, UserId,
};
use rustc_hash::FxHashMap;
use uuid::Uuid;

pub use address::Address;
pub use api::{Api, RequestError, value_of};
pub use edit::{Edit, EditKind, Write, send};
pub use inbox::InboxItem;
pub use list::{Group, List, Listing, Row};
pub use rows::Rows;
pub use sync::{Link, follow};
pub use undo::Undone;

use edit::RowsView;
use undo::{Act, Changed};

#[derive(Clone, Debug, Default)]
pub struct Replica {
    seq: i64,
    confirmed: Rows,
    pending: VecDeque<Pending>,
    edited: FxHashMap<IssueId, IssueRow>,
    acts: VecDeque<Act>,
    link: Link,
    refusals: Vec<Refusal>,
}

#[derive(Clone, Debug)]
struct Pending {
    key: Uuid,
    issues: Vec<IssueId>,
    /// What it shows before the server answers. `None` for a write that shows only once the
    /// stream brings it, such as a new relation.
    edit: Option<Edit>,
    /// Sync seq of the saved write. Kept in `pending` until the stream reaches
    /// it so stale values do not flash back.
    saved_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub issues: Vec<IssueId>,
    pub detail: String,
}

#[derive(Clone, Debug)]
pub enum Event {
    Link(Link),
    Loaded {
        seq: i64,
        me: Option<UserId>,
        rows: Box<Rows>,
    },
    Changed {
        seq: i64,
        rows: SyncRows,
    },
    Saved {
        key: Uuid,
        seq: i64,
    },
    Refused {
        key: Uuid,
        detail: String,
    },
}

impl Replica {
    pub fn apply(&mut self, event: Event) {
        match event {
            // Nobody follows the stream after these two, so that nothing brings the link back.
            Event::Link(_) if matches!(self.link, Link::Outdated | Link::Refused(_)) => {}
            Event::Link(link) => self.link = link,
            Event::Loaded { seq, me, rows } => {
                self.confirmed = *rows;
                self.confirmed.names.me = me;
                // `rows` hold a saved write, or the stream sends it again after `seq`.
                // After a backup restore, the stream may never reach its `saved_at`.
                self.land(|_| true);
                self.reached(seq);
            }
            Event::Changed { seq, rows } => {
                self.link = Link::Live;
                self.confirmed.merge(rows);
                self.reached(seq);
            }
            Event::Saved { key, seq } => {
                if let Some(pending) = self.pending.iter_mut().find(|p| p.key == key) {
                    pending.saved_at = Some(seq);
                }
                self.reached(self.seq);
            }
            Event::Refused { key, detail } => {
                if let Some(at) = self.pending.iter().position(|p| p.key == key)
                    && let Some(refused) = self.pending.remove(at)
                {
                    self.forget(key);
                    let issues = refused.issues;
                    self.refusals.push(Refusal { issues, detail });
                }
                self.redo();
            }
        }
    }

    /// True for no-op sync events (keepalives or invisible writes) when no
    /// pending edit is waiting for `seq` to advance. Lets the UI skip redrawing
    /// large lists.
    pub fn is_unmoved_by(&self, event: &Event) -> bool {
        matches!(event, Event::Changed { rows, .. } if *rows == SyncRows::default())
            && self.link == Link::Live
            && self.pending.is_empty()
    }

    pub fn edit(&mut self, issues: &[IssueId], patch: &IssuePatch) -> Vec<Edit> {
        let (edits, changed) = self.change(issues, patch);
        if !changed.is_empty() {
            self.remember(Act::Edited(changed));
        }
        edits
    }

    fn change(&mut self, issues: &[IssueId], patch: &IssuePatch) -> (Vec<Edit>, Vec<Changed>) {
        let before = issues.iter().filter_map(|issue| self.issue(*issue));
        let before: Vec<_> = before.cloned().collect();
        let places = self.places(patch, &before);
        let issues: Vec<_> = before.iter().map(|row| row.id).collect();
        let open = edit::is_open(&issues, patch, self.view());
        let whole = Edit::new(issues, EditKind::Change(Box::new(patch.clone())));
        let after = whole.rows(self.view());
        let touched = before.iter().zip(&after);
        let touched = touched.filter(|(before, after)| open || before != after);
        let touched: Vec<_> = touched.map(|(before, _)| before.id).collect();
        let mut patch = patch.clone();
        let mut edits = Vec::new();
        let mut keys = FxHashMap::default();
        for issues in touched.chunks(edit::BATCH) {
            let part = Edit::new(issues.to_vec(), EditKind::Change(Box::new(patch.clone())));
            self.push(&part);
            keys.extend(issues.iter().map(|issue| (*issue, part.key)));
            edits.push(part);
            // Chain `rankAfter` onto the previous chunk's last issue so chunks stay in order.
            if patch.rank_after.0.is_some() {
                patch.rank_after = Some(issues.last().map(|last| last.to_string().into())).into();
            }
        }
        // Sort by rank so undo restores each issue behind its predecessor.
        let mut changed: Vec<_> = before.iter().zip(places).collect();
        changed.sort_by_key(|(before, _)| before.rank);
        let changed = changed.into_iter().filter_map(|(before, place)| {
            let after = self.issue(before.id)?;
            let place = place.filter(|_| open || before.rank != after.rank);
            let key = *keys.get(&before.id)?;
            self.difference(key, &patch, before, after, place)
        });
        (edits, changed.collect())
    }

    pub fn trash(&mut self, issues: &[IssueId]) -> Vec<Edit> {
        let here = issues.iter().filter(|issue| self.issue(**issue).is_some());
        let here: Vec<_> = here.copied().collect();
        let edits = self.each(&here, &EditKind::Trash);
        if !here.is_empty() {
            let keys = edits.iter().map(|edit| edit.key);
            self.remember(Act::Trashed(keys.zip(here).collect()));
        }
        edits
    }

    /// Keeps a write that has no edit until it is final. Send it under the key returned.
    pub fn await_write(&mut self, issues: Vec<IssueId>) -> Uuid {
        let key = Uuid::now_v7();
        self.pending.push_back(Pending {
            key,
            issues,
            edit: None,
            saved_at: None,
        });
        key
    }

    fn each(&mut self, issues: &[IssueId], kind: &EditKind) -> Vec<Edit> {
        let edits = issues
            .iter()
            .map(|issue| Edit::new(vec![*issue], kind.clone()));
        let edits: Vec<_> = edits.collect();
        for edit in &edits {
            self.push(edit);
        }
        edits
    }

    const fn view(&self) -> RowsView<'_> {
        RowsView {
            confirmed: &self.confirmed,
            edited: &self.edited,
        }
    }

    fn push(&mut self, edit: &Edit) {
        let rows = edit.rows(self.view());
        self.edited
            .extend(rows.into_iter().map(|row| (row.id, row)));
        self.pending.push_back(Pending {
            key: edit.key,
            issues: edit.issues.clone(),
            edit: Some(edit.clone()),
            saved_at: None,
        });
    }

    fn reached(&mut self, seq: i64) {
        self.seq = seq;
        self.land(|at| at <= seq);
        self.redo();
    }

    /// Drops the saved writes that the rows of the server have by now.
    fn land(&mut self, is_there: impl Fn(i64) -> bool) {
        let (acts, issues) = (&mut self.acts, &self.confirmed.issues);
        self.pending.retain(|pending| {
            let has_landed = pending.saved_at.is_some_and(&is_there);
            if has_landed {
                undo::landed(acts, pending.key, issues);
            }
            !has_landed
        });
    }

    fn redo(&mut self) {
        self.edited.clear();
        for edit in self.pending.iter().filter_map(|p| p.edit.as_ref()) {
            let rows = edit.rows(RowsView {
                confirmed: &self.confirmed,
                edited: &self.edited,
            });
            self.edited
                .extend(rows.into_iter().map(|row| (row.id, row)));
        }
    }

    pub fn issue(&self, id: IssueId) -> Option<&IssueRow> {
        let row = self.edited.get(&id);
        let row = row.or_else(|| self.confirmed.issues.get(&id));
        row.filter(|row| row.trashed_at.is_none())
    }

    /// Finds an issue by its present key, a former key, or its id.
    pub fn issue_by_key(&self, key: &Ref) -> Option<&IssueRow> {
        self.issue(self.confirmed.named(key)?)
    }

    pub fn trashed(&self) -> BTreeSet<IssueId> {
        self.confirmed.trashed().collect()
    }

    pub fn sub_issues(&self, parent: IssueId) -> Vec<&IssueRow> {
        let children = self.issues().filter(|row| row.parent_id == Some(parent));
        let mut children: Vec<_> = children.collect();
        children.sort_unstable_by_key(|row| (row.created_at, row.id));
        children
    }

    pub fn find(&self, words: &str, limit: usize) -> Vec<IssueId> {
        let named = self
            .issue_by_key(&Ref::from(words.trim()))
            .map(|row| row.id);
        let words = words.to_lowercase();
        let words: Vec<_> = words.split_whitespace().collect();
        let mut found: Vec<_> = self
            .issues()
            .filter(|row| {
                // A former key is in neither the title nor the present key.
                if Some(row.id) == named {
                    return true;
                }
                // Most rows fail on the title, and the key costs more.
                let title = row.title.to_lowercase();
                let mut absent = words.iter().filter(|word| !title.contains(**word));
                absent.next().is_none_or(|word| {
                    let key = self.key_of(row).to_lowercase();
                    key.contains(word) && absent.all(|word| key.contains(word))
                })
            })
            .map(|row| {
                let closed = row.times.completed_at.or(row.times.canceled_at).is_some();
                (
                    (Some(row.id) != named, closed, Reverse(row.updated_at)),
                    row.id,
                )
            })
            .collect();
        // One letter finds nearly every issue, and sorting those takes longest.
        if found.len() > limit {
            found.select_nth_unstable(limit);
            found.truncate(limit);
        }
        found.sort_unstable();
        found.into_iter().map(|(_, id)| id).collect()
    }

    pub fn issues(&self) -> impl Iterator<Item = &IssueRow> {
        self.confirmed.issues.iter().filter_map(|(id, row)| {
            if self.edited.is_empty() {
                return Some(row);
            }
            let row = self.edited.get(id).unwrap_or(row);
            row.trashed_at.is_none().then_some(row)
        })
    }

    pub const fn names(&self) -> &Names {
        &self.confirmed.names
    }

    pub fn favorites(&self) -> &[Favorite] {
        &self.confirmed.favorites
    }

    pub fn filter(&self, text: &str, clock: Clock<'_>) -> Result<Filter, Vec<FieldViolation>> {
        self.in_scope(clock, |scope| Filter::parse(text, scope))
    }

    /// As [`Filter::parse_terms`].
    pub fn filter_terms(
        &self,
        text: &str,
        clock: Clock<'_>,
    ) -> Result<Vec<(Term, Range<usize>)>, Vec<FieldViolation>> {
        self.in_scope(clock, |scope| Filter::parse_terms(text, scope))
    }

    fn in_scope<T>(&self, clock: Clock<'_>, read: impl FnOnce(&Scope<'_>) -> T) -> T {
        read(&Scope {
            names: self.names(),
            issue: &|issue| self.confirmed.named(issue),
            clock,
        })
    }

    /// Returns `TEAM-…` when `number == 0` (pending server assignment after a team move).
    pub fn key_of(&self, issue: &IssueRow) -> String {
        let team = self.names().team_of(issue.team_id);
        let team = team.map_or("", |team| &team.key);
        match issue.number {
            0 => format!("{team}-…"),
            number => format!("{team}-{number}"),
        }
    }

    pub fn link(&self) -> &Link {
        &self.link
    }

    /// The keys of the writes that wait for an answer, oldest first.
    pub fn unsaved(&self) -> impl Iterator<Item = Uuid> {
        let unsaved = self.pending.iter().filter(|p| p.saved_at.is_none());
        unsaved.map(|p| p.key)
    }

    pub fn refusals(&self) -> &[Refusal] {
        &self.refusals
    }

    pub fn refuse(&mut self, issues: Vec<IssueId>, detail: String) {
        self.refusals.push(Refusal { issues, detail });
    }

    pub fn dismiss_refusals(&mut self) {
        self.refusals.clear();
    }
}
