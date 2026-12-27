use jiff::Timestamp;
use jiff::civil::Date;
use serde::{Deserialize, Serialize};

use super::{Author, address, no_id, stored};
use crate::{
    Cycle, CycleId, Field, Markdown, Milestone, Names, NewMilestone, NewProject, Problem, Progress,
    Project, ProjectId,
};

/// Existing projects are not modified, except to add missing milestones.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ImportProject {
    /// Must include `id` for idempotent re-runs. `lead` may be a former member.
    pub project: NewProject,
    /// Ordered by position.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub milestones: Vec<NewMilestone>,
    /// Default: 1 (minimum 1).
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = i32, minimum = 1))]
    pub description_version: Field<i32>,
    pub author: Author,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ImportCycle {
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub id: Field<CycleId>,
    #[cfg_attr(feature = "schema", schema(minimum = 1))]
    pub number: i32,
    pub starts_on: Date,
    pub ends_on: Date,
    /// Closing snapshot for completed cycles only.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = Progress))]
    pub progress: Field<Progress>,
}

impl ImportProject {
    pub fn id(&self) -> Result<ProjectId, Problem> {
        self.project.id.0.ok_or_else(|| no_id("project.id"))
    }

    pub fn of(project: Project, names: &Names) -> Self {
        let Project {
            id,
            name,
            status,
            lead,
            teams,
            start_date,
            target_date,
            milestones,
            description,
            description_version,
            progress: _,
            created_by,
            created_at,
            updated_at,
        } = project;
        Self {
            project: NewProject {
                id: Field(Some(id)),
                name: stored(name),
                teams: teams.into_iter().map(Into::into).collect(),
                status: Field(Some(status)),
                lead: Field(lead.map(|lead| Some(address(&lead, names)))),
                start_date: Field(start_date.map(Some)),
                target_date: Field(target_date.map(Some)),
                description: Field(description.map(|text| Some(Markdown(text)))),
            },
            milestones: milestones.into_iter().map(NewMilestone::from).collect(),
            description_version: Field(Some(description_version)),
            author: Author::of(created_by, names),
            created_at,
            updated_at,
        }
    }
}

impl From<Milestone> for NewMilestone {
    fn from(milestone: Milestone) -> Self {
        let Milestone {
            id,
            project: _,
            name,
            target_date,
            position: _,
        } = milestone;
        Self {
            id: Field(Some(id)),
            name: stored(name),
            target_date: Field(target_date.map(Some)),
            position: Field(None),
        }
    }
}

impl From<Cycle> for ImportCycle {
    fn from(cycle: Cycle) -> Self {
        let Cycle {
            id,
            team: _,
            number,
            state: _,
            starts_on,
            ends_on,
            progress,
        } = cycle;
        Self {
            id: Field(Some(id)),
            number,
            starts_on,
            ends_on,
            progress: Field(progress),
        }
    }
}
