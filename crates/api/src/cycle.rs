use jiff::civil::Date;
use serde::{Deserialize, Serialize};

use crate::{Call, CycleId, Page, Progress, Ref};

/// Team time box managed automatically from the team's `CycleSchedule`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Cycle {
    pub id: CycleId,
    /// Team key.
    pub team: String,
    /// 1-based sequence number within the team.
    pub number: i32,
    pub state: CycleState,
    /// First day, in the schedule's time zone.
    pub starts_on: Date,
    /// Inclusive last day, in the schedule's time zone.
    pub ends_on: Date,
    /// Issue counts. Completed cycles keep the snapshot from closing, before open issues rolled over.
    // `None` in `Names` until closed; the browser computes live counts from its rows.
    pub progress: Option<Progress>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "sqlx",
    derive(sqlx::Type),
    sqlx(type_name = "text", rename_all = "lowercase")
)]
pub enum CycleState {
    Upcoming,
    Active,
    Completed,
}

/// Contiguous cycle cadence for a team.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct CycleSchedule {
    /// Duration of each cycle in weeks (range 1 to 8).
    #[cfg_attr(feature = "schema", schema(minimum = 1, maximum = 8))]
    pub weeks: u8,
    /// Anchor start date; subsequent cycles follow at whole-cycle intervals.
    /// Changing the schedule ends any active cycle the day before the next start.
    pub starts_on: Date,
    /// IANA time zone name, such as `Europe/Berlin`.
    pub time_zone: String,
}

impl Cycle {
    pub fn list(team: &Ref) -> Call<Page<Self>> {
        Call::get(["teams", team.as_str(), "cycles"])
    }

    pub fn get(team: &Ref, cycle: &Ref) -> Call<Self> {
        Call::get(["teams", team.as_str(), "cycles", cycle.as_str()])
    }
}
