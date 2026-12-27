use serde::{Deserialize, Serialize};

use super::{Issue, IssuePatch, NewIssue};
use crate::{Call, Ref};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({ "issues": [
    { "ref": "api", "team": "ENG", "title": "Add the issue endpoints" },
    { "team": "ENG", "title": "Describe them", "parent": "ref:api" }
] })))]
pub struct NewIssues {
    /// Atomic batch (1 to 50 issues).
    #[cfg_attr(feature = "schema", schema(min_items = 1, max_items = 50))]
    pub issues: Vec<NewIssue>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({
    "issues": ["ENG-1"], "set": { "status": "Done", "priority": "low" }
})))]
pub struct IssuesPatch {
    /// Atomic batch (1 to 50 issues). Order is preserved when `rank_after` or `rank_before` is set.
    #[cfg_attr(feature = "schema", schema(min_items = 1, max_items = 50))]
    pub issues: Vec<Ref>,
    /// Applied independently to each issue; `status` resolves in each issue's own team.
    pub set: IssuePatch,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Issues {
    pub items: Vec<Issue>,
}

impl Issues {
    pub fn create(new: &NewIssues) -> Call<Self> {
        Call::post(["issues", "batch"], new)
    }

    pub fn update(patch: &IssuesPatch) -> Call<Self> {
        Call::patch(["issues", "batch"], patch)
    }
}
