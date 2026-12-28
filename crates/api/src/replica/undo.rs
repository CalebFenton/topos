use std::mem;

use crate::{IssueId, IssuePatch, IssueRow, NotificationsPatch, SubIssues, View};
use serde_json::{Map, Value};

use super::{Edit, EditKind, Replica};

const PLACE: &str = "rankAfter";

const KEPT: usize = 100;

#[derive(Clone, Debug)]
pub(crate) enum Act {
    Edited(Vec<Changed>),
    Trashed(Vec<IssueId>),
    DeletedView(View),
    /// Inverse patch to restore prior read state.
    MarkedRead(NotificationsPatch),
}

#[derive(Clone, Debug)]
pub(crate) struct Changed {
    issue: IssueId,
    from: Map<String, Value>,
    to: Map<String, Value>,
}

#[derive(Clone, Debug)]
pub enum Undone {
    Edits {
        edits: Vec<Edit>,
        issues: Vec<IssueId>,
        /// Count of issues skipped because a later change overwrote the field.
        kept: usize,
    },
    View(View),
    Notifications(NotificationsPatch),
}

impl Replica {
    pub(crate) fn remember(&mut self, act: Act) {
        self.acts.push_back(act);
        if self.acts.len() > KEPT {
            self.acts.pop_front();
        }
    }

    pub(crate) fn difference(
        &self,
        patch: &IssuePatch,
        before: &IssueRow,
        after: &IssueRow,
        place: Option<Value>,
    ) -> Option<Changed> {
        let (from, to) = (self.fields(before)?, self.fields(after)?);
        let named = serde_json::to_value(patch).ok()?;
        let named = named.as_object()?.keys().flat_map(|name| fields_of(name));
        let of = |fields: &Map<String, Value>| {
            let named = named.clone();
            let fields =
                named.filter_map(|name| Some((name.to_owned(), fields.get(name)?.clone())));
            fields.collect::<Map<_, _>>()
        };
        let (mut from, to) = (of(&from), of(&to));
        from.extend(place.map(|place| (PLACE.to_owned(), place)));
        (from != to).then_some(Changed {
            issue: before.id,
            from,
            to,
        })
    }

    /// Predecessor issue ID (or `null` if first) for each row before a rank move,
    /// used as `rankAfter` on undo.
    pub(crate) fn places(&self, patch: &IssuePatch, rows: &[IssueRow]) -> Vec<Option<Value>> {
        if !matches!(patch.place(), Ok(Some(_))) {
            return vec![None; rows.len()];
        }
        let mut order: Vec<_> = self.issues().map(|row| (row.rank, row.id)).collect();
        order.sort_unstable();
        let before = |row: &IssueRow| {
            let place = order.binary_search(&(row.rank, row.id)).ok()?;
            let before = place.checked_sub(1).map(|before| order[before].1);
            Some(before.map_or(Value::Null, |before| before.to_string().into()))
        };
        rows.iter().map(before).collect()
    }

    fn fields(&self, row: &IssueRow) -> Option<Map<String, Value>> {
        let number = |id| self.issue(id).map(|other| (other.team_id, other.number));
        let issue = row.shown(self.names(), number, SubIssues::default(), "")?;
        let Ok(Value::Object(mut fields)) = serde_json::to_value(issue) else {
            return None;
        };
        // A description has its own history.
        fields.remove("description");
        fields.remove("descriptionVersion");
        Some(fields)
    }

    pub fn undo(&mut self) -> Option<Undone> {
        let changes = match self.acts.pop_back()? {
            Act::DeletedView(view) => return Some(Undone::View(view)),
            Act::MarkedRead(back) => return Some(Undone::Notifications(back)),
            Act::Trashed(issues) => {
                return Some(Undone::Edits {
                    edits: self.each(&issues, &EditKind::Restore),
                    issues,
                    kept: 0,
                });
            }
            Act::Edited(changes) => changes,
        };
        let all = changes.len();
        let mut groups: Vec<(Map<String, Value>, Vec<IssueId>)> = Vec::new();
        for Changed { issue, from, to } in changes {
            let now = self.issue(issue).and_then(|row| self.fields(row));
            let untouched = now.is_some_and(|now| to.iter().all(|(name, to)| &now[name] == to));
            if !untouched {
                continue;
            }
            match groups.iter_mut().find(|(old, _)| *old == from) {
                Some((_, issues)) => issues.push(issue),
                None => groups.push((from, vec![issue])),
            }
        }
        let (mut edits, mut back) = (Vec::new(), Vec::new());
        for (old, issues) in groups {
            if let Ok(patch) = serde_json::from_value(Value::Object(old)) {
                let (made, restored) = self.change(&issues, &patch);
                edits.extend(made);
                back.extend(restored.into_iter().map(|changed| changed.issue));
            }
        }
        Some(Undone::Edits {
            edits,
            kept: all - back.len(),
            issues: back,
        })
    }

    pub fn deleted_view(&mut self, view: View) {
        let views = &mut self.confirmed.names.views;
        views.retain(|other| other.id != view.id);
        self.remember(Act::DeletedView(view));
    }

    pub fn marks_read(&mut self, mark: &NotificationsPatch) {
        self.remember(Act::MarkedRead(NotificationsPatch {
            read: !mark.read,
            ..mark.clone()
        }));
    }

    /// Applies a saved view from the HTTP response ahead of the sync stream.
    pub fn saved_view(&mut self, view: View) {
        let views = &mut self.confirmed.names.views;
        match views.iter_mut().find(|other| other.id == view.id) {
            Some(old) => _ = mem::replace(old, view),
            None => views.push(view),
        }
    }
}

/// Maps a patch field to every issue field it can modify (including cascaded resets).
fn fields_of(name: &str) -> impl Iterator<Item = &str> + Clone {
    let (name, with_it): (_, &[&str]) = match name {
        "addLabels" | "removeLabels" => ("labels", &[]),
        "project" => (name, &["milestone"]),
        "team" => (name, &["status", "cycle"]),
        _ => (name, &[]),
    };
    std::iter::once(name).chain(with_it.iter().copied())
}
