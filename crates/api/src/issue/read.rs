use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::{Issue, IssueRow};
use crate::{Call, Ref, UserId};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadMark {
    pub read_version: Option<i32>,
    pub read_by_user_id: Option<UserId>,
    pub read_at: Option<Timestamp>,
    /// Cleared by `IssuePatch::apply` when title or description changes.
    pub read_current: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ReadBy {
    pub user: String,
    /// `descriptionVersion` that was read.
    pub version: i32,
    pub at: Timestamp,
    /// True if title and description are unchanged since this mark.
    pub current: bool,
}

/// Title and description version that you read; rejected with 409 if either changed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({ "version": 3, "title": "Login by email" })))]
pub struct MarkRead {
    /// `descriptionVersion` that you read.
    pub version: i32,
    pub title: String,
}

impl IssueRow {
    pub fn is_read(&self) -> bool {
        self.read.read_current
    }
}

impl Issue {
    pub fn mark_read(issue: &Ref, mark: &MarkRead) -> Call<Self> {
        Call::put(["issues", issue.as_str(), "read-mark"]).body(mark)
    }

    pub fn unmark_read(issue: &Ref) -> Call<Self> {
        Call::delete(["issues", issue.as_str(), "read-mark"])
    }
}
