use crate::{
    Issue, IssueId, IssuePatch, IssueRow, Issues, IssuesPatch, Place, Ref, Request, ranks_between,
};
use futures_channel::mpsc::UnboundedReceiver;
use futures_util::StreamExt as _;
use jiff::Timestamp;
use rustc_hash::FxHashMap;
use serde_json::Value;
use uuid::Uuid;

use super::{Api, Event, Link, RequestError, Rows};

/// Server limit per batch update request.
pub(crate) const BATCH: usize = 50;

#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    /// Sent as `Idempotency-Key` so retries are safe.
    pub key: Uuid,
    pub at: Timestamp,
    /// Non-empty.
    pub issues: Vec<IssueId>,
    pub kind: EditKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum EditKind {
    /// At most `BATCH` issues.
    Change(Box<IssuePatch>),
    /// Single issue only; the server has no batch trash or restore endpoint.
    Trash,
    Restore,
}

#[derive(Clone, Copy)]
pub(crate) struct RowsView<'a> {
    pub(crate) confirmed: &'a Rows,
    pub(crate) edited: &'a FxHashMap<IssueId, IssueRow>,
}

impl<'a> RowsView<'a> {
    fn issue(self, id: IssueId) -> Option<&'a IssueRow> {
        let edited = self.edited.get(&id);
        edited.or_else(|| self.confirmed.issues.get(&id))
    }

    fn named(self, issue: &Ref) -> Option<&'a IssueRow> {
        self.issue(self.confirmed.named(issue)?)
    }
}

impl Edit {
    pub(crate) fn new(issues: Vec<IssueId>, kind: EditKind) -> Self {
        Self {
            key: Uuid::now_v7(),
            at: Timestamp::now(),
            issues,
            kind,
        }
    }

    pub(crate) fn rows(&self, seen: RowsView<'_>) -> Vec<IssueRow> {
        let rows = self.issues.iter().filter_map(|issue| seen.issue(*issue));
        let trashed = |at| {
            let rows = rows.clone().cloned();
            rows.map(|row| IssueRow {
                trashed_at: at,
                ..row
            })
            .collect()
        };
        match &self.kind {
            EditKind::Trash => trashed(Some(self.at)),
            EditKind::Restore => trashed(None),
            EditKind::Change(patch) => {
                let mut ranks = ranks(&self.issues, patch, seen)
                    .unwrap_or_default()
                    .into_iter();
                let change = |row: &IssueRow| {
                    let find = |issue: &Ref| seen.named(issue).map(|row| row.id);
                    let names = &seen.confirmed.names;
                    let patch = IssuePatch::clone(patch);
                    let after = patch.apply(row, names, find, ranks.next(), self.at);
                    after.unwrap_or_else(|_| row.clone())
                };
                rows.clone().map(change).collect()
            }
        }
    }
}

fn ranks(issues: &[IssueId], patch: &IssuePatch, seen: RowsView<'_>) -> Option<Vec<i64>> {
    let place = patch.place().ok()??;
    let others = || {
        let others = seen
            .confirmed
            .issues
            .keys()
            .filter(|id| !issues.contains(id));
        others.filter_map(|id| Some(seen.issue(*id)?.rank))
    };
    let beside = |issue: &Ref| Some(seen.named(issue)?.rank);
    let (low, high) = match place {
        Place::After(None) => (None, others().min()),
        Place::Before(None) => (others().max(), None),
        Place::After(Some(issue)) => {
            let low = beside(issue)?;
            (Some(low), others().filter(|rank| *rank > low).min())
        }
        Place::Before(Some(issue)) => {
            let high = beside(issue)?;
            (others().filter(|rank| *rank < high).max(), Some(high))
        }
    };
    let now = issues.iter().filter_map(|id| Some(seen.issue(*id)?.rank));
    let now: Vec<_> = now.collect();
    let between =
        |rank: &i64| low.is_none_or(|low| low < *rank) && high.is_none_or(|high| *rank < high);
    if now.iter().all(between) && now.is_sorted_by(|a, b| a < b) {
        return Some(now);
    }
    ranks_between(issues.len(), low, high)
}

/// True when the patch requests a rank move that only the server can compute
/// (missing neighbor or exhausted rank gap).
pub(crate) fn is_open(issues: &[IssueId], patch: &IssuePatch, seen: RowsView<'_>) -> bool {
    matches!(patch.place(), Ok(Some(_))) && ranks(issues, patch, seen).is_none()
}

/// Gets the final answer to a write.
type Then = Box<dyn FnOnce(Result<Value, RequestError>)>;

/// A write that waits for its turn, so that none overtakes one that the person made before it.
pub struct Write {
    /// The replica keeps the write under this key until it is final.
    pub key: Uuid,
    pub request: Request,
    pub then: Option<Then>,
}

impl From<&Edit> for Write {
    fn from(edit: &Edit) -> Self {
        let issue = Ref::from(edit.issues[0].to_string());
        let request = match &edit.kind {
            EditKind::Change(patch) if edit.issues.len() == 1 => {
                Issue::update(&issue, patch).into_request()
            }
            EditKind::Change(patch) => {
                let issues = edit.issues.iter().map(|issue| issue.to_string().into());
                let batch = IssuesPatch {
                    issues: issues.collect(),
                    set: IssuePatch::clone(patch),
                };
                Issues::update(&batch).into_request()
            }
            EditKind::Trash => Issue::trash(&issue).into_request(),
            EditKind::Restore => Issue::restore(&issue).into_request(),
        };
        Self {
            key: edit.key,
            request,
            then: None,
        }
    }
}

/// Sends `writes` one after the other.
pub async fn send(api: Api, mut writes: UnboundedReceiver<Write>, mut emit: impl FnMut(Event)) {
    while let Some(Write {
        key,
        mut request,
        then,
    }) = writes.next().await
    {
        request.key = Some(key.to_string());
        let answer = api.write(request, || emit(Event::Link(Link::Lost))).await;
        emit(match &answer {
            Ok(answer) => Event::Saved {
                key,
                seq: answer.seq.unwrap_or_default(),
            },
            Err(error) => Event::Refused {
                key,
                detail: error.to_string(),
            },
        });
        if let Some(then) = then {
            then(answer.map(|answer| answer.value));
        }
    }
}
