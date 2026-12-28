use std::collections::BTreeSet;

use sqlx::types::Json;
use topos_api::{IssueId, IssueRow, SyncEvent, SyncPage, SyncRows, TeamId};
use uuid::Uuid;

use crate::store::tx::Tx;
use crate::store::{Error, favorite, issue, names, notification};

const PAGE: i64 = 5000;

const FAR_BEHIND: i64 = 10_000;

pub async fn page(tx: &mut Tx, after: Option<IssueId>) -> Result<SyncPage, Error> {
    // Fetch IDs separately from full rows so Postgres keeps a stable index plan for each.
    let ids = sqlx::query_scalar!(
        "select id from issues where trashed_at is null and ($1::uuid is null or id > $1)
         order by id limit $2",
        after as _,
        PAGE,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let issues = issues(tx, &ids).await?;
    let whole = i64::try_from(issues.len()).is_ok_and(|read| read == PAGE);
    let next = issues.last().filter(|_| whole).map(|issue| issue.id);
    let names = match after {
        None => Some(Box::new(names::load(tx).await?)),
        Some(_) => None,
    };
    let mut rows = SyncRows {
        names,
        issues,
        ..SyncRows::default()
    };
    if after.is_none() {
        add_own(tx, &mut rows).await?;
    }
    if next.is_none() {
        rows.other_numbers = other_numbers(tx, None).await?;
    }
    Ok(SyncPage {
        seq: tx.seq,
        me: tx.caller.user,
        next,
        rows,
    })
}

async fn own(tx: &mut Tx, after: i64, rows: &mut SyncRows) -> Result<(), Error> {
    let changed = sqlx::query_scalar!(
        "select from members where id = $1 and private_seq > $2",
        tx.caller.user as _,
        after,
    );
    if changed.fetch_optional(&mut *tx.db).await?.is_some() {
        add_own(tx, rows).await?;
    }
    Ok(())
}

async fn add_own(tx: &mut Tx, rows: &mut SyncRows) -> Result<(), Error> {
    rows.favorites = Some(favorite::own(tx).await?);
    rows.inbox = Some(notification::own(tx).await?);
    Ok(())
}

pub async fn changes(tx: &mut Tx, after: i64) -> Result<SyncEvent, Error> {
    let seq = tx.seq;
    // `after > seq` occurs after a database backup restore.
    if after > seq || after < seq - FAR_BEHIND {
        return Ok(SyncEvent::Reset);
    }
    let mut rows = SyncRows::default();
    if after < seq {
        // Issue rows use `object_id` (merged issues rewrite `changes.issue_id`
        // to the target); child rows use `issue_id`; `NULL` signals a `Names` change,
        // but for a file that no issue names.
        let changed = sqlx::query_scalar!(
            r#"select distinct case object when 'issue' then object_id else issue_id end
                 as "issue: IssueId"
               from changes where seq > $1 and (object <> 'file' or issue_id is not null)"#,
            after,
        )
        .fetch_all(&mut *tx.db)
        .await?;
        let named: Vec<_> = changed.iter().flatten().map(|id| id.0).collect();
        rows.issues = issues(tx, &named).await?;
        rows.other_numbers = other_numbers(tx, Some(&named)).await?;
        let mut gone: BTreeSet<_> = named.into_iter().map(IssueId).collect();
        for issue in &rows.issues {
            gone.remove(&issue.id);
        }
        rows.gone = gone.into_iter().collect();
        if changed.contains(&None) {
            rows.names = Some(Box::new(names::load(tx).await?));
        }
        own(tx, after, &mut rows).await?;
    }
    Ok(SyncEvent::Rows { seq, rows })
}

/// Returns former numbers and trashed-issue numbers needed for client-side filter resolution.
async fn other_numbers(
    tx: &mut Tx,
    issues: Option<&[Uuid]>,
) -> Result<Vec<(TeamId, i32, IssueId)>, Error> {
    let rows = sqlx::query!(
        r#"select n.team_id as "team: TeamId", n.number, i.id as "issue: IssueId"
           from issue_numbers n join issues i on i.id = n.issue_id
           where ($1::uuid[] is null or n.issue_id = any($1))
             and (i.trashed_at is not null or (i.team_id, i.number) <> (n.team_id, n.number))"#,
        issues as _,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let rows = rows
        .into_iter()
        .map(|row| (row.team, row.number, row.issue));
    Ok(rows.collect())
}

/// Loads non-trashed issue rows without descriptions (omitting trashed issues
/// so `changes` emits them in `gone`). Uses `to_json` instead of `to_jsonb` (~2x faster).
async fn issues(tx: &mut Tx, ids: &[Uuid]) -> Result<Vec<IssueRow>, Error> {
    let rows = sqlx::query_scalar!(
        r#"select to_json(jsonb_populate_record(i, '{"description": null}'))
                    as "row!: Json<IssueRow>"
           from issues i where i.trashed_at is null and i.id = any($1) order by i.id"#,
        ids,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let mut rows: Vec<_> = rows.into_iter().map(|Json(row)| row).collect();
    issue::add_parts(tx, &mut rows).await?;
    Ok(rows)
}
