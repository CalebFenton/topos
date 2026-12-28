use jiff::{SignedDuration, Timestamp};
use jiff_sqlx::ToSqlx as _;
use topos_api::{Notification, UserId};
use uuid::Uuid;

use super::shown;
use crate::store::tx::WriteTx;
use crate::store::{Caller, Error, Store};

/// Retry backoff after a failed or interrupted send.
const AGAIN: SignedDuration = SignedDuration::from_mins(10);

/// Age cutoff after which unread notifications are never mailed (also bounds
/// backlog when a member re-enables mail).
const GIVEN_UP: SignedDuration = SignedDuration::from_hours(3 * 24);

#[derive(Debug)]
pub struct Digest {
    pub to: String,
    pub workspace: String,
    /// Non-empty.
    pub notifications: Vec<Notification>,
    pub settings: String,
    /// Notification IDs to mark `mail_done`, including overflow beyond `MOST`.
    taken: Vec<Uuid>,
}

impl Store {
    pub async fn mail_due(
        &self,
        topos: &Caller,
        delay: SignedDuration,
    ) -> Result<Vec<UserId>, Error> {
        let look = async |tx: &mut _| due(tx, Timestamp::now(), delay).await;
        let (due, _) = self.read(topos, look).await?;
        Ok(due.into_iter().map(|(user, _)| user).collect())
    }

    /// Claims a member's due digest by stamping `mail_tried_at`, blocking other
    /// servers for `AGAIN` until `mailed` commits.
    pub async fn take_mail(
        &self,
        topos: &Caller,
        member: UserId,
        delay: SignedDuration,
    ) -> Result<Option<Digest>, Error> {
        let mut digest = None;
        self.write(topos, None, 200, async |tx| {
            let now = tx.now;
            let mut due = due(tx, now, delay).await?.into_iter();
            if let Some((_, to)) = due.find(|(user, _)| *user == member) {
                digest = take(tx, member, to).await?;
            }
            Ok(())
        })
        .await?;
        Ok(digest)
    }

    pub async fn mailed(&self, topos: &Caller, digest: &Digest) -> Result<(), Error> {
        let done = async |tx: &mut WriteTx| no_mail(tx, &digest.taken).await;
        self.write(topos, None, 200, done).await?;
        Ok(())
    }
}

async fn no_mail(tx: &mut WriteTx, notifications: &[Uuid]) -> Result<(), Error> {
    sqlx::query!(
        "update notifications set mail_done = true where id = any($1)",
        notifications
    )
    .execute(&mut *tx.db)
    .await?;
    Ok(())
}

async fn due(
    tx: &mut crate::store::Tx,
    now: Timestamp,
    delay: SignedDuration,
) -> Result<Vec<(UserId, String)>, Error> {
    let due = sqlx::query!(
        r#"select distinct m.id as "id: UserId", u.email
           from notifications n
           join members m on m.id = n.user_id and m.email_notifications and m.removed_at is null
           join users u on u.id = m.id
           cross join lateral (select trashed_at from issues where id = n.issue_id offset 0) i
           where not n.mail_done and n.created_at between $1 and $2
             and (i.trashed_at is null or n.created_at >= i.trashed_at)
             and (n.mail_tried_at is null or n.mail_tried_at < $3)"#,
        (now - GIVEN_UP).to_sqlx() as _,
        (now - delay).to_sqlx() as _,
        (now - AGAIN).to_sqlx() as _,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    Ok(due.into_iter().map(|row| (row.id, row.email)).collect())
}

/// Claims notifications and builds a digest; marks them `mail_done` and returns
/// `None` if all fall outside the `MOST` inbox cap.
async fn take(tx: &mut WriteTx, user: UserId, to: String) -> Result<Option<Digest>, Error> {
    let taken = sqlx::query_scalar!(
        r#"update notifications n set mail_tried_at = $2
           where n.user_id = $1 and not n.mail_done and n.created_at >= $3 and exists (
             select from issues i where i.id = n.issue_id
               and (i.trashed_at is null or n.created_at >= i.trashed_at))
           returning n.id as "id: Uuid""#,
        user.0,
        tx.now.to_sqlx() as _,
        (tx.now - GIVEN_UP).to_sqlx() as _,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let mut notifications = shown(tx, user).await?;
    notifications.retain(|told| taken.contains(&told.id.0));
    if notifications.is_empty() {
        no_mail(tx, &taken).await?;
        return Ok(None);
    }
    let names = crate::store::names::load(tx).await?;
    let (url, slug) = (&tx.public_url, &tx.caller.workspace_slug);
    Ok(Some(Digest {
        to,
        workspace: names.workspace.name,
        notifications,
        settings: format!("{url}/{slug}/settings/people"),
        taken,
    }))
}
