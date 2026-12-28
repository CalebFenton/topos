use sqlx::types::Json;
use topos_api::{
    Category, Color, Name, Names, NewTeam, ObjectKind, Page, Problem, Ref, Status, StatusId, Team,
    TeamId, TeamKey, TeamPatch, UnresolvedRef, UnresolvedRefs,
};
use uuid::Uuid;

use crate::store::change::Logged;
use crate::store::cycle::{self, ScheduleColumn};
use crate::store::page::whole;
use crate::store::tx::{Scope, Tx, WriteTx};
use crate::store::{Error, names};

impl Logged for Team {
    const OBJECT: ObjectKind = ObjectKind::Team;
    const LEFT_OUT: &'static [&'static str] = &["statuses"];

    fn id(&self) -> Uuid {
        self.id.0
    }

    fn handle(&self) -> Option<String> {
        Some(self.key.clone())
    }
}

const STATUSES: [(&str, Category, &str); 6] = [
    ("Backlog", Category::Backlog, "#9ca3af"),
    ("Todo", Category::Unstarted, "#6b7280"),
    ("In Progress", Category::Started, "#f59e0b"),
    ("In Review", Category::Started, "#8b5cf6"),
    ("Done", Category::Completed, "#22c55e"),
    ("Canceled", Category::Canceled, "#ef4444"),
];

const REVIEW: &str = "In Review";

fn standard_statuses() -> Vec<Status> {
    let statuses = STATUSES.iter().zip(0..);
    let statuses = statuses.map(|(&(name, category, color), position)| Status {
        id: StatusId::new(),
        name: name.to_owned(),
        category,
        position,
        color: Color(color.to_owned()),
        review: name == REVIEW,
    });
    statuses.collect()
}

pub(super) const fn scope(team: TeamId) -> Scope {
    Scope {
        team: Some(team),
        previous_team: None,
        issue: None,
    }
}

pub async fn list(tx: &mut Tx) -> Result<Page<Team>, Error> {
    let names = names::load(tx).await?;
    Ok(whole(tx, names.teams))
}

pub async fn get(tx: &mut Tx, team: &Ref) -> Result<Team, Error> {
    let names = names::load(tx).await?;
    Ok(names.team(team).map_err(UnresolvedRef::in_path)?.clone())
}

pub async fn create(tx: &mut WriteTx, new: NewTeam) -> Result<Team, Error> {
    let NewTeam { id, key, name } = new;
    let statuses = standard_statuses();
    let team = Team {
        id: id.0.unwrap_or_else(TeamId::new),
        key: key.into_inner(),
        name: name.into_inner(),
        default_status: statuses[0].name.clone(),
        cycles: None,
        statuses,
    };
    refuse_taken(&names::load(tx).await?, team.id, &team.key)?;
    insert(tx, team).await
}

async fn insert(tx: &mut WriteTx, team: Team) -> Result<Team, Error> {
    let mut statuses = team.statuses.iter();
    let default = statuses.find(|status| status.name == team.default_status);
    let statuses = &team.statuses;
    sqlx::query!(
        "with team as (
           insert into teams (id, key, name, default_status_id) values ($1, $2, $3, $4)
         ), key as (
           insert into team_keys (key, team_id) values ($2, $1)
         )
         insert into statuses (id, team_id, name, category, position, color, review)
         select s.id, $1, s.name, s.category, s.position, s.color, s.review
         from unnest($5::uuid[], $6::text[], $7::text[], $8::int4[], $9::text[], $10::bool[])
           as s(id, name, category, position, color, review)",
        team.id.0,
        team.key,
        team.name,
        default.expect("it is one of the team's").id.0,
        &statuses.iter().map(|s| s.id.0).collect::<Vec<_>>(),
        &statuses.iter().map(|s| s.name.clone()).collect::<Vec<_>>(),
        &statuses.iter().map(|s| s.category).collect::<Vec<_>>() as _,
        &statuses.iter().map(|s| s.position).collect::<Vec<_>>(),
        &statuses
            .iter()
            .map(|s| s.color.0.clone())
            .collect::<Vec<_>>(),
        &statuses.iter().map(|s| s.review).collect::<Vec<_>>(),
    )
    .execute(&mut *tx.db)
    .await?;
    tx.record(scope(team.id), None, Some(&team));
    for status in &team.statuses {
        tx.record(scope(team.id), None, Some(status));
    }
    Ok(team)
}

pub async fn update(tx: &mut WriteTx, team: &Ref, patch: TeamPatch) -> Result<Team, Error> {
    let TeamPatch {
        key,
        name,
        default_status,
        cycles,
        expect,
    } = patch;
    let names = names::load(tx).await?;
    let before = names.team(team).map_err(UnresolvedRef::in_path)?;
    expect.check(before)?;
    let mut unresolved = UnresolvedRefs::default();
    let default_status = default_status.or(before.default_status.as_str().into());
    let found = names.status(before, &default_status);
    let Some(default_status) = unresolved.check("default_status", found) else {
        return Err(unresolved.into_problem().into());
    };
    let after = Team {
        key: key
            .0
            .map_or_else(|| before.key.clone(), TeamKey::into_inner),
        name: name.0.map_or_else(|| before.name.clone(), Name::into_inner),
        default_status: default_status.name.clone(),
        cycles: cycles.or(before.cycles.clone()),
        ..before.clone()
    };
    let new_schedule = after.cycles != before.cycles;
    if let Some(schedule) = after.cycles.as_ref().filter(|_| new_schedule) {
        cycle::check(schedule, tx.now)?;
    }
    refuse_taken(&names, after.id, &after.key)?;
    sqlx::query!(
        "with kept as (
           insert into team_keys (key, team_id) values ($2, $1) on conflict do nothing
         )
         update teams set key = $2, name = $3, default_status_id = $4, cycles = $5 where id = $1",
        after.id.0,
        after.key,
        after.name,
        default_status.id.0,
        after.cycles.as_ref().map(ScheduleColumn::from).map(Json) as _,
    )
    .execute(&mut *tx.db)
    .await?;
    tx.record(scope(after.id), Some(before), Some(&after));
    if new_schedule {
        cycle::turn(tx, after.id, tx.now).await?;
    }
    Ok(after)
}

/// Rejects keys held by another team, including former keys in `team_keys`.
fn refuse_taken(names: &Names, team: TeamId, key: &str) -> Result<(), Problem> {
    let mut keys = names.team_keys.iter();
    match keys.find(|(id, taken)| *id != team && taken == key) {
        Some((_, key)) => Err(Problem::name_taken("team key", key.clone())),
        None => Ok(()),
    }
}
