use jiff::Timestamp;
use jiff::civil::Date;
use serde::{Deserialize, Serialize};

use crate::{
    Actor, Call, Category, DescriptionVersion, Expect, Field, Markdown, MilestoneId, Name, Page,
    Position, ProjectId, Ref, TextEdit,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    /// Manual status; never changed automatically.
    pub status: ProjectStatus,
    /// Lead's username.
    pub lead: Option<String>,
    /// Team keys participating in this project; assigning an issue from another team adds that team.
    pub teams: Vec<String>,
    pub start_date: Option<Date>,
    pub target_date: Option<Date>,
    /// Ordered by position; omitted from list responses. Modify via milestone endpoints.
    #[serde(default)]
    pub milestones: Vec<Milestone>,
    /// Markdown; omitted from list responses unless requested via `fields`.
    #[serde(default)]
    pub description: Option<String>,
    /// Starts at 1 and increments on each description change.
    pub description_version: i32,
    // `None` in `Names`; the browser computes live counts from its rows.
    pub progress: Option<Progress>,
    pub created_by: Actor,
    pub created_at: Timestamp,
    /// Updated on project edits only (not on issue or milestone changes).
    pub updated_at: Timestamp,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "sqlx",
    derive(sqlx::Type),
    sqlx(type_name = "text", rename_all = "lowercase")
)]
pub enum ProjectStatus {
    #[default]
    Backlog,
    Planned,
    Started,
    Paused,
    Completed,
    Canceled,
}

/// How many issues are in each category.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Progress {
    pub backlog: i64,
    pub unstarted: i64,
    pub started: i64,
    pub completed: i64,
    pub canceled: i64,
}

impl Progress {
    pub fn add(&mut self, category: Category, issues: i64) {
        *match category {
            Category::Backlog => &mut self.backlog,
            Category::Unstarted => &mut self.unstarted,
            Category::Started => &mut self.started,
            Category::Completed => &mut self.completed,
            Category::Canceled => &mut self.canceled,
        } += issues;
    }

    /// Non-canceled issue count (excludes `canceled`).
    pub fn total(&self) -> i64 {
        self.backlog + self.unstarted + self.started + self.completed
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Milestone {
    pub id: MilestoneId,
    /// Project name.
    pub project: String,
    pub name: String,
    pub target_date: Option<Date>,
    /// 0-based order within the project.
    pub position: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({
    "name": "Faster search", "teams": ["ENG"], "status": "planned", "lead": "me",
    "targetDate": "2027-03-01", "description": "Results in 100 ms."
})))]
pub struct NewProject {
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub id: Field<ProjectId>,
    pub name: Name,
    /// At least one team key.
    pub teams: Vec<Ref>,
    /// Default: `backlog`.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub status: Field<ProjectStatus>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub lead: Field<Option<Ref>>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = Option<Date>))]
    pub start_date: Field<Option<Date>>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = Option<Date>))]
    pub target_date: Field<Option<Date>>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub description: Field<Option<Markdown>>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({
    "status": "started", "lead": "me", "expect": { "lead": null }
})))]
pub struct ProjectPatch {
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub name: Field<Name>,
    /// Replaces all teams; teams with issues in this project cannot be removed.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub teams: Field<Vec<Ref>>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub status: Field<ProjectStatus>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub lead: Field<Option<Ref>>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = Option<Date>))]
    pub start_date: Field<Option<Date>>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = Option<Date>))]
    pub target_date: Field<Option<Date>>,
    /// Requires `descriptionVersion` when replacing non-empty text.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub description: Field<Option<Markdown>>,
    /// Atomic ordered search-and-replace edits (1 to 50). Mutually exclusive with `description`.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = Vec<TextEdit>, min_items = 1, max_items = 50))]
    pub description_edits: Field<Vec<TextEdit>>,
    /// Required with `description` when replacing existing text; optimistic lock with `descriptionEdits`.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub description_version: Field<i32>,
    #[serde(default, skip_serializing_if = "Expect::is_empty")]
    pub expect: Expect,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({ "name": "Launch", "targetDate": "2027-02-01" })))]
pub struct NewMilestone {
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub id: Field<MilestoneId>,
    pub name: Name,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = Option<Date>))]
    pub target_date: Field<Option<Date>>,
    /// Appends at the end when omitted.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub position: Field<Position>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({ "name": "First users", "position": 0 })))]
pub struct MilestonePatch {
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub name: Field<Name>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    #[cfg_attr(feature = "schema", schema(value_type = Option<Date>))]
    pub target_date: Field<Option<Date>>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub position: Field<Position>,
    #[serde(default, skip_serializing_if = "Expect::is_empty")]
    pub expect: Expect,
}

impl Project {
    pub const fn goes_on(&self) -> bool {
        use ProjectStatus::{Canceled, Completed};
        !matches!(self.status, Completed | Canceled)
    }

    pub const ONLY_ALONE: &'static [&'static str] = &["description", "milestones"];

    pub fn list() -> Call<Page<Self>> {
        Call::get(["projects"])
    }

    pub fn get(project: &Ref) -> Call<Self> {
        Call::get(["projects", project.as_str()])
    }

    pub fn create(new: &NewProject) -> Call<Self> {
        Call::post(["projects"], new)
    }

    pub fn update(project: &Ref, patch: &ProjectPatch) -> Call<Self> {
        Call::patch(["projects", project.as_str()], patch)
    }

    pub fn delete(project: &Ref) -> Call<()> {
        Call::delete(["projects", project.as_str()])
    }

    pub fn description_versions(project: &Ref) -> Call<Page<DescriptionVersion>> {
        Call::get(["projects", project.as_str(), "description-versions"])
    }

    pub fn description_version(project: &Ref, version: &Ref) -> Call<DescriptionVersion> {
        let path = [
            "projects",
            project.as_str(),
            "description-versions",
            version.as_str(),
        ];
        Call::get(path)
    }
}

impl Milestone {
    pub fn list(project: &Ref) -> Call<Page<Self>> {
        Call::get(["projects", project.as_str(), "milestones"])
    }

    pub fn create(project: &Ref, new: &NewMilestone) -> Call<Self> {
        Call::post(["projects", project.as_str(), "milestones"], new)
    }

    pub fn update(project: &Ref, milestone: &Ref, patch: &MilestonePatch) -> Call<Self> {
        Call::patch(Self::path(project, milestone), patch)
    }

    pub fn delete(project: &Ref, milestone: &Ref) -> Call<()> {
        Call::delete(Self::path(project, milestone))
    }

    fn path<'a>(project: &'a Ref, milestone: &'a Ref) -> [&'a str; 4] {
        [
            "projects",
            project.as_str(),
            "milestones",
            milestone.as_str(),
        ]
    }
}
