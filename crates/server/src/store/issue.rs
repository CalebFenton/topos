mod chain;
mod claim;
mod context;
mod create;
pub(super) mod filter;
mod list;
mod merge;
mod parts;
mod rank;
mod read;
mod relation;
mod tell;
mod trash;
mod update;

use std::collections::HashMap;

use sqlx::AssertSqlSafe;
use sqlx::types::Json;
use topos_api::{
    DescriptionVersion, Issue, IssueId, IssueRow, LabelId, Names, ObjectKind, Op, Page, Parts,
    Problem, ProjectId, Ref, SubIssues, TeamId, UnresolvedRef,
};
use uuid::Uuid;

pub use claim::claim;
pub use context::context;
pub use create::{create, create_batch};
pub use list::list;
pub use merge::merge;
pub(super) use parts::add_parts;
pub use read::{mark_read, unmark_read};
pub use relation::relate;
pub(super) use trash::{BATCH, KEPT, purge};
pub use trash::{restore, trash};
pub(super) use update::{change_all, change_status};
pub use update::{update, update_batch};

use crate::store::change::{Logged, trash_op};
use crate::store::page::whole;
use crate::store::tx::{Scope, Tx, WriteTx};
use crate::store::{Error, description, names, project};

impl Logged for Issue {
    const OBJECT: ObjectKind = ObjectKind::Issue;
    /// Omitted from diffs: `description` is tracked by `descriptionVersion`; others are derived.
    const LEFT_OUT: &'static [&'static str] = &["description", "url", "updatedAt", "subIssues"];

    fn id(&self) -> Uuid {
        self.id.0
    }

    fn handle(&self) -> Option<String> {
        Some(self.key.clone())
    }

    fn update(&self, after: &Self) -> Op {
        trash_op(self.trashed_at, after.trashed_at)
    }
}

const fn scope(row: &IssueRow) -> Scope {
    Scope {
        team: Some(row.team_id),
        previous_team: None,
        issue: Some(row.id),
    }
}

pub async fn get(tx: &mut Tx, issue: &Ref) -> Result<Issue, Error> {
    let id = resolve(tx, issue).await?.map_err(UnresolvedRef::in_path)?;
    let names = names::load(tx).await?;
    Ok(load_one(tx, &names, id).await?.1)
}

pub async fn versions(tx: &mut Tx, issue: &Ref) -> Result<Page<DescriptionVersion>, Error> {
    let found = find(tx, issue).await?;
    let versions = description::before(tx, found.id.0, found.description_version).await?;
    Ok(whole(tx, versions))
}

/// A key of a merged issue names the texts of that issue, not those of the one that holds them.
pub async fn version(tx: &mut Tx, issue: &Ref, version: &Ref) -> Result<DescriptionVersion, Error> {
    let found = find(tx, issue).await?;
    let versions = if let Some(merged) = found.merged_from {
        description::before(tx, merged.0, i32::MAX).await?
    } else {
        let present = found.description_version;
        let mut versions = description::before(tx, found.id.0, present).await?;
        versions.retain(|known| known.from_issue.is_none());
        versions
    };
    Ok(description::pick(versions, issue, version)?)
}

async fn find(tx: &mut Tx, issue: &Ref) -> Result<Found, Error> {
    let found = resolve_all(tx, [issue]).await?;
    let found = found.0.get(issue).copied();
    let found = found.ok_or_else(|| UnresolvedRef::issue(issue));
    Ok(found.map_err(UnresolvedRef::in_path)?)
}

pub(super) async fn resolve(
    tx: &mut Tx,
    issue: &Ref,
) -> Result<Result<IssueId, UnresolvedRef>, Error> {
    let found = resolve_all(tx, [issue]).await?;
    Ok(found.id(issue).ok_or_else(|| UnresolvedRef::issue(issue)))
}

pub(super) async fn writable(tx: &mut Tx, issue: &Ref) -> Result<IssueId, Error> {
    let found = resolve_all(tx, [issue]).await?;
    found.refuse_trashed()?;
    let id = found.id(issue).ok_or_else(|| UnresolvedRef::issue(issue));
    Ok(id.map_err(UnresolvedRef::in_path)?)
}

#[derive(Default)]
pub(super) struct Named(HashMap<Ref, Found>);

#[derive(Clone, Copy)]
struct Found {
    id: IssueId,
    /// The issue that had this key until a merge gave it to `id`.
    merged_from: Option<IssueId>,
    description_version: i32,
    project: Option<ProjectId>,
    rank: i64,
    trashed: bool,
}

impl Named {
    pub(super) fn id(&self, issue: &Ref) -> Option<IssueId> {
        self.0.get(issue).map(|found| found.id)
    }

    pub(super) fn writable(&self, issues: &[Ref]) -> Vec<IssueId> {
        let mut ids = Vec::new();
        for found in issues.iter().filter_map(|issue| self.0.get(issue)) {
            if !found.trashed && !ids.contains(&found.id) {
                ids.push(found.id);
            }
        }
        ids
    }

    fn refuse_trashed(&self) -> Result<(), Problem> {
        match self.0.iter().find(|(_, found)| found.trashed) {
            Some((issue, _)) => Err(Problem::in_trash(issue.as_str())),
            None => Ok(()),
        }
    }
}

/// Resolves issue IDs and current or former keys.
///
/// Uses `CASE` instead of `COALESCE` because Postgres treats `COALESCE` as
/// potentially leaky under RLS and falls back to a sequential scan. `OFFSET 0`
/// forces an index probe per key instead of scanning all numbers in a team
/// (~7 s for 500 keys in a fresh workspace).
pub(super) async fn resolve_all(
    tx: &mut Tx,
    issues: impl IntoIterator<Item = &Ref>,
) -> Result<Named, Error> {
    let issues: Vec<_> = issues.into_iter().collect();
    if issues.is_empty() {
        return Ok(Named::default());
    }
    let (keys, numbers): (Vec<_>, Vec<_>) = issues.iter().map(|i| i.issue_key().unzip()).unzip();
    let rows = sqlx::query!(
        r#"select asked.place as "place!", i.id as "id: IssueId",
                  n.merged_from as "merged_from?: IssueId",
                  i.description_version, i.project_id as "project: ProjectId", i.rank,
                  i.trashed_at is not null as "trashed!"
           from unnest($1::uuid[], $2::text[], $3::int4[]) with ordinality
             as asked(id, key, number, place)
           left join team_keys k on k.key = asked.key
           left join lateral (
             select issue_id, merged_from from issue_numbers
             where team_id = k.team_id and number = asked.number offset 0) n on true
           join issues i on i.id = case when asked.id is null then n.issue_id else asked.id end"#,
        &issues.iter().map(|issue| issue.id()).collect::<Vec<_>>() as _,
        &keys as _,
        &numbers as _,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let named = rows.into_iter().map(|row| {
        let place = usize::try_from(row.place - 1).expect("a place in the list");
        let found = Found {
            id: row.id,
            merged_from: row.merged_from,
            description_version: row.description_version,
            project: row.project,
            rank: row.rank,
            trashed: row.trashed,
        };
        (issues[place].clone(), found)
    });
    Ok(Named(named.collect()))
}

type Loaded = (IssueRow, Issue);

async fn load_one(tx: &mut Tx, names: &Names, id: IssueId) -> Result<Loaded, Error> {
    let mut found = load(tx, names, &[id]).await?;
    Ok(found.pop().ok_or(sqlx::Error::RowNotFound)?)
}

/// Loads issues in the order of `ids`. `OFFSET 0` forces Postgres to look up
/// each requested issue first instead of scanning the table when stats are stale.
pub(super) async fn load(
    tx: &mut Tx,
    names: &Names,
    ids: &[IssueId],
) -> Result<Vec<Loaded>, Error> {
    let found = sqlx::query!(
        r#"select to_json(i) as "row!: Json<IssueRow>",
                  others.numbers as "others!: Json<Vec<(IssueId, TeamId, i32)>>",
                  sub.total as "total!", sub.closed as "closed!"
           from unnest($1::uuid[]) with ordinality as asked(id, place)
           cross join lateral (select * from issues where id = asked.id offset 0) i
           cross join lateral (
             select coalesce(jsonb_agg(jsonb_build_array(o.id, o.team_id, o.number)), '[]') as numbers
             from (select i.parent_id as id
                   union select r.other_id from relations r where r.issue_id = i.id
                   union select r.issue_id from relations r where r.other_id = i.id) named
             join issues o on o.id = named.id
           ) others
           cross join lateral (
             select count(*) as total,
                    count(*) filter (where s.category in ('completed', 'canceled')) as closed
             from issues child join statuses s on s.id = child.status_id
             where child.parent_id = i.id and child.trashed_at is null
           ) sub
           order by asked.place"#,
        &ids.iter().map(|id| id.0).collect::<Vec<_>>(),
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let base = format!("{}/{}/issue", tx.public_url, tx.caller.workspace_slug);
    let (mut rows, beside): (Vec<_>, Vec<_>) = found
        .into_iter()
        .map(|found| {
            let sub_issues = SubIssues {
                total: found.total,
                closed: found.closed,
            };
            (found.row.0, (found.others.0, sub_issues))
        })
        .unzip();
    add_parts(tx, &mut rows).await?;
    let shown = rows
        .into_iter()
        .zip(beside)
        .map(|(row, (others, sub_issues))| {
            let number = |issue| {
                let mut others = others.iter();
                let (_, team, number) = others.find(|(id, ..)| *id == issue)?;
                Some((*team, *number))
            };
            let issue = row.shown(names, number, sub_issues, &base);
            let missing = || {
                let id = row.id;
                Error::Inconsistent(format!(
                    "the issue {id} refers to what `Names` does not have"
                ))
            };
            let issue = issue.ok_or_else(missing)?;
            Ok((row, issue))
        });
    shown.collect()
}

/// Derives the `issues` column list from `IssueRow`'s serialized fields (excluding `parts`).
fn columns(row: &IssueRow) -> String {
    let row = IssueRow {
        parts: Parts::default(),
        ..row.clone()
    };
    let row = serde_json::to_value(row).expect("a row serializes to JSON");
    let fields = row.as_object().into_iter().flatten();
    let names: Vec<_> = fields.map(|(name, _)| name.as_str()).collect();
    names.join(", ")
}

/// Persists modified `after` rows (aligned with `before`), leaving unchanged
/// issues untouched.
async fn rewrite(
    tx: &mut WriteTx,
    names: &Names,
    before: Vec<Loaded>,
    mut after: Vec<IssueRow>,
) -> Result<Vec<Issue>, Error> {
    let pairs = before.iter().zip(&mut after);
    let (old, mut new): (Vec<_>, Vec<_>) = pairs
        .filter(|((old, _), new)| *old != **new)
        .map(|((old, _), new)| (old, new))
        .unzip();
    if new.is_empty() {
        return Ok(before.into_iter().map(|(_, issue)| issue).collect());
    }
    project::admit(tx, names, new.iter().map(|row| &**row)).await?;
    give_numbers(tx, &mut new).await?;
    let labeled = old.iter().zip(&new).filter_map(|(old, new)| {
        let differ = old.parts.label_ids != new.parts.label_ids;
        differ.then_some(&**new)
    });
    set_labels(tx, labeled).await?;
    let written = old.iter().zip(&new);
    let written = written.filter(|(old, new)| old.description_version != new.description_version);
    let written = written.map(|(old, new)| description::Written {
        object: new.id.0,
        replaced: old.description_version,
        version: new.description_version,
        text: new.description.as_deref(),
    });
    description::write(tx, description::Of::Issues, &written.collect::<Vec<_>>()).await?;
    save(tx, &new).await?;
    // Only notify on direct issue edits (which bump `updatedAt`), not cascade updates.
    let written = before.iter().zip(&after);
    let written = written.filter(|((old, _), new)| old.updated_at != new.updated_at);
    let written: Vec<_> = written.map(|((old, _), new)| (Some(old), new)).collect();
    tell::tell(tx, names, &written).await?;
    log(tx, names, &before).await
}

/// Moves the `updatedAt` of issues whose relations another statement has changed, and logs what
/// they show now, with `change` to their own rows.
async fn touch_and_log(
    tx: &mut WriteTx,
    names: &Names,
    before: Vec<Loaded>,
    change: impl Fn(&mut IssueRow),
) -> Result<Vec<Issue>, Error> {
    let mut after: Vec<_> = before.iter().map(|(row, _)| row.clone()).collect();
    for row in &mut after {
        change(row);
        row.updated_at = tx.now;
    }
    // The last change may be of the same microsecond, and `rewrite` would find nothing to log.
    if before.iter().map(|(row, _)| row).eq(&after) {
        return log(tx, names, &before).await;
    }
    rewrite(tx, names, before, after).await
}

/// Assigns team numbers to rows with `number == 0`, reusing any prior number
/// the issue held in that team. One of an issue merged into it stays the key of that one.
async fn give_numbers(tx: &mut Tx, rows: &mut [&mut IssueRow]) -> Result<(), Error> {
    let without: Vec<_> = rows.iter_mut().filter(|row| row.number == 0).collect();
    if without.is_empty() {
        return Ok(());
    }
    let numbers = sqlx::query_scalar!(
        r#"with asked as (
             select a.*, (select min(n.number) from issue_numbers n
                          where n.issue_id = a.issue_id and n.team_id = a.team_id
                            and n.merged_from is null) as had
             from unnest($1::uuid[], $2::uuid[]) with ordinality as a(issue_id, team_id, place)
           ), fresh as (
             select issue_id, team_id, place,
                    row_number() over (partition by team_id order by place)::int as nth
             from asked where had is null
           ), counted as (
             update teams t set last_issue_number = last_issue_number + f.count
             from (select team_id, count(*)::int as count from fresh group by team_id) f
             where t.id = f.team_id
             returning t.id, t.last_issue_number - f.count as before
           ), given as (
             insert into issue_numbers (team_id, number, issue_id)
             select f.team_id, c.before + f.nth, f.issue_id
             from fresh f join counted c on c.id = f.team_id
             returning issue_id, number
           )
           select coalesce(a.had, g.number) as "number!"
           from asked a left join given g on g.issue_id = a.issue_id order by a.place"#,
        &without.iter().map(|row| row.id.0).collect::<Vec<_>>(),
        &without.iter().map(|row| row.team_id.0).collect::<Vec<_>>(),
    )
    .fetch_all(&mut *tx.db)
    .await?;
    for (row, number) in without.into_iter().zip(numbers) {
        row.number = number;
    }
    Ok(())
}

/// Updates `rows` (non-empty); column names come from `IssueRow` fields and all values are bound.
async fn save(tx: &mut Tx, rows: &[&mut IssueRow]) -> Result<(), Error> {
    let columns = columns(rows[0]);
    let sql = format!(
        // Join on the recordset column rather than a JSON expression so Postgres
        // uses the primary key index instead of scanning every issue.
        "update issues i set ({columns}) = (select {columns} from (select new.*) as row)
         from jsonb_populate_recordset(null::issues, $1) as new where i.id = new.id"
    );
    let update = sqlx::query(AssertSqlSafe(sql)).bind(Json(rows));
    update.execute(&mut *tx.db).await?;
    Ok(())
}

async fn set_labels(tx: &mut Tx, rows: impl Iterator<Item = &IssueRow>) -> Result<(), Error> {
    let mut issues = Vec::new();
    let (mut of, mut labels) = (Vec::new(), Vec::new());
    for row in rows {
        issues.push(row.id.0);
        of.resize(of.len() + row.parts.label_ids.len(), row.id.0);
        labels.extend(row.parts.label_ids.iter().map(|label| label.0));
    }
    if issues.is_empty() {
        return Ok(());
    }
    sqlx::query!(
        "with wanted as (
           select issue_id, label_id from unnest($2::uuid[], $3::uuid[]) as w(issue_id, label_id)
         ), gone as (
           delete from issue_labels has where has.issue_id = any($1) and not exists (
             select from wanted w where w.issue_id = has.issue_id and w.label_id = has.label_id)
         )
         insert into issue_labels (issue_id, label_id) select issue_id, label_id from wanted
         on conflict do nothing",
        &issues,
        &of,
        &labels,
    )
    .execute(&mut *tx.db)
    .await?;
    Ok(())
}

pub(super) async fn log(
    tx: &mut WriteTx,
    names: &Names,
    before: &[Loaded],
) -> Result<Vec<Issue>, Error> {
    let ids: Vec<_> = before.iter().map(|(row, _)| row.id).collect();
    let after = load(tx, names, &ids).await?;
    for ((old, before), (row, after)) in before.iter().zip(&after) {
        let scope = Scope {
            previous_team: Some(old.team_id).filter(|team| *team != row.team_id),
            ..scope(row)
        };
        tx.record(scope, Some(before), Some(after));
    }
    Ok(after.into_iter().map(|(_, issue)| issue).collect())
}

pub(super) async fn with_label(
    tx: &mut Tx,
    names: &Names,
    label: LabelId,
) -> Result<Vec<Loaded>, Error> {
    let ids = sqlx::query_scalar!(
        r#"select issue_id as "id: IssueId" from issue_labels where label_id = $1 order by 1"#,
        label.0,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    load(tx, names, &ids).await
}
