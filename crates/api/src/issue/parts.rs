use serde::{Deserialize, Serialize};

use super::Issue;
use crate::problem::{name_of, open_enum};
use crate::{Call, Category, Comment, File, IssueId, LabelId, Link, Problem, ProblemType, Ref};

/// Auxiliary issue lists stored in separate tables and loaded by `store::issue::add_parts` of `topos-server`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Parts {
    /// Sorted by ID.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub label_ids: Vec<LabelId>,
    /// Directed from this issue (each relation appears on both endpoints), sorted.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub relations: Vec<(RelationType, IssueId)>,
    /// Normalized URLs, sorted, kept on the row for in-memory filtering.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<String>,
}

impl Parts {
    pub fn related(&self, how: RelationType) -> impl Iterator<Item = IssueId> {
        let mine = self.relations.iter().filter(move |(kind, _)| *kind == how);
        mine.map(|(_, issue)| *issue)
    }
}

/// Directed relation from the subject issue to the target issue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "sqlx",
    derive(sqlx::Type),
    sqlx(type_name = "text", rename_all = "snake_case")
)]
pub enum RelationType {
    Blocks,
    BlockedBy,
    DuplicateOf,
    DuplicatedBy,
    Related,
}

impl RelationType {
    pub const ALL: [Self; 5] = [
        Self::BlockedBy,
        Self::Blocks,
        Self::DuplicateOf,
        Self::DuplicatedBy,
        Self::Related,
    ];

    pub fn named(word: &str) -> Result<Self, Problem> {
        let mut all = Self::ALL.into_iter();
        let found = all.find(|kind| name_of(kind) == word.to_lowercase());
        found.ok_or_else(|| Problem {
            candidates: Self::ALL.iter().map(name_of).collect(),
            ..Problem::new(ProblemType::NotFound, format!("No relation \"{word}\"."))
        })
    }

    pub fn add(self, issue: &Ref, other: &Ref) -> Call<Issue> {
        Call::put(self.path(issue, other).iter().map(String::as_str))
    }

    pub fn remove(self, issue: &Ref, other: &Ref) -> Call<Issue> {
        Call::delete(self.path(issue, other).iter().map(String::as_str))
    }

    fn path(self, issue: &Ref, other: &Ref) -> [String; 5] {
        let (issue, other) = (issue.to_string(), other.to_string());
        [
            "issues".into(),
            issue,
            "relations".into(),
            name_of(self),
            other,
        ]
    }
}

/// Full issue payload with followers, adjacent issues, links, files, and initial comments.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct IssueContext {
    #[serde(flatten)]
    pub issue: Issue,
    /// Usernames notified on comments and closure.
    pub followers: Vec<String>,
    /// Parent, relations, and non-trashed sub-issues. An issue in multiple roles appears once per
    /// role; trashed parents and related issues have `trashed: true`.
    pub issues: Vec<RelatedIssue>,
    pub links: Vec<Link>,
    /// Files referenced in current or prior descriptions and comments, oldest first.
    pub files: Vec<File>,
    /// Up to the first 200 comments, oldest first.
    pub comments: Vec<Comment>,
    /// Pass to `GET /issues/{issue}/comments` as `cursor` if more comments exist; `null` when complete.
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct RelatedIssue {
    /// Relation from the requested issue to this one (for example, `blocked_by` or `parent`).
    pub r#type: IssueRelationKind,
    pub key: String,
    pub title: String,
    pub status: String,
    pub category: Category,
    /// True if in the trash (inactive for blocking and parent hierarchy).
    pub trashed: bool,
}

open_enum!(IssueRelationKind {
    Parent,
    BlockedBy,
    Blocks,
    DuplicateOf,
    DuplicatedBy,
    Related,
    SubIssue,
});

impl From<RelationType> for IssueRelationKind {
    fn from(relation: RelationType) -> Self {
        match relation {
            RelationType::Blocks => Self::Blocks,
            RelationType::BlockedBy => Self::BlockedBy,
            RelationType::DuplicateOf => Self::DuplicateOf,
            RelationType::DuplicatedBy => Self::DuplicatedBy,
            RelationType::Related => Self::Related,
        }
    }
}

impl IssueContext {
    pub fn get(issue: &Ref) -> Call<Self> {
        Call::get(["issues", issue.as_str(), "context"])
    }
}
