use std::sync::{Arc, PoisonError};

use jiff::Timestamp;
use jiff::civil::Date;
use serde::Deserialize;
use sqlx::types::Json;
use topos_api::{
    Actor, Category, Color, Cycle, CycleId, CycleState, GroupBy, Label, LabelId, Layout, Milestone,
    MilestoneId, Names, Project, ProjectId, ProjectStatus, Role, Sort, Status, StatusId, Team,
    TeamId, User, UserId, View, ViewId, Workspace, WorkspaceId,
};

use crate::store::Error;
use crate::store::cycle::{ProgressColumn, ScheduleColumn};
use crate::store::tx::{CachedNames, Tx};

/// Loads all non-issue workspace metadata in one query, reusing the `names_seq`
/// cache when unchanged. Uses `json` rather than `jsonb` (~3x faster), which
/// preserves duplicate object keys instead of deduplicating them: do not shadow
/// column names in subqueries.
///
/// The keys are those of the row types below and not of the public ones, so that neither a renamed
/// column nor a renamed field of the API can leave a value out: a key that no field has is an error.
pub async fn load(tx: &mut Tx) -> Result<Names, Error> {
    let (workspace, me) = (tx.caller.workspace, tx.caller.user);
    let cached = tx.cached_names.take();
    if let Some(CachedNames { seq, cache, .. }) = &cached {
        let cache = cache.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, names)) = cache.get(&workspace).filter(|(at, _)| at == seq) {
            let names = Names::clone(names);
            return Ok(Names { me, ..names });
        }
    }
    let Json(rows) = sqlx::query_scalar!(
        r#"select json_build_object(
             'workspace', (select json_build_object('id', w.id, 'slug', w.slug, 'name', w.name)
               from workspaces w),
             'teams', (select coalesce(json_agg(r order by r.key), '[]') from (
               select t.id, t.key, t.name, t.cycles, d.name as default_status,
                 (select json_agg(s order by s.position) from (
                    select id, name, category, position, color, review
                    from statuses where team_id = t.id) s) as statuses
               from teams t join statuses d on d.id = t.default_status_id) r),
             'team_keys', (select coalesce(json_agg(json_build_array(k.team_id, k.key)), '[]')
               from team_keys k),
             'labels', (select coalesce(json_agg(l order by lower(l.name), l.id), '[]')
               from (select id, name, color from labels) l),
             'views', (select coalesce(json_agg(v order by lower(v.name), v.id), '[]')
               from (select id, name, filter, sort, group_by, layout from views) v),
             'projects', (select coalesce(json_agg(r order by lower(r.name), r.id), '[]') from (
               select p.id, p.name, p.description_version, p.status, p.start_date, p.target_date,
                 p.created_at, p.updated_at, lead.username as lead,
                 creator.username as created_by_username, p.created_by_is_agent,
                 p.created_by_client,
                 (select json_agg(t.key order by t.key)
                  from project_teams pt join teams t on t.id = pt.team_id
                  where pt.project_id = p.id) as teams,
                 (select coalesce(json_agg(m order by m.position), '[]') from (
                    select id, name, target_date, position
                    from milestones where project_id = p.id) m) as milestones
               from projects p left join members lead on lead.id = p.lead_id
               left join members creator on creator.id = p.created_by_user_id) r),
             'cycles', (select coalesce(json_agg(r order by r.team, r.number), '[]') from (
               select c.id, t.key as team, c.number, c.state, c.starts_on, c.ends_on, c.progress
               from cycles c join teams t on t.id = c.team_id) r),
             'members', (select coalesce(json_agg(r order by lower(r.username), r.id), '[]') from (
               select m.id, m.username, m.name, u.email, m.role, m.removed_at, m.email_notifications
               from members m join users u on u.id = m.id) r),
             'usernames', (select coalesce(json_agg(json_build_array(n.user_id, n.username)), '[]')
               from usernames n)
           ) as "names!: Json<NamesRow>""#
    )
    .fetch_one(&mut *tx.db)
    .await?;
    let names = Names::from(rows);
    if let Some(CachedNames {
        seq,
        cache,
        may_fill: true,
    }) = cached
    {
        let mut cache = cache.lock().unwrap_or_else(PoisonError::into_inner);
        // Do not overwrite a newer cached `Names` with an older snapshot.
        if cache.get(&workspace).is_none_or(|(at, _)| *at < seq) {
            cache.insert(workspace, (seq, Arc::new(names.clone())));
        }
    }
    Ok(Names { me, ..names })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NamesRow {
    workspace: WorkspaceRow,
    teams: Vec<TeamRow>,
    team_keys: Vec<(TeamId, String)>,
    labels: Vec<LabelRow>,
    views: Vec<ViewRow>,
    projects: Vec<ProjectRow>,
    cycles: Vec<CycleRow>,
    members: Vec<MemberRow>,
    usernames: Vec<(UserId, String)>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkspaceRow {
    id: WorkspaceId,
    slug: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TeamRow {
    id: TeamId,
    key: String,
    name: String,
    default_status: String,
    cycles: Option<ScheduleColumn>,
    statuses: Vec<StatusRow>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StatusRow {
    id: StatusId,
    name: String,
    category: Category,
    position: i32,
    color: String,
    review: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LabelRow {
    id: LabelId,
    name: String,
    color: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ViewRow {
    id: ViewId,
    name: String,
    filter: String,
    sort: Sort,
    group_by: GroupBy,
    layout: Layout,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectRow {
    id: ProjectId,
    name: String,
    description_version: i32,
    status: ProjectStatus,
    lead: Option<String>,
    teams: Vec<String>,
    start_date: Option<Date>,
    target_date: Option<Date>,
    milestones: Vec<MilestoneRow>,
    created_by_username: Option<String>,
    created_by_is_agent: bool,
    created_by_client: String,
    created_at: Timestamp,
    updated_at: Timestamp,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MilestoneRow {
    id: MilestoneId,
    name: String,
    target_date: Option<Date>,
    position: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CycleRow {
    id: CycleId,
    team: String,
    number: i32,
    state: CycleState,
    starts_on: Date,
    ends_on: Date,
    progress: Option<ProgressColumn>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MemberRow {
    id: UserId,
    username: String,
    name: String,
    email: String,
    role: Role,
    removed_at: Option<Timestamp>,
    email_notifications: bool,
}

impl From<NamesRow> for Names {
    fn from(row: NamesRow) -> Self {
        let WorkspaceRow { id, slug, name } = row.workspace;
        Self {
            me: None,
            workspace: Workspace { id, slug, name },
            teams: row.teams.into_iter().map(Team::from).collect(),
            team_keys: row.team_keys,
            labels: row.labels.into_iter().map(Label::from).collect(),
            views: row.views.into_iter().map(View::from).collect(),
            projects: row.projects.into_iter().map(Project::from).collect(),
            cycles: row.cycles.into_iter().map(Cycle::from).collect(),
            users: row.members.into_iter().map(User::from).collect(),
            usernames: row.usernames,
        }
    }
}

impl From<TeamRow> for Team {
    fn from(row: TeamRow) -> Self {
        let statuses = row.statuses.into_iter().map(|status| Status {
            id: status.id,
            name: status.name,
            category: status.category,
            position: status.position,
            color: Color(status.color),
            review: status.review,
        });
        Self {
            id: row.id,
            key: row.key,
            name: row.name,
            default_status: row.default_status,
            cycles: row.cycles.map(Into::into),
            statuses: statuses.collect(),
        }
    }
}

impl From<LabelRow> for Label {
    fn from(row: LabelRow) -> Self {
        Self {
            id: row.id,
            name: row.name,
            color: Color(row.color),
        }
    }
}

impl From<ViewRow> for View {
    fn from(row: ViewRow) -> Self {
        Self {
            id: row.id,
            name: row.name,
            filter: row.filter,
            sort: row.sort,
            group_by: row.group_by,
            layout: row.layout,
        }
    }
}

impl From<ProjectRow> for Project {
    fn from(row: ProjectRow) -> Self {
        let milestones = row.milestones.into_iter().map(|milestone| Milestone {
            id: milestone.id,
            project: row.name.clone(),
            name: milestone.name,
            target_date: milestone.target_date,
            position: milestone.position,
        });
        Self {
            id: row.id,
            milestones: milestones.collect(),
            name: row.name,
            status: row.status,
            lead: row.lead,
            teams: row.teams,
            start_date: row.start_date,
            target_date: row.target_date,
            description: None,
            description_version: row.description_version,
            progress: None,
            created_by: Actor {
                user: row.created_by_username,
                agent: row.created_by_is_agent,
                client: row.created_by_client,
            },
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

impl From<CycleRow> for Cycle {
    fn from(row: CycleRow) -> Self {
        Self {
            id: row.id,
            team: row.team,
            number: row.number,
            state: row.state,
            starts_on: row.starts_on,
            ends_on: row.ends_on,
            progress: row.progress.map(Into::into),
        }
    }
}

impl From<MemberRow> for User {
    fn from(row: MemberRow) -> Self {
        Self {
            id: row.id,
            username: row.username,
            name: row.name,
            email: row.email,
            role: row.role,
            active: row.removed_at.is_none(),
            mail: row.email_notifications,
        }
    }
}
