use std::collections::VecDeque;
use std::mem;

use crate::{
    CycleId, CycleState, IssueId, IssuePatch, IssueRow, NotificationsPatch, SubIssues, View,
};
use rustc_hash::FxHashMap;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::{Edit, EditKind, Replica};

const PLACE: &str = "rankAfter";
const RANK: &str = "rank";

const KEPT: usize = 100;

#[derive(Clone, Debug)]
pub(crate) enum Act {
    Edited(Vec<Changed>),
    /// Each issue with the key of its edit.
    Trashed(Vec<(Uuid, IssueId)>),
    DeletedView(View),
    /// Inverse patch to restore prior read state.
    MarkedRead(NotificationsPatch),
}

#[derive(Clone, Debug)]
pub(crate) struct Changed {
    /// Of the edit that made the change.
    key: Uuid,
    issue: IssueId,
    /// What a patch sets to take the change back.
    from: Map<String, Value>,
    /// What the issue has as long as nobody else changes it.
    to: Map<String, Value>,
}

/// The server has the last word on the rank of the issues that the edit `key` moved: it also
/// counts the issues in the trash.
pub(crate) fn landed(acts: &mut VecDeque<Act>, key: Uuid, issues: &FxHashMap<IssueId, IssueRow>) {
    let changes = acts.iter_mut().filter_map(|act| match act {
        Act::Edited(changes) => Some(changes),
        _ => None,
    });
    for changed in changes.flatten().filter(|changed| changed.key == key) {
        if let Some(rank) = changed.to.get_mut(RANK)
            && let Some(row) = issues.get(&changed.issue)
        {
            *rank = row.rank.into();
        }
    }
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

    /// Forgets what the edit `key` did, which the server refused.
    pub(crate) fn forget(&mut self, key: Uuid) {
        self.acts.retain_mut(|act| match act {
            Act::Edited(changes) => {
                changes.retain(|changed| changed.key != key);
                !changes.is_empty()
            }
            Act::Trashed(issues) => {
                issues.retain(|(edit, _)| *edit != key);
                !issues.is_empty()
            }
            Act::DeletedView(_) | Act::MarkedRead(_) => true,
        });
    }

    pub(crate) fn difference(
        &self,
        key: Uuid,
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
        let (mut from, mut to) = (of(&from), of(&to));
        // A status takes the cycle along only when it reopens an issue of a completed one.
        if !to.contains_key("team") && from.get("cycle") == to.get("cycle") {
            from.remove("cycle");
            to.remove("cycle");
        }
        if let Some(place) = place {
            from.insert(PLACE.to_owned(), place);
            to.insert(RANK.to_owned(), after.rank.into());
        }
        (from != to).then_some(Changed {
            key,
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
        let issue = row.shown(self.names(), |_| None, SubIssues::default(), "")?;
        let Ok(Value::Object(mut fields)) = serde_json::to_value(issue) else {
            return None;
        };
        // A description has its own history.
        fields.remove("description");
        fields.remove("descriptionVersion");
        // By their ids: the key of a parent is unknown while it moves to another team, and the
        // number of a cycle is one of its team.
        fields.insert("parent".to_owned(), json!(row.parent_id));
        fields.insert("cycle".to_owned(), json!(row.cycle_id));
        Some(fields)
    }

    /// Nothing goes back into a cycle that is over, so the issue has none then.
    fn without_completed_cycle(&self, mut from: Map<String, Value>) -> Map<String, Value> {
        if let Some(cycle) = from.get_mut("cycle") {
            let id = cycle.as_str().and_then(|id| id.parse().ok()).map(CycleId);
            let known = id.and_then(|id| self.names().cycle_of(id));
            if known.is_none_or(|known| known.state == CycleState::Completed) {
                *cycle = Value::Null;
            }
        }
        from
    }

    pub fn undo(&mut self) -> Option<Undone> {
        let changes = match self.acts.pop_back()? {
            Act::DeletedView(view) => return Some(Undone::View(view)),
            Act::MarkedRead(back) => return Some(Undone::Notifications(back)),
            Act::Trashed(issues) => {
                let issues: Vec<_> = issues.into_iter().map(|(_, issue)| issue).collect();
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
        for Changed {
            issue, from, to, ..
        } in changes
        {
            let now = self.issue(issue).and_then(|row| self.fields(row));
            let untouched = now.is_some_and(|now| to.iter().all(|(name, to)| &now[name] == to));
            if !untouched {
                continue;
            }
            let from = self.without_completed_cycle(from);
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
        "status" => (name, &["cycle"]),
        "team" => (name, &["status", "cycle"]),
        _ => (name, &[]),
    };
    std::iter::once(name).chain(with_it.iter().copied())
}
