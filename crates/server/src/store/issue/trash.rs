use jiff::{SignedDuration, Timestamp};
use jiff_sqlx::ToSqlx as _;
use topos_api::{Issue, IssueId, IssueRow, Ref, UnresolvedRef};

use super::{load, load_one, resolve, rewrite, scope};
use crate::store::tx::WriteTx;
use crate::store::{Error, comment, favorite, link, names, notification};

pub(in crate::store) const KEPT: SignedDuration = SignedDuration::from_hours(30 * 24);

/// Idempotent so re-trashing does not reset the retention timer.
pub async fn trash(tx: &mut WriteTx, issue: &Ref) -> Result<(), Error> {
    let now = tx.now;
    set(tx, issue, |before| before.or(Some(now))).await?;
    Ok(())
}

pub async fn restore(tx: &mut WriteTx, issue: &Ref) -> Result<Issue, Error> {
    set(tx, issue, |_| None).await
}

async fn set(
    tx: &mut WriteTx,
    issue: &Ref,
    trashed_at: impl Fn(Option<Timestamp>) -> Option<Timestamp>,
) -> Result<Issue, Error> {
    let id = resolve(tx, issue).await?.map_err(UnresolvedRef::in_path)?;
    let names = names::load(tx).await?;
    let (row, shown) = load_one(tx, &names, id).await?;
    let mut after = row.clone();
    after.trashed_at = trashed_at(row.trashed_at);
    if after != row {
        after.updated_at = tx.now;
    }
    let is_moved = after != row;
    let mut now = rewrite(tx, &names, vec![(row, shown)], vec![after]).await?;
    if is_moved {
        // Which news of an issue show depends on whether it is in the trash.
        notification::resend(tx, id.0).await?;
    }
    Ok(now.remove(0))
}

/// Max objects purged per transaction to bound workspace write-lock hold time.
pub(in crate::store) const BATCH: i64 = 200;

/// Purges one batch of issues trashed longer than `KEPT`; returns `true` when none remain.
pub(in crate::store) async fn purge(tx: &mut WriteTx) -> Result<bool, Error> {
    let due = sqlx::query_scalar!(
        r#"select id as "id: IssueId" from issues where trashed_at <= $1
           order by trashed_at limit $2"#,
        (tx.now - KEPT).to_sqlx() as _,
        BATCH,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    if due.is_empty() {
        return Ok(true);
    }
    let names = names::load(tx).await?;
    let ids: Vec<_> = due.iter().map(|id| id.0).collect();
    let under = sqlx::query_scalar!(
        r#"select id as "id: IssueId" from issues where parent_id = any($1) limit $2"#,
        &ids,
        BATCH,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    if !under.is_empty() {
        let before = load(tx, &names, &under).await?;
        let rows = before.iter().map(|(row, _)| IssueRow {
            parent_id: None,
            updated_at: tx.now,
            ..row.clone()
        });
        let after = rows.collect();
        rewrite(tx, &names, before, after).await?;
        // Return early in case more than `BATCH` children remain before deleting parents.
        return Ok(false);
    }
    comment::erase_all(tx, &due).await?;
    link::erase_all(tx, &due).await?;
    let mut related = Vec::new();
    for (row, issue) in load(tx, &names, &due).await? {
        tx.record_erased(scope(&row), &issue);
        related.extend(row.parts.relations.iter().map(|(_, other)| *other));
    }
    related.retain(|other| !due.contains(other));
    related.sort_unstable();
    related.dedup();
    let before = load(tx, &names, &related).await?;
    // Foreign keys cascade child parts while `issue_numbers` stays reserved and `changes` rows are blanked.
    favorite::remove_all(tx, &ids).await?;
    notification::remove_all(tx, &ids).await?;
    sqlx::query!(
        "with blanked as (update changes set changed = '{}', previous_team_id = null
                          where issue_id = any($1))
         delete from issues where id = any($1)",
        &ids,
    )
    .execute(&mut *tx.db)
    .await?;
    let after = before.iter().map(|(row, _)| IssueRow {
        updated_at: tx.now,
        ..row.clone()
    });
    let after = after.collect();
    rewrite(tx, &names, before, after).await?;
    Ok(false)
}
