use topos_api::{
    FieldCode, FieldViolation, IssueId, IssueRow, Names, Place, Problem, Ref, UnresolvedRef,
    ranks_between,
};

use super::{Found, Named, load, rewrite};
use crate::store::Error;
use crate::store::tx::WriteTx;
use uuid::Uuid;

/// Resolves the issue that `place` names. `None` stays the start or the end,
/// so an unknown issue must be an error and never `None`.
pub(super) fn beside(place: Place<&Ref>, found: &Named) -> Result<Place<Found>, FieldViolation> {
    let find = |field, issue: Option<&Ref>| {
        let known = |issue| found.0.get(issue).copied();
        let known = |issue| known(issue).ok_or_else(|| UnresolvedRef::issue(issue).in_field(field));
        issue.map(known).transpose()
    };
    Ok(match place {
        Place::After(issue) => Place::After(find("rankAfter", issue)?),
        Place::Before(issue) => Place::Before(find("rankBefore", issue)?),
    })
}

pub(super) async fn ranks(
    tx: &mut WriteTx,
    names: &Names,
    rows: &[&IssueRow],
    place: Place<Found>,
) -> Result<Vec<i64>, Error> {
    let ids: Vec<_> = rows.iter().map(|row| row.id.0).collect();
    let (field, beside) = match place {
        Place::After(issue) => ("rankAfter", issue),
        Place::Before(issue) => ("rankBefore", issue),
    };
    if beside.is_some_and(|beside| ids.contains(&beside.id.0)) {
        let message = "It is itself an issue that moves.";
        let error = FieldViolation::new(field, FieldCode::InvalidValue, message);
        return Err(Problem::invalid(vec![error]).into());
    }
    let beside = beside.map(|beside| beside.rank);
    let next = async |tx: &mut WriteTx, above: Option<i64>| {
        sqlx::query_scalar!(
            "select min(rank) from issues where ($1::bigint is null or rank > $1) and id <> all($2)",
            above,
            &ids,
        )
        .fetch_one(&mut *tx.db)
        .await
    };
    let (low, high) = match place {
        Place::After(_) => (beside, next(tx, beside).await?),
        Place::Before(_) => {
            let low = sqlx::query_scalar!(
                "select max(rank) from issues
                 where ($1::bigint is null or rank < $1) and id <> all($2)",
                beside,
                &ids,
            )
            .fetch_one(&mut *tx.db)
            .await?;
            (low, beside)
        }
    };
    let now: Vec<_> = rows.iter().map(|row| row.rank).collect();
    let there = now.iter().all(|rank| low.is_none_or(|low| low < *rank))
        && now.iter().all(|rank| high.is_none_or(|high| *rank < high))
        && now.is_sorted_by(|a, b| a < b);
    if there {
        return Ok(now);
    }
    match (ranks_between(rows.len(), low, high), low) {
        (Some(ranks), _) => Ok(ranks),
        (None, Some(low)) => make_room(tx, names, &ids, low).await,
        (None, None) => unreachable!("the start has room"),
    }
}

/// Minimum spacing after rebalancing so subsequent insertions do not immediately rebalance again.
const ROOM: i64 = 1 << 16;

/// Rebalances the smallest window of neighbors above `low` that provides `ROOM`
/// spacing, minimizing extra change-log entries.
async fn make_room(
    tx: &mut WriteTx,
    names: &Names,
    ids: &[Uuid],
    low: i64,
) -> Result<Vec<i64>, Error> {
    let mut window = 64;
    loop {
        let mut next = sqlx::query!(
            r#"select id as "id: IssueId", rank from issues
               where rank > $1 and id <> all($2) order by rank, id limit $3"#,
            low,
            ids,
            window,
        )
        .fetch_all(&mut *tx.db)
        .await?;
        // Keep the last row of a full window fixed as the upper rank bound.
        let more = i64::try_from(next.len()).is_ok_and(|read| read == window);
        let high = next.pop_if(|_| more).map(|last| last.rank);
        let ranks = ranks_between(ids.len() + next.len(), Some(low), high);
        if let Some(ranks) = ranks.filter(|ranks| ranks[0] - low >= ROOM) {
            let (free, moved) = ranks.split_at(ids.len());
            let next: Vec<_> = next.into_iter().map(|row| row.id).collect();
            let before = load(tx, names, &next).await?;
            let rows = before.iter().zip(moved).map(|((row, _), &rank)| IssueRow {
                rank,
                ..row.clone()
            });
            let after = rows.collect();
            rewrite(tx, names, before, after).await?;
            return Ok(free.to_vec());
        }
        window *= 4;
    }
}
