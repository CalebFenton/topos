//! Explicit issue subscriptions and agent auto-follows; effective followers
//! are computed by `followers_of` in SQL.

use topos_api::{Followers, IssueId, Ref, UnresolvedRef, UserId};

use crate::store::caller::Person;
use crate::store::tx::{Tx, WriteTx};
use crate::store::{Error, issue};

pub(super) async fn of_issue(tx: &mut Tx, issue: IssueId) -> Result<Vec<String>, Error> {
    let followers = sqlx::query_scalar!(
        "select m.username from followers_of($1) f join members m on m.id = f.user_id order by 1",
        issue.0,
    );
    Ok(followers.fetch_all(&mut *tx.db).await?)
}

pub async fn set(
    tx: &mut WriteTx,
    by: &Person,
    issue: &Ref,
    follows: bool,
) -> Result<Followers, Error> {
    let issue = issue::resolve(tx, issue)
        .await?
        .map_err(UnresolvedRef::in_path)?;
    sqlx::query!(
        "insert into subscriptions (issue_id, user_id, follows) values ($1, $2, $3)
         on conflict (workspace_id, issue_id, user_id) do update set follows = excluded.follows",
        issue.0,
        by.id.0,
        follows,
    )
    .execute(&mut *tx.db)
    .await?;
    Ok(Followers {
        followers: of_issue(tx, issue).await?,
    })
}

/// Subscribes `member` to `issues` without overriding prior explicit unsubscribes.
pub(super) async fn join(
    tx: &mut WriteTx,
    issues: &[IssueId],
    member: UserId,
) -> Result<(), Error> {
    if issues.is_empty() {
        return Ok(());
    }
    sqlx::query!(
        "insert into subscriptions (issue_id, user_id, follows)
         select issue_id, $2, true from unnest($1::uuid[]) as taken(issue_id) on conflict do nothing",
        &issues.iter().map(|issue| issue.0).collect::<Vec<_>>(),
        member.0,
    )
    .execute(&mut *tx.db)
    .await?;
    Ok(())
}

pub(super) async fn move_all(tx: &mut WriteTx, from: IssueId, to: IssueId) -> Result<(), Error> {
    sqlx::query!(
        "insert into subscriptions (issue_id, user_id, follows)
         select $2, user_id, true from followers_of($1) on conflict do nothing",
        from.0,
        to.0,
    )
    .execute(&mut *tx.db)
    .await?;
    Ok(())
}
