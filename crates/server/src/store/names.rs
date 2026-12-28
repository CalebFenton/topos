use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, PoisonError};

use sqlx::types::Json;
use topos_api::{
    Actor, Category, Color, Cycle, CycleId, CycleState, GroupBy, Label, LabelId, Layout, Milestone,
    MilestoneId, Names, Project, ProjectId, ProjectStatus, Role, Sort, Status, StatusId, Team,
    TeamId, User, UserId, View, ViewId,
};

use crate::store::cycle::{ProgressColumn, ScheduleColumn};
use crate::store::tx::{CachedNames, Tx};
use crate::store::{Error, workspace};

/// Loads all non-issue workspace metadata, reusing the `names_seq` cache when unchanged.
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
    let names = read(tx).await?;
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

/// The statements agree with each other: a read has one snapshot, and a write the lock of the
/// workspace.
async fn read(tx: &mut Tx) -> Result<Names, Error> {
    let team_keys = sqlx::query!(r#"select team_id as "team: TeamId", key from team_keys"#)
        .fetch_all(&mut *tx.db)
        .await?;
    let labels = sqlx::query_as!(
        Label,
        r#"select id as "id: LabelId", name, color as "color: Color"
           from labels order by lower(name), id"#
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let views = sqlx::query!(
        r#"select id as "id: ViewId", name, filter, to_json(sort) as "sort!: Json<Sort>",
                  group_by as "group_by: GroupBy", layout as "layout: Layout"
           from views order by lower(name), id"#
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let users = sqlx::query_as!(
        User,
        r#"select m.id as "id: UserId", m.username, m.name, u.email, m.role as "role: Role",
                  m.removed_at is null as "active!", m.email_notifications as mail
           from members m join users u on u.id = m.id order by lower(m.username), m.id"#
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let usernames = sqlx::query!(r#"select user_id as "user: UserId", username from usernames"#)
        .fetch_all(&mut *tx.db)
        .await?;
    let views = views.into_iter().map(|view| View {
        id: view.id,
        name: view.name,
        filter: view.filter,
        sort: view.sort.0,
        group_by: view.group_by,
        layout: view.layout,
    });
    Ok(Names {
        me: None,
        workspace: workspace::get(tx).await?,
        teams: teams(tx).await?,
        team_keys: team_keys.into_iter().map(|k| (k.team, k.key)).collect(),
        labels,
        views: views.collect(),
        projects: projects(tx).await?,
        cycles: cycles(tx).await?,
        users,
        usernames: usernames
            .into_iter()
            .map(|n| (n.user, n.username))
            .collect(),
    })
}

async fn teams(tx: &mut Tx) -> Result<Vec<Team>, Error> {
    let statuses = sqlx::query!(
        r#"select team_id as "team: TeamId", id as "id: StatusId", name,
                  category as "category: Category", position, color as "color: Color", review
           from statuses order by position"#
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let mut statuses = grouped(statuses.into_iter().map(|status| {
        let of = Status {
            id: status.id,
            name: status.name,
            category: status.category,
            position: status.position,
            color: status.color,
            review: status.review,
        };
        (status.team, of)
    }));
    let teams = sqlx::query!(
        r#"select t.id as "id: TeamId", t.key, t.name, d.name as default_status,
                  t.cycles as "cycles: Json<ScheduleColumn>"
           from teams t join statuses d on d.id = t.default_status_id order by t.key"#
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let teams = teams.into_iter().map(|team| Team {
        id: team.id,
        key: team.key,
        name: team.name,
        default_status: team.default_status,
        cycles: team.cycles.map(|Json(column)| column.into()),
        statuses: statuses.remove(&team.id).unwrap_or_default(),
    });
    Ok(teams.collect())
}

async fn projects(tx: &mut Tx) -> Result<Vec<Project>, Error> {
    let milestones = sqlx::query!(
        r#"select m.project_id as "project_id: ProjectId", m.id as "id: MilestoneId",
                  p.name as project, m.name, m.target_date, m.position
           from milestones m join projects p on p.id = m.project_id order by m.position"#
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let mut milestones = grouped(milestones.into_iter().map(|milestone| {
        let of = Milestone {
            id: milestone.id,
            project: milestone.project,
            name: milestone.name,
            target_date: milestone.target_date.map(jiff_sqlx::Date::to_jiff),
            position: milestone.position,
        };
        (milestone.project_id, of)
    }));
    let projects = sqlx::query!(
        r#"select p.id as "id: ProjectId", p.name, p.description_version,
                  p.status as "status: ProjectStatus", p.start_date, p.target_date,
                  p.created_at, p.updated_at, lead.username as "lead?",
                  creator.username as "creator?", p.created_by_is_agent, p.created_by_client,
                  array(select t.key from project_teams pt join teams t on t.id = pt.team_id
                        where pt.project_id = p.id order by t.key) as "teams!"
           from projects p left join members lead on lead.id = p.lead_id
           left join members creator on creator.id = p.created_by_user_id
           order by lower(p.name), p.id"#
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let projects = projects.into_iter().map(|project| Project {
        id: project.id,
        name: project.name,
        status: project.status,
        lead: project.lead,
        teams: project.teams,
        start_date: project.start_date.map(jiff_sqlx::Date::to_jiff),
        target_date: project.target_date.map(jiff_sqlx::Date::to_jiff),
        milestones: milestones.remove(&project.id).unwrap_or_default(),
        description: None,
        description_version: project.description_version,
        progress: None,
        created_by: Actor {
            user: project.creator,
            agent: project.created_by_is_agent,
            client: project.created_by_client,
        },
        created_at: project.created_at.to_jiff(),
        updated_at: project.updated_at.to_jiff(),
    });
    Ok(projects.collect())
}

async fn cycles(tx: &mut Tx) -> Result<Vec<Cycle>, Error> {
    let cycles = sqlx::query!(
        r#"select c.id as "id: CycleId", t.key as team, c.number, c.state as "state: CycleState",
                  c.starts_on, c.ends_on, c.progress as "progress: Json<ProgressColumn>"
           from cycles c join teams t on t.id = c.team_id order by t.key, c.number"#
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let cycles = cycles.into_iter().map(|cycle| Cycle {
        id: cycle.id,
        team: cycle.team,
        number: cycle.number,
        state: cycle.state,
        starts_on: cycle.starts_on.to_jiff(),
        ends_on: cycle.ends_on.to_jiff(),
        progress: cycle.progress.map(|Json(column)| column.into()),
    });
    Ok(cycles.collect())
}

/// The parts of each object, in the order of `parts`.
fn grouped<K: Eq + Hash, V>(parts: impl Iterator<Item = (K, V)>) -> HashMap<K, Vec<V>> {
    let mut groups = HashMap::<_, Vec<_>>::new();
    for (of, part) in parts {
        groups.entry(of).or_default().push(part);
    }
    groups
}
