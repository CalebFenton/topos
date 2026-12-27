//! Cycles are never created or closed directly; `turn` reconciles them on
//! schedule changes and periodically.

mod plan;

use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan as _};
use jiff_sqlx::ToSqlx as _;
use sqlx::types::Json;
use topos_api::{
    Category, Cycle, CycleId, CycleSchedule, CycleState, FieldCode, FieldError, ImportCycle,
    IssueId, Miss, Names, ObjectKind, Page, Problem, Progress, Ref, Team, TeamId,
};
use uuid::Uuid;

use crate::change::Logged;
use crate::page::whole;
use crate::team::scope;
use crate::tx::{Tx, WriteTx};
use crate::{Error, Store, issue, names};

impl Logged for Cycle {
    const OBJECT: ObjectKind = ObjectKind::Cycle;
    const LEFT_OUT: &'static [&'static str] = &["progress"];

    fn id(&self) -> Uuid {
        self.id.0
    }

    fn handle(&self) -> Option<String> {
        Some(self.number.to_string())
    }
}

pub async fn list(tx: &mut Tx, team: &Ref) -> Result<Page<Cycle>, Error> {
    let names = names::load(tx).await?;
    let team = names.team(team).map_err(Miss::in_path)?;
    let mut cycles: Vec<_> = names.cycles_of(team).cloned().collect();
    count(tx, &mut cycles).await?;
    Ok(whole(tx, cycles))
}

pub async fn get(tx: &mut Tx, team: &Ref, cycle: &Ref) -> Result<Cycle, Error> {
    let names = names::load(tx).await?;
    let team = names.team(team).map_err(Miss::in_path)?;
    let cycle = names.cycle(team, cycle).map_err(Miss::in_path)?;
    let mut one = [cycle.clone()];
    count(tx, &mut one).await?;
    let [cycle] = one;
    Ok(cycle)
}

/// Computes live progress for cycles without a frozen `progress` snapshot.
async fn count(tx: &mut Tx, cycles: &mut [Cycle]) -> Result<(), Error> {
    let live = cycles.iter().filter(|cycle| cycle.progress.is_none());
    let ids: Vec<_> = live.map(|cycle| cycle.id.0).collect();
    let counts = sqlx::query!(
        r#"select i.cycle_id as "id!: CycleId", s.category as "category: Category",
                  count(*) as "issues!"
           from issues i join statuses s on s.id = i.status_id
           where i.cycle_id = any($1) and i.trashed_at is null group by 1, 2"#,
        &ids,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    for cycle in cycles.iter_mut().filter(|cycle| cycle.progress.is_none()) {
        let mut progress = Progress::default();
        for count in counts.iter().filter(|count| count.id == cycle.id) {
            progress.add(count.category, count.issues);
        }
        cycle.progress = Some(progress);
    }
    Ok(())
}

pub(crate) fn check(schedule: &CycleSchedule, now: Timestamp) -> Result<(), Problem> {
    let wrong = |field: &str, message: String| {
        let field = format!("cycles.{field}");
        Problem::invalid(vec![FieldError::new(
            field,
            FieldCode::InvalidValue,
            message,
        )])
    };
    let zone = zone(schedule).map_err(|message| wrong("time_zone", message))?;
    let today = now.to_zoned(zone).date();
    let year = 366.days();
    if schedule.starts_on < today.saturating_sub(year)
        || schedule.starts_on > today.saturating_add(year)
    {
        let message = "It must be within a year from today.".to_owned();
        return Err(wrong("starts_on", message));
    }
    Ok(())
}

fn zone(schedule: &CycleSchedule) -> Result<TimeZone, String> {
    let zone = &schedule.time_zone;
    TimeZone::get(zone)
        .map_err(|_| format!("No time zone \"{zone}\". Send one such as Europe/Berlin."))
}

pub(crate) async fn import(
    tx: &mut WriteTx,
    team: &Team,
    cycles: Vec<ImportCycle>,
) -> Result<(), Error> {
    let invalid = |field: String, message: String| {
        Problem::invalid(vec![FieldError::new(
            field,
            FieldCode::InvalidValue,
            message,
        )])
    };
    if let Some(schedule) = &team.cycles {
        let wrong = |message| invalid("schedule.time_zone".to_owned(), message);
        zone(schedule).map_err(wrong)?;
    }
    let mut last = None;
    for (place, cycle) in cycles.into_iter().enumerate() {
        let ImportCycle {
            id,
            number,
            starts_on,
            ends_on,
            progress,
        } = cycle;
        let follows = last.is_none_or(|(before, end)| before < number && end < starts_on);
        if !follows || ends_on < starts_on {
            let message = "Its number and its days come after those of the one before.";
            return Err(invalid(format!("cycles[{place}]"), message.to_owned()).into());
        }
        last = Some((number, ends_on));
        let cycle = Cycle {
            id: id.0.unwrap_or_else(CycleId::new),
            team: team.key.clone(),
            number,
            // `turn` below transitions an active cycle out of `Upcoming`.
            state: match progress.0 {
                Some(_) => CycleState::Completed,
                None => CycleState::Upcoming,
            },
            starts_on,
            ends_on,
            progress: progress.0,
        };
        save(tx, team, &cycle).await?;
        tx.record(scope(team.id), None, Some(&cycle));
    }
    turn(tx, team.id, tx.now).await
}

fn due(names: &Names, team: &Team, now: Timestamp) -> Option<Vec<Cycle>> {
    let before: Vec<_> = names.cycles_of(team).cloned().collect();
    let zone = team.cycles.as_ref().map(|schedule| &schedule.time_zone);
    let zone = zone.and_then(|zone| TimeZone::get(zone).ok());
    let today = now.to_zoned(zone.unwrap_or(TimeZone::UTC)).date();
    let after = plan::plan(team, &before, today);
    (after != before).then_some(after)
}

pub(crate) async fn turn(tx: &mut WriteTx, team: TeamId, now: Timestamp) -> Result<(), Error> {
    let names = names::load(tx).await?;
    let Some(team) = names.team_of(team) else {
        return Ok(());
    };
    let Some(after) = due(&names, team, now) else {
        return Ok(());
    };
    let before: Vec<_> = names.cycles_of(team).collect();
    let (mut closing, rest): (Vec<_>, Vec<_>) = after
        .into_iter()
        .partition(|cycle| cycle.state == CycleState::Completed && cycle.progress.is_none());
    // Snapshot progress before moving open issues out of closing cycles.
    count(tx, &mut closing).await?;
    // Save closing cycles first so the unique active-cycle constraint holds.
    for cycle in closing.iter().chain(&rest) {
        let old = before.iter().find(|old| old.id == cycle.id).copied();
        if old != Some(cycle) {
            save(tx, team, cycle).await?;
            tx.record(scope(team.id), old, Some(cycle));
        }
    }

    let kept = |old: &Cycle| closing.iter().chain(&rest).any(|cycle| cycle.id == old.id);
    let gone: Vec<_> = before.into_iter().filter(|old| !kept(old)).collect();
    let closed: Vec<_> = closing.iter().map(|cycle| cycle.id.0).collect();
    let gone_ids: Vec<_> = gone.iter().map(|cycle| cycle.id.0).collect();
    let issues = sqlx::query_scalar!(
        r#"select i.id as "id: IssueId" from issues i join statuses s on s.id = i.status_id
           where i.cycle_id = any($2)
              or i.cycle_id = any($1) and s.category in ('backlog', 'unstarted', 'started')
           order by i.id"#,
        &closed,
        &gone_ids,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    if !issues.is_empty() {
        let next = rest
            .iter()
            .find(|cycle| cycle.state != CycleState::Completed);
        let next = next.map(|cycle| cycle.id);
        // Reload `Names` after saving new cycles and before deleting removed ones so `change_all` sees both.
        let names = names::load(tx).await?;
        issue::change_all(tx, &names, &issues, |row| row.cycle_id = next).await?;
    }
    for cycle in gone {
        sqlx::query!("delete from cycles where id = $1", cycle.id.0)
            .execute(&mut *tx.db)
            .await?;
        tx.record(scope(team.id), Some(cycle), None);
    }
    Ok(())
}

async fn save(tx: &mut WriteTx, team: &Team, cycle: &Cycle) -> Result<(), Error> {
    sqlx::query!(
        "insert into cycles (id, team_id, number, state, starts_on, ends_on, progress)
         values ($1, $2, $3, $4, $5, $6, $7)
         on conflict (workspace_id, id) do update set state = excluded.state,
           starts_on = excluded.starts_on, ends_on = excluded.ends_on, progress = excluded.progress",
        cycle.id.0,
        team.id.0,
        cycle.number,
        cycle.state as _,
        cycle.starts_on.to_sqlx() as _,
        cycle.ends_on.to_sqlx() as _,
        cycle.progress.map(Json) as _,
    )
    .execute(&mut *tx.db)
    .await?;
    Ok(())
}

impl Store {
    /// Advances due cycles across workspaces using one write transaction per
    /// team so failures stay isolated; safe to run concurrently across servers.
    pub async fn turn_cycles(&self, now: Timestamp) -> Result<(), Error> {
        for topos in self.every_workspace().await? {
            // Pre-check without the write lock to skip idle workspaces.
            let look = self.read(&topos, async |tx| {
                let names = names::load(tx).await?;
                let teams = names.teams.iter();
                let due = teams.filter(|team| due(&names, team, now).is_some());
                Ok(due.map(|team| team.id).collect::<Vec<_>>())
            });
            let (teams, _) = match look.await {
                Ok(found) => found,
                Err(error) => {
                    tracing::error!(?error, "looking for cycles that are due");
                    continue;
                }
            };
            for team in teams {
                let turned = self.write(&topos, None, 200, async |tx| turn(tx, team, now).await);
                if let Err(error) = turned.await {
                    tracing::error!(?error, %team, "bringing cycles up to date");
                }
            }
        }
        Ok(())
    }
}
