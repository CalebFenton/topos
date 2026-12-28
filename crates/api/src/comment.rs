use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::{Actor, Call, CommentId, Expect, Field, Method, Page, Ref};

/// Identified by `id` (comments have no handle).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Comment {
    pub id: CommentId,
    /// Issue key.
    pub issue: String,
    /// Markdown, stored as written.
    pub body: String,
    /// Starts at 1 and increments on each edit. Pass in `expect` to guard against concurrent edits.
    pub version: i32,
    /// Usernames mentioned with `@`; unknown names notify nobody.
    #[serde(default)]
    pub mentions: Vec<String>,
    pub created_by: Actor,
    pub created_at: Timestamp,
    /// Who wrote the present text, when that was an edit (`version` above 1). `null` when
    /// Topos has no record of that edit, such as one made in another tracker.
    #[serde(default)]
    pub edited_by: Option<Actor>,
    /// When the present text was written.
    pub updated_at: Timestamp,
    /// Set while in the trash; modify via `DELETE /comments/{comment}` or
    /// `POST /comments/{comment}/restore`.
    #[serde(default)]
    pub trashed_at: Option<Timestamp>,
}

/// Text that an edit of a comment replaced.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct CommentVersion {
    pub version: i32,
    pub actor: Actor,
    pub at: Timestamp,
    /// Omitted from list responses unless requested via `fields`.
    #[serde(default)]
    pub body: String,
}

/// Non-empty Markdown text, stored as written.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(min_length = 1, max_length = 100_000))]
pub struct CommentBody(String);

impl CommentBody {
    pub fn into_inner(self) -> String {
        self.0
    }
}

impl TryFrom<String> for CommentBody {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        if text.trim().is_empty() {
            return Err("It is empty.".to_owned());
        }
        Ok(Self(text))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({
    "body": "Fails only when the reset link is opened twice. The first click works."
})))]
pub struct NewComment {
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub id: Field<CommentId>,
    pub body: CommentBody,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({
    "body": "Fails on the second click of a reset link.", "expect": { "version": 3 }
})))]
pub struct CommentPatch {
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub body: Field<CommentBody>,
    #[serde(default, skip_serializing_if = "Expect::is_empty")]
    pub expect: Expect,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::IntoParams))]
#[cfg_attr(feature = "schema", into_params(parameter_in = Query))]
pub struct CommentQuery {
    /// Default: 50 (range 1 to 200).
    #[cfg_attr(feature = "schema", param(minimum = 1, maximum = 200))]
    pub limit: Option<u32>,
    /// `next_cursor` from the previous page.
    pub cursor: Option<String>,
}

impl Comment {
    pub fn list(issue: &Ref, query: &CommentQuery) -> Call<Page<Self>> {
        Call::get(["issues", issue.as_str(), "comments"]).query(query)
    }

    pub fn create(issue: &Ref, new: &NewComment) -> Call<Self> {
        Call::post(["issues", issue.as_str(), "comments"], new)
    }

    pub fn get(comment: &Ref) -> Call<Self> {
        Call::get(["comments", comment.as_str()])
    }

    pub fn update(comment: &Ref, patch: &CommentPatch) -> Call<Self> {
        Call::patch(["comments", comment.as_str()], patch)
    }

    pub fn delete(comment: &Ref) -> Call<()> {
        Call::delete(["comments", comment.as_str()])
    }

    pub fn restore(comment: &Ref) -> Call<Self> {
        Call::new(Method::Post, ["comments", comment.as_str(), "restore"])
    }
}

impl CommentVersion {
    pub const ONLY_ALONE: &'static [&'static str] = &["body"];

    pub fn list(comment: &Ref) -> Call<Page<Self>> {
        Call::get(["comments", comment.as_str(), "versions"])
    }

    pub fn get(comment: &Ref, version: &Ref) -> Call<Self> {
        Call::get(["comments", comment.as_str(), "versions", version.as_str()])
    }
}
