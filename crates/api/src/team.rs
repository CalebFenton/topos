use serde::{Deserialize, Serialize};
use strum::VariantArray;

use crate::{
    Call, Color, CycleSchedule, Expect, Field, Name, Page, Ref, StatusId, TeamId, TeamKey,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Team {
    pub id: TeamId,
    /// Issue key prefix, such as `ENG` in `ENG-123`.
    pub key: String,
    pub name: String,
    /// Status name assigned to new issues when none is specified.
    pub default_status: String,
    /// `null` when cycles are disabled for this team.
    #[serde(default)]
    pub cycles: Option<CycleSchedule>,
    /// Ordered by position; omitted from list responses.
    #[serde(default)]
    pub statuses: Vec<Status>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Status {
    pub id: StatusId,
    pub name: String,
    /// Immutable after creation; create another status and move issues instead.
    pub category: Category,
    /// 0-based order within the team.
    pub position: i32,
    pub color: Color,
    /// When true, moving an issue here with an agent token notifies the token's user.
    #[serde(default)]
    pub review: bool,
}

/// Workflow state class; behavior depends on category, never status name.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, VariantArray,
)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "sqlx",
    derive(sqlx::Type),
    sqlx(type_name = "text", rename_all = "lowercase")
)]
pub enum Category {
    Backlog,
    Unstarted,
    Started,
    Completed,
    Canceled,
}

impl Category {
    pub const fn is_open(self) -> bool {
        matches!(self, Self::Backlog | Self::Unstarted | Self::Started)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({ "key": "OPS", "name": "Operations" })))]
pub struct NewTeam {
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub id: Field<TeamId>,
    pub key: TeamKey,
    pub name: Name,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({ "name": "Platform", "default_status": "Todo" })))]
pub struct TeamPatch {
    /// Former keys keep resolving and are never reassigned.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub key: Field<TeamKey>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub name: Field<Name>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub default_status: Field<Ref>,
    /// Sets or updates the cycle schedule (replaces upcoming cycles). `null` closes the active
    /// cycle and removes upcoming ones.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub cycles: Field<Option<CycleSchedule>>,
    #[serde(default, skip_serializing_if = "Expect::is_empty")]
    pub expect: Expect,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({ "name": "Blocked", "category": "started" })))]
pub struct NewStatus {
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub id: Field<StatusId>,
    pub name: Name,
    pub category: Category,
    /// Appends at the end when omitted.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub position: Field<Position>,
    /// Default: `#6b7280`.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub color: Field<Color>,
    /// When true, agent moves to this status notify the token's user. Default: `false`.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub review: Field<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({ "name": "Next", "position": 0 })))]
pub struct StatusPatch {
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub name: Field<Name>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub position: Field<Position>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub color: Field<Color>,
    /// When true, agent moves to this status notify the token's user.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub review: Field<bool>,
    #[serde(default, skip_serializing_if = "Expect::is_empty")]
    pub expect: Expect,
}

/// 0-based index (0 to 1000). Shifts later items by one; values past the end append at the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(minimum = 0, maximum = 1000))]
pub struct Position(pub u32);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::IntoParams))]
#[cfg_attr(feature = "schema", into_params(parameter_in = Query))]
pub struct StatusDelete {
    /// Replacement status in the same team; required when any issue uses the deleted status.
    #[cfg_attr(feature = "schema", param(example = "Todo"))]
    pub move_to: Option<Ref>,
}

impl From<Status> for NewStatus {
    fn from(status: Status) -> Self {
        let Status {
            id,
            name,
            category,
            position: _,
            color,
            review,
        } = status;
        Self {
            id: Field(Some(id)),
            name: name.try_into().expect("a stored name is a valid one"),
            category,
            position: Field(None),
            color: Field(Some(color)),
            review: Field(Some(review)),
        }
    }
}

impl Team {
    pub const ONLY_ALONE: &'static [&'static str] = &["statuses"];

    pub fn first(&self, category: Category) -> Option<&Status> {
        let mut statuses = self.statuses.iter();
        statuses.find(|status| status.category == category)
    }

    pub fn review_status(&self) -> Option<&Status> {
        self.statuses.iter().find(|status| status.review)
    }

    pub fn list() -> Call<Page<Self>> {
        Call::get(["teams"])
    }

    pub fn get(team: &Ref) -> Call<Self> {
        Call::get(["teams", team.as_str()])
    }

    pub fn create(new: &NewTeam) -> Call<Self> {
        Call::post(["teams"], new)
    }

    pub fn update(team: &Ref, patch: &TeamPatch) -> Call<Self> {
        Call::patch(["teams", team.as_str()], patch)
    }
}

impl Status {
    pub fn list(team: &Ref) -> Call<Page<Self>> {
        Call::get(["teams", team.as_str(), "statuses"])
    }

    pub fn create(team: &Ref, new: &NewStatus) -> Call<Self> {
        Call::post(["teams", team.as_str(), "statuses"], new)
    }

    pub fn update(team: &Ref, status: &Ref, patch: &StatusPatch) -> Call<Self> {
        Call::patch(["teams", team.as_str(), "statuses", status.as_str()], patch)
    }

    pub fn delete(team: &Ref, status: &Ref, query: &StatusDelete) -> Call<()> {
        Call::delete(["teams", team.as_str(), "statuses", status.as_str()]).query(query)
    }
}
