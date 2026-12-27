use futures_channel::mpsc::UnboundedReceiver;
use futures_util::StreamExt as _;
use jiff::Timestamp;
use rustc_hash::FxHashMap;
use topos_api::{
    Client, ClientError, Issue, IssueId, IssuePatch, IssueRow, Issues, IssuesPatch, Place, Problem,
    Ref, Request, ranks_between,
};
use uuid::Uuid;

use crate::sync::{ANSWER, Pause, within};
use crate::{Event, Rows};

/// Server limit per batch update request.
pub(crate) const BATCH: usize = 50;

#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    /// Sent as `Idempotency-Key` so retries are safe.
    pub key: Uuid,
    pub at: Timestamp,
    /// Non-empty.
    pub issues: Vec<IssueId>,
    pub what: What,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    /// At most `BATCH` issues.
    Change(Box<IssuePatch>),
    /// Single issue only; the server has no batch trash or restore endpoint.
    Trash,
    Restore,
}

#[derive(Clone, Copy)]
pub(crate) struct Seen<'a> {
    pub(crate) confirmed: &'a Rows,
    pub(crate) edited: &'a FxHashMap<IssueId, IssueRow>,
}

impl<'a> Seen<'a> {
    fn issue(self, id: IssueId) -> Option<&'a IssueRow> {
        let edited = self.edited.get(&id);
        edited.or_else(|| self.confirmed.issues.get(&id))
    }

    fn named(self, issue: &Ref) -> Option<&'a IssueRow> {
        self.issue(self.confirmed.named(issue)?)
    }
}

impl Edit {
    pub(crate) fn new(issues: Vec<IssueId>, what: What) -> Self {
        Self {
            key: Uuid::now_v7(),
            at: Timestamp::now(),
            issues,
            what,
        }
    }

    pub(crate) fn rows(&self, seen: Seen<'_>) -> Vec<IssueRow> {
        let rows = self.issues.iter().filter_map(|issue| seen.issue(*issue));
        let trashed = |at| {
            let rows = rows.clone().cloned();
            rows.map(|row| IssueRow {
                trashed_at: at,
                ..row
            })
            .collect()
        };
        match &self.what {
            What::Trash => trashed(Some(self.at)),
            What::Restore => trashed(None),
            What::Change(patch) => {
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

fn ranks(issues: &[IssueId], patch: &IssuePatch, seen: Seen<'_>) -> Option<Vec<i64>> {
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
pub(crate) fn is_open(issues: &[IssueId], patch: &IssuePatch, seen: Seen<'_>) -> bool {
    matches!(patch.place(), Ok(Some(_))) && ranks(issues, patch, seen).is_none()
}

/// Give up after this many 500 responses so one edit does not block the queue.
const FAULTS: u32 = 3;

/// Tries an edit that got no answer again after a pause, or at once when `online` ends.
pub async fn send(
    client: Client,
    mut edits: UnboundedReceiver<Edit>,
    online: impl AsyncFn(),
    mut emit: impl FnMut(Event),
) {
    while let Some(Edit {
        key, issues, what, ..
    }) = edits.next().await
    {
        let issue = Ref::from(issues[0].to_string());
        let request = match what {
            What::Change(patch) if issues.len() == 1 => {
                Issue::update(&issue, &patch).into_request()
            }
            What::Change(patch) => {
                let issues = issues.iter().map(|issue| issue.to_string().into());
                let batch = IssuesPatch {
                    issues: issues.collect(),
                    set: *patch,
                };
                Issues::update(&batch).into_request()
            }
            What::Trash => Issue::trash(&issue).into_request(),
            What::Restore => Issue::restore(&issue).into_request(),
        };
        emit(deliver(&client, key, request, &online).await);
    }
}

async fn deliver(
    client: &Client,
    key: Uuid,
    mut request: Request,
    online: &impl AsyncFn(),
) -> Event {
    request.key = Some(key.to_string());
    let mut pause = Pause::default();
    let mut faults = 0;
    let refused = |problem: Problem| Event::Refused {
        key,
        detail: problem.to_string(),
    };
    loop {
        match within(ANSWER, client.answer(&request)).await {
            Some(Ok(answer)) => {
                let seq = answer.seq.unwrap_or_default();
                return Event::Saved { key, seq };
            }
            Some(Err(ClientError::Refused(problem))) => return refused(problem),
            Some(Err(ClientError::NoAnswer { problem, .. })) => {
                if let Some(problem) = problem.filter(|problem| problem.status == 500) {
                    faults += 1;
                    if faults == FAULTS {
                        return refused(*problem);
                    }
                }
            }
            None => {}
        }
        pause.wait_for(online()).await;
    }
}
