//! Prior issue and project descriptions; authorship and timestamps come from `changes`.

use jiff::SignedDuration;
use jiff_sqlx::ToSqlx as _;
use topos_api::{Actor, Code, DescriptionVersion, IssueId, IssueRow, Problem, Ref};
use uuid::Uuid;

use crate::store::Error;
use crate::store::tx::{Tx, WriteTx};

/// The browser saves while a person types. Saves with shorter pauses than this are one edit,
/// and only the text from before the edit is kept.
const SESSION: SignedDuration = SignedDuration::from_mins(10);

/// Whether version `present` of `object` is a step of the edit that the caller goes on with, so
/// that `new` replaces it for good. Never true for an agent, for the first text of an object, or
/// when `new` brings back an earlier text: then nothing else holds what the person wrote.
pub(super) async fn is_step(
    tx: &mut WriteTx,
    object: Uuid,
    present: i32,
    new: Option<&str>,
) -> Result<bool, Error> {
    let since = tx.now - SESSION;
    let tx: &mut Tx = tx;
    let Some(user) = tx.caller.user.filter(|_| !tx.caller.agent()) else {
        return Ok(false);
    };
    let step = sqlx::query_scalar::<_, bool>(
        "select c.op = 'update' and not c.agent and c.user_id is not distinct from $3
                and c.client = $4 and c.at > $5
                and not exists (select from description_versions v
                                where v.object = $1 and v.version < $2 and v.description = $6)
         from changes c
         where c.object_id = $1 and (c.changed #>> '{description_version,to}')::int = $2
         order by c.seq desc limit 1",
    )
    .bind(object)
    .bind(present)
    .bind(user.0)
    .bind(&tx.caller.client)
    .bind(since.to_sqlx())
    .bind(new)
    .fetch_optional(&mut *tx.db)
    .await?;
    Ok(step.unwrap_or(false))
}

pub(super) async fn keep(tx: &mut Tx, replaced: &[(&IssueRow, &str)]) -> Result<(), Error> {
    if replaced.is_empty() {
        return Ok(());
    }
    let (ids, versions): (Vec<_>, Vec<_>) = replaced
        .iter()
        .map(|(row, _)| (row.id.0, row.description_version))
        .unzip();
    let texts: Vec<_> = replaced.iter().map(|(_, text)| *text).collect();
    sqlx::query!(
        "insert into description_versions (issue_id, version, description)
         select * from unnest($1::uuid[], $2::int[], $3::text[])",
        &ids,
        &versions,
        &texts as _,
    )
    .execute(&mut *tx.db)
    .await?;
    Ok(())
}

/// Moves every text of the issue that a merge takes away, its last one too, to
/// the issue that stays.
pub(super) async fn move_all(tx: &mut Tx, from: &IssueRow, to: IssueId) -> Result<(), Error> {
    if let Some(text) = &from.description {
        keep(tx, &[(from, text)]).await?;
    }
    sqlx::query!(
        "update description_versions
         set merged_from = coalesce(merged_from, issue_id), issue_id = $2
         where object = $1 or (issue_id = $1 and merged_from is not null)",
        from.id.0,
        to.0,
    )
    .execute(&mut *tx.db)
    .await?;
    Ok(())
}

/// Texts before version `present`, newest first, then those of the issues that
/// were merged into this one.
pub(super) async fn before(
    tx: &mut Tx,
    object: Uuid,
    present: i32,
) -> Result<Vec<DescriptionVersion>, Error> {
    let rows = sqlx::query!(
        r#"select v.version, v.description as "description!", m.username as "username?",
                  case when c.op = 'create' then (c.changed #>> '{created_at,to}')::timestamptz
                    else c.at end as "at!",
                  case when c.op = 'create' then (c.changed #>> '{created_by,to,agent}')::boolean
                    else c.agent end as "agent!",
                  case when c.op = 'create' then c.changed #>> '{created_by,to,client}'
                    else c.client end as "client!",
                  merged.handle as "from_issue?"
           from description_versions v
           join changes c on c.object_id = v.object
             and (c.changed #>> '{description_version,to}')::int = v.version
           -- An issue from another tracker keeps its own time and author. They are in the fields of
           -- the row that brought it, which outlive the issue, with the username of that day.
           left join usernames n
             on c.op = 'create' and n.username = c.changed #>> '{created_by,to,user}'
           left join members m on m.id = case when c.op = 'create' then n.user_id else c.user_id end
           -- The last key of the merged issue, with the present key of its team.
           left join lateral (
             select coalesce(t.key || '-' || split_part(h.handle, '-', 2), h.handle) as handle
             from changes h left join teams t on t.id = h.team_id
             where h.object_id = v.merged_from order by h.seq desc limit 1
           ) merged on true
           where ((v.object = $1 and v.version < $2)
                  or (v.issue_id = $1 and v.merged_from is not null))
             and v.description is not null
           order by v.merged_from nulls first, v.version desc"#,
        object,
        present,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let versions = rows.into_iter().map(|row| DescriptionVersion {
        version: row.version,
        from_issue: row.from_issue,
        actor: Actor {
            user: row.username,
            agent: row.agent,
            client: row.client,
        },
        at: row.at.to_jiff(),
        description: row.description,
    });
    Ok(versions.collect())
}

pub(super) fn pick(
    versions: Vec<DescriptionVersion>,
    object: &Ref,
    version: &Ref,
) -> Result<DescriptionVersion, Problem> {
    let missing = format!(
        "{object} has no replaced description \"{version}\". The present one is its `description`."
    );
    pick_version(versions, |known| known.version, version, missing)
}

pub(super) fn pick_version<T>(
    versions: Vec<T>,
    number: impl Fn(&T) -> i32,
    version: &Ref,
    missing: String,
) -> Result<T, Problem> {
    let candidates = versions
        .iter()
        .take(10)
        .map(|known| number(known).to_string());
    let candidates = candidates.collect();
    let wanted: Option<i32> = version.as_str().parse().ok();
    let mut versions = versions.into_iter();
    let found = versions.find(|known| Some(number(known)) == wanted);
    found.ok_or_else(|| Problem {
        candidates,
        ..Problem::new(Code::NotFound, missing)
    })
}
