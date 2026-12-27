//! Browser-private sync protocol (`/sync/rows` and `/sync/stream`); excluded from the public API.

use serde::{Deserialize, Serialize};

use crate::{Call, Favorite, IssueId, IssueRow, Names, NotificationRow, TeamId, UserId};

/// Full current rows replacing client state idempotently.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncRows {
    /// Sent whole whenever any non-issue workspace object changes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub names: Option<Box<Names>>,
    /// Issue rows without `description`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub issues: Vec<IssueRow>,
    /// Issue IDs removed from the replica (trashed, erased, or merged).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub gone: Vec<IssueId>,
    /// Secondary `(team_id, number, issue_id)` keys (historical keys, merged issues, trashed issues).
    /// Populated for all issues on the final page of an initial load.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub other_numbers: Vec<(TeamId, i32, IssueId)>,
    /// Caller's full favorite list when changed; never sent to other members.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub favorites: Option<Vec<Favorite>>,
    /// Caller's full inbox (at most 500 entries) when changed; never sent to other members.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inbox: Option<Vec<NotificationRow>>,
}

/// Page of `GET /sync/rows`. Page 1 carries `names` and the baseline `seq` for `/sync/stream`;
/// subsequent pages may include rows newer than `seq`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncPage {
    pub seq: i64,
    pub me: Option<UserId>,
    pub rows: SyncRows,
    /// Cursor passed as `after`; `null` on the last page.
    pub next: Option<IssueId>,
}

/// NDJSON event emitted by `GET /sync/stream`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncEvent {
    /// Changes through `seq`; empty `rows` acts as a heartbeat.
    Rows { seq: i64, rows: SyncRows },
    /// Client fell outside log retention or crossed a restore; reload via `/sync/rows`.
    Reset,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::IntoParams))]
#[cfg_attr(feature = "schema", into_params(parameter_in = Query))]
pub struct SyncPageQuery {
    pub after: Option<IssueId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::IntoParams))]
#[cfg_attr(feature = "schema", into_params(parameter_in = Query))]
pub struct SyncStreamQuery {
    pub after: i64,
}

impl SyncPage {
    pub fn get(after: Option<IssueId>) -> Call<Self> {
        Call::get(["sync", "rows"]).query(&SyncPageQuery { after })
    }
}

impl SyncEvent {
    /// Infinite NDJSON stream; send with `Client::open`.
    pub fn stream(after: i64) -> Call<Self> {
        Call::get(["sync", "stream"]).query(&SyncStreamQuery { after })
    }
}
