use serde::{Deserialize, Serialize};
use strum::VariantArray;

use crate::{Call, Expect, Field, Name, Page, Ref, Sort, ViewId};

/// Workspace-wide saved issue filter and display configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct View {
    pub id: ViewId,
    pub name: String,
    /// Stored verbatim; `me` and `today` evaluate per reader. Stale handles return 422 with candidates.
    pub filter: String,
    pub sort: Sort,
    pub group_by: GroupBy,
    pub layout: Layout,
}

/// List grouping; board layout always groups by status column.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, VariantArray,
)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "sqlx",
    derive(sqlx::Type),
    sqlx(type_name = "text", rename_all = "lowercase")
)]
pub enum GroupBy {
    /// By status name, with active work closest to completion first.
    #[default]
    Status,
    /// By status name in workflow order from backlog to canceled.
    Workflow,
    None,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, VariantArray,
)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "sqlx",
    derive(sqlx::Type),
    sqlx(type_name = "text", rename_all = "lowercase")
)]
pub enum Layout {
    #[default]
    List,
    Board,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({
    "name": "Waiting for review", "filter": "status:\"In Review\"", "sort": "updated"
})))]
pub struct NewView {
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub id: Field<ViewId>,
    pub name: Name,
    /// Filter syntax of `GET /issues`; matches all non-trashed issues when omitted.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub filter: Field<String>,
    /// Default: `priority`.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub sort: Field<Sort>,
    /// Default: `status`.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub group_by: Field<GroupBy>,
    /// Default: `list`.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub layout: Field<Layout>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({ "name": "Review queue", "layout": "board" })))]
pub struct ViewPatch {
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub name: Field<Name>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub filter: Field<String>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub sort: Field<Sort>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub group_by: Field<GroupBy>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub layout: Field<Layout>,
    #[serde(default, skip_serializing_if = "Expect::is_empty")]
    pub expect: Expect,
}

impl View {
    /// Default view sort (`Sort::default()` is `-updated` for API queries, which jumps on background edits).
    pub const SORT: Sort = Sort::Priority;

    pub fn list() -> Call<Page<Self>> {
        Call::get(["views"])
    }

    pub fn create(new: &NewView) -> Call<Self> {
        Call::post(["views"], new)
    }

    pub fn update(view: &Ref, patch: &ViewPatch) -> Call<Self> {
        Call::patch(["views", view.as_str()], patch)
    }

    pub fn delete(view: &Ref) -> Call<()> {
        Call::delete(["views", view.as_str()])
    }
}
