use std::cmp::Ordering;

use jiff::Timestamp;
use jiff::civil::Date;
use serde::{Deserialize, Serialize};
use strum::VariantArray;

use crate::problem::name_of;
use crate::{
    Actor, Call, Category, CycleId, Expect, Field, IssueId, Method, MilestoneId, Page, ProjectId,
    Ref, SearchResult, StatusId, TeamId, Title, UserId,
};

mod batch;
mod description;
mod edit;
mod parts;
mod plan;
mod rank;
mod read;

pub use batch::{Issues, IssuesPatch, NewIssues};
pub use description::{DescriptionVersion, Rewrite, TextEdit};
pub use edit::Times;
pub use parts::{IssueContext, IssueRelationKind, Parts, RelatedIssue, RelationType};
pub use rank::{Place, ranks_between};
pub use read::{MarkRead, ReadBy, ReadMark};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Issue {
    pub id: IssueId,
    /// Handle such as `ENG-123`; changes when the issue moves to another team.
    pub key: String,
    pub team: String,
    pub title: String,
    /// Markdown; omitted from list responses unless requested via `fields`. Empty text reads as `null`.
    #[serde(default)]
    pub description: Option<String>,
    /// Starts at 1 and increments on each description change.
    pub description_version: i32,
    pub status: String,
    /// Derived from `status`; change `status` to update.
    pub category: Category,
    pub priority: Priority,
    pub assignee: Option<String>,
    /// Label names.
    pub labels: Vec<String>,
    pub parent: Option<String>,
    /// Omitted from list responses; set `parent` on child issues to update.
    #[serde(default)]
    pub sub_issues: SubIssues,
    pub project: Option<String>,
    /// Milestone of `project`.
    pub milestone: Option<String>,
    /// Cycle number within `team`.
    pub cycle: Option<String>,
    /// Issues waiting on this one. Omitted from list responses; modify via `/issues/{issue}/relations/{relationType}/{relatedIssue}`.
    #[serde(default)]
    pub blocks: Vec<String>,
    /// Issues this one waits on (including closed issues). Omitted from list responses.
    #[serde(default)]
    pub blocked_by: Vec<String>,
    /// Omitted from list responses.
    #[serde(default)]
    pub duplicate_of: Option<String>,
    /// Omitted from list responses.
    #[serde(default)]
    pub duplicated_by: Vec<String>,
    /// Omitted from list responses.
    #[serde(default)]
    pub related: Vec<String>,
    pub due_date: Option<Date>,
    /// Team-defined size from 0 to 1000.
    pub estimate: Option<i32>,
    /// Workspace-wide manual sort key, lowest first (`sort=rank`). Set via `rankAfter` or `rankBefore`.
    /// New issues append at the end; rebalancing renumbers neighbors and logs a change per moved issue.
    pub rank: i64,
    /// Last person who marked the title and description as read, or `null` if none. Browser-only.
    #[cfg_attr(feature = "schema", schema(value_type = Option<ReadBy>))]
    pub read: Option<ReadBy>,
    pub created_by: Actor,
    pub created_at: Timestamp,
    /// Updated on changes to the issue, labels, comments, links, or relations (both sides).
    /// Unchanged by label/status renames or deletions, or automatic cycle rollovers.
    pub updated_at: Timestamp,
    /// Set on entering `started` if empty; cleared by `backlog` or `unstarted`. Change `status` to update.
    pub started_at: Option<Timestamp>,
    /// Set on entering `completed`; keeps `startedAt`, clears `canceledAt`, and persists across `completed` statuses.
    pub completed_at: Option<Timestamp>,
    /// Set on entering `canceled`; keeps `startedAt` and clears `completedAt`. Change `status` to update.
    pub canceled_at: Option<Timestamp>,
    /// Set while in the trash; modify via `DELETE /issues/{issue}` or `POST /issues/{issue}/restore`.
    pub trashed_at: Option<Timestamp>,
    pub url: String,
    /// Up to 5 issues nearest in meaning, of any status; only in the answer to a create with
    /// `similar=true`. The nearest may have nothing to do with it: read the titles.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub similar: Vec<SearchResult>,
}

/// Direct non-trashed child issues.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SubIssues {
    pub total: i64,
    /// Completed and canceled children.
    pub closed: i64,
}

/// Database row of `issues` with foreign keys as IDs.
///
/// Field names match table columns for `to_json`/`jsonb_populate_record` round-trips; `parts` is
/// loaded separately and ignored on row writes. Browser replicas omit `description`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueRow {
    pub id: IssueId,
    pub team_id: TeamId,
    /// `0` until the server assigns a number (new issues or cross-team moves pending confirmation).
    pub number: i32,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    pub description_version: i32,
    pub status_id: StatusId,
    pub priority: Priority,
    pub assignee_id: Option<UserId>,
    pub parent_id: Option<IssueId>,
    pub project_id: Option<ProjectId>,
    pub milestone_id: Option<MilestoneId>,
    pub cycle_id: Option<CycleId>,
    pub due_date: Option<Date>,
    pub estimate: Option<i32>,
    pub rank: i64,
    pub created_by_user_id: Option<UserId>,
    pub created_by_is_agent: bool,
    pub created_by_client: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    /// Always `None` in browser replicas, which drop trashed issues.
    pub trashed_at: Option<Timestamp>,
    #[serde(flatten)]
    pub times: Times,
    #[serde(flatten)]
    pub read: ReadMark,
    #[serde(flatten)]
    pub parts: Parts,
}

/// Ordered from highest priority (`urgent`) to `none` for `sort=priority`.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    VariantArray,
)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "sqlx",
    derive(sqlx::Type),
    sqlx(type_name = "text", rename_all = "lowercase")
)]
pub enum Priority {
    Urgent,
    High,
    Medium,
    Low,
    #[default]
    None,
}

/// Markdown, stored as written.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(max_length = 100_000))]
pub struct Markdown(pub String);

impl Markdown {
    /// Maximum length in characters.
    pub const MAX: usize = 100_000;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({
    "team": "ENG", "title": "Login fails after a password reset", "priority": "high",
    "parent": "ENG-1", "dueDate": "2027-01-15", "labels": ["bug"],
    "blockedBy": ["ENG-2"], "project": "Login rewrite", "milestone": "Beta", "cycle": "next"
})))]
pub struct NewIssue {
    /// Batch-only local identifier referenced by sibling entries as `ref:NAME` (such as `"parent": "ref:api"`).
    /// Duplicate, unknown, or cyclic refs fail validation.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = String, min_length = 1, max_length = 100))]
    pub r#ref: Field<String>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub id: Field<IssueId>,
    pub team: Ref,
    /// Fixes the key, such as 42 for `ENG-42`, to bring an issue from another tracker. Admins and
    /// their agents only. Defaults to the next number of the team, which goes on from the highest.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = i32, minimum = 1, maximum = 1_000_000_000))]
    pub number: Field<i32>,
    pub title: Title,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub description: Field<Option<Markdown>>,
    /// Defaults to the team's `defaultStatus`.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub status: Field<Ref>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub priority: Field<Priority>,
    /// Person the issue waits on (triggers notification). Leave unset for agent-owned work; use `status` instead.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub assignee: Field<Option<Ref>>,
    /// Non-trashed issue in any team.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub parent: Field<Option<Ref>>,
    /// Defaults to the parent issue's project when omitted.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub project: Field<Option<Ref>>,
    /// Milestone of the issue's project.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub milestone: Field<Option<Ref>>,
    /// Cycle number within `team`, `active`, or `next`.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub cycle: Field<Option<Ref>>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = Option<Date>))]
    pub due_date: Field<Option<Date>>,
    /// Range 0 to 1000.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = Option<i32>, minimum = 0, maximum = 1000))]
    pub estimate: Field<Option<i32>>,
    /// Label names, such as `bug` for defects (max 50).
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = Vec<Ref>, max_items = 50))]
    pub labels: Field<Vec<Ref>>,
    /// Issues waiting on this one (max 50).
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = Vec<Ref>, max_items = 50))]
    pub blocks: Field<Vec<Ref>>,
    /// Issues this one waits on (max 50).
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = Vec<Ref>, max_items = 50))]
    pub blocked_by: Field<Vec<Ref>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::IntoParams))]
#[cfg_attr(feature = "schema", into_params(parameter_in = Query))]
pub struct CreateIssueQuery {
    /// `true` also answers with the nearest issues as `similar`, to find a duplicate.
    #[serde(default)]
    pub similar: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({
    "status": "In Progress", "addLabels": ["bug"], "expect": { "status": "Backlog" }
})))]
pub struct IssuePatch {
    /// Moves the issue to another team and assigns a new key (previous keys keep resolving; moving
    /// back restores the old key). Without `status`, maps to the matching name in the same category
    /// or the first status of that category. Preserves labels, parent, relations, comments, links,
    /// and history; leaves sub-issues in their teams; adds the new team to `project`; clears `cycle`
    /// unless this request sets one in the new team.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub team: Field<Ref>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub title: Field<Title>,
    /// Requires `descriptionVersion` when replacing non-empty text (missing returns 422; stale
    /// returns 409 with `current`). Sending unchanged text succeeds regardless of version.
    /// `@username` mentions notify workspace members.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub description: Field<Option<Markdown>>,
    /// Atomic ordered search-and-replace edits (1 to 50). Each `old` must match once or the request
    /// returns 409 `/problems/edit-mismatch` with `entry` and `count`. Mutually exclusive with `description`.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = Vec<TextEdit>, min_items = 1, max_items = 50))]
    pub description_edits: Field<Vec<TextEdit>>,
    /// Required with `description` when replacing existing text; acts as an optimistic lock with `descriptionEdits`.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub description_version: Field<i32>,
    /// Status of the issue's team. Reopening an issue in a completed cycle moves it to the active or next cycle.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub status: Field<Ref>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub priority: Field<Priority>,
    /// Person the issue waits on (triggers notification). Leave unset for agent-owned work; use `status` instead.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub assignee: Field<Option<Ref>>,
    /// Non-trashed issue in any team that is not a descendant of this issue.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub parent: Field<Option<Ref>>,
    /// Changing `project` clears `milestone` unless `milestone` is also set.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub project: Field<Option<Ref>>,
    /// Milestone of the issue's project (may be paired with `project` in the same request).
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub milestone: Field<Option<Ref>>,
    /// Non-completed cycle number within the team, `active`, or `next`.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub cycle: Field<Option<Ref>>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = Option<Date>))]
    pub due_date: Field<Option<Date>>,
    /// Range 0 to 1000.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = Option<i32>, minimum = 0, maximum = 1000))]
    pub estimate: Field<Option<i32>>,
    /// Place immediately after this issue in manual order (`null` places first). Mutually exclusive with `rankBefore`.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub rank_after: Field<Option<Ref>>,
    /// Place immediately before this issue in manual order (`null` places last). Mutually exclusive with `rankAfter`.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub rank_before: Field<Option<Ref>>,
    /// Replaces all labels. Applied before `addLabels`, then `removeLabels`, if combined.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = Vec<Ref>, max_items = 50))]
    pub labels: Field<Vec<Ref>>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = Vec<Ref>, max_items = 50))]
    pub add_labels: Field<Vec<Ref>>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = Vec<Ref>, max_items = 50))]
    pub remove_labels: Field<Vec<Ref>>,
    #[serde(default, skip_serializing_if = "Expect::is_empty")]
    pub expect: Expect,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({ "into": "ENG-2" })))]
pub struct MergeIssue {
    /// Target issue that survives the merge.
    pub into: Ref,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::IntoParams))]
#[cfg_attr(feature = "schema", into_params(parameter_in = Query))]
pub struct IssueQuery {
    /// Space-separated conjunction (`or` for alternatives): `assignee:me status:Todo,"In Review" -label:bug updated:>-7d login`.
    /// `field:none` matches empty values; bare words match titles.
    /// Fields: key, team, status, category, priority, assignee, creator, by, read, label,
    /// parent, project, milestone, cycle, blocked, blocking, link (URL or host such as `github.com`),
    /// created, updated, completed, closed, due, estimate, trashed.
    /// `read:no` matches issues whose current title or description no person has marked as read.
    #[cfg_attr(feature = "schema", param(example = "team:ENG priority:high login"))]
    pub filter: Option<String>,
    /// Saved view to apply; uses the view's sort when `sort` is omitted.
    pub view: Option<Ref>,
    /// Default: `-updated`.
    #[cfg_attr(feature = "schema", param(inline))]
    pub sort: Option<Sort>,
    /// Default: 50 (range 1 to 200).
    #[cfg_attr(feature = "schema", param(minimum = 1, maximum = 200))]
    pub limit: Option<u32>,
    /// `nextCursor` from the previous page.
    pub cursor: Option<String>,
}

impl Issue {
    /// Fields omitted from list responses unless explicitly requested via `fields`.
    pub const ONLY_ALONE: &'static [&'static str] = &[
        "description",
        "subIssues",
        "blocks",
        "blockedBy",
        "duplicateOf",
        "duplicatedBy",
        "related",
        "similar",
    ];

    pub fn list(query: &IssueQuery) -> Call<Page<Self>> {
        Call::get(["issues"]).query(query)
    }

    pub fn get(issue: &Ref) -> Call<Self> {
        Call::get(["issues", issue.as_str()])
    }

    pub fn create(new: &NewIssue) -> Call<Self> {
        Call::post(["issues"], new)
    }

    pub fn update(issue: &Ref, patch: &IssuePatch) -> Call<Self> {
        Call::patch(["issues", issue.as_str()], patch)
    }

    /// Takes the issue to work on it, unless somebody has it.
    pub fn claim(issue: &Ref) -> Call<Self> {
        Call::new(Method::Post, ["issues", issue.as_str(), "claim"])
    }

    pub fn trash(issue: &Ref) -> Call<()> {
        Call::delete(["issues", issue.as_str()])
    }

    pub fn merge(issue: &Ref, merge: &MergeIssue) -> Call<Self> {
        Call::post(["issues", issue.as_str(), "merge"], merge)
    }

    pub fn restore(issue: &Ref) -> Call<Self> {
        Call::new(Method::Post, ["issues", issue.as_str(), "restore"])
    }
}

/// Issue list ordering. Ties break by `id` in the sort direction; empty dates and estimates sort last in both directions.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, VariantArray,
)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum Sort {
    #[default]
    #[serde(rename = "-updated")]
    UpdatedDown,
    #[serde(rename = "updated")]
    Updated,
    #[serde(rename = "-created")]
    CreatedDown,
    #[serde(rename = "created")]
    Created,
    #[serde(rename = "-completed")]
    CompletedDown,
    #[serde(rename = "completed")]
    Completed,
    #[serde(rename = "-due")]
    DueDown,
    #[serde(rename = "due")]
    Due,
    /// Urgent first, none last.
    #[serde(rename = "priority")]
    Priority,
    #[serde(rename = "-priority")]
    PriorityDown,
    #[serde(rename = "estimate")]
    Estimate,
    #[serde(rename = "-estimate")]
    EstimateDown,
    /// The manual order.
    #[serde(rename = "rank")]
    Rank,
    #[serde(rename = "-rank")]
    RankDown,
}

impl Sort {
    pub fn name(self) -> String {
        name_of(self)
    }

    pub fn compare(self, a: &IssueRow, b: &IssueRow) -> Ordering {
        let ties = if self.is_down() {
            b.id.cmp(&a.id)
        } else {
            a.id.cmp(&b.id)
        };
        self.rank(a).cmp(&self.rank(b)).then(ties)
    }

    /// Descending sorts also invert `id` tie-breaking so a backward index scan matches the order.
    pub const fn is_down(self) -> bool {
        matches!(
            self,
            Self::UpdatedDown
                | Self::CreatedDown
                | Self::CompletedDown
                | Self::DueDown
                | Self::PriorityDown
                | Self::EstimateDown
                | Self::RankDown
        )
    }

    /// Projects an issue onto a single `i64` sort key; sorting keys avoids per-comparison row lookups at 100k rows.
    pub fn rank(self, issue: &IssueRow) -> i64 {
        // PostgreSQL stores timestamps at microsecond precision.
        let time = |at: Timestamp| at.as_microsecond();
        let day = |day: Date| i64::from(day.year()) * 400 + i64::from(day.day_of_year());
        match self {
            Self::Updated => time(issue.updated_at),
            Self::UpdatedDown => -time(issue.updated_at),
            Self::Created => time(issue.created_at),
            Self::CreatedDown => -time(issue.created_at),
            Self::Completed => issue.times.completed_at.map_or(i64::MAX, time),
            Self::CompletedDown => issue.times.completed_at.map_or(i64::MAX, |at| -time(at)),
            Self::Due => issue.due_date.map_or(i64::MAX, day),
            Self::DueDown => issue.due_date.map_or(i64::MAX, |date| -day(date)),
            Self::Priority => issue.priority as i64,
            Self::PriorityDown => -(issue.priority as i64),
            Self::Estimate => issue.estimate.map_or(i64::MAX, i64::from),
            Self::EstimateDown => issue.estimate.map_or(i64::MAX, |size| -i64::from(size)),
            Self::Rank => issue.rank,
            Self::RankDown => -issue.rank,
        }
    }
}
