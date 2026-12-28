use std::collections::BTreeMap;

use jiff::{SignedDuration, Timestamp};
use jiff_sqlx::ToSqlx as _;
use topos_api::{
    Actor, CommentId, InboxState, IssueId, Notification, NotificationQuery, NotificationReason,
    NotificationRow, NotificationsPatch, Page, TeamId, TrashedIssue, UnresolvedRefs, UserId,
};
use uuid::Uuid;

use crate::store::caller::Person;
use crate::store::page::whole;
use crate::store::tx::{Tx, WriteTx};
use crate::store::{Caller, Error, issue, mention, names};

mod mail;

pub use mail::Digest;

/// Max notifications kept per member (browser sync resends the full inbox on change).
const MOST: i64 = 500;

/// Plain-text preview cap (`SHOWN`) and raw SQL prefix (`READ`, oversized to cover Markdown syntax).
const SHOWN: usize = 300;
const READ: i32 = 1000;

const KEPT: SignedDuration = SignedDuration::from_hours(30 * 24);

pub(super) struct News {
    issue: IssueId,
    comment: Option<CommentId>,
    named: BTreeMap<UserId, NotificationReason>,
    followers: Option<NotificationReason>,
}

impl News {
    pub fn of(issue: IssueId) -> Self {
        Self {
            issue,
            comment: None,
            named: BTreeMap::new(),
            followers: None,
        }
    }

    pub fn comment(self, comment: CommentId) -> Self {
        Self {
            comment: Some(comment),
            ..self
        }
    }

    /// Keeps the first reason recorded for `user`; call in descending priority order.
    pub fn name(&mut self, user: UserId, reason: NotificationReason) {
        self.named.entry(user).or_insert(reason);
    }

    /// Names the person who made what an agent now changes, closes or takes away.
    pub fn maker(
        &mut self,
        caller: &Caller,
        made_by: Option<UserId>,
        made_by_agent: bool,
        reason: NotificationReason,
    ) {
        if let Some(person) = made_by.filter(|_| caller.agent() && !made_by_agent) {
            self.name(person, reason);
        }
    }

    pub fn follow(&mut self, reason: NotificationReason) {
        self.followers = Some(reason);
    }
}

/// Emits at most one notification per `(user, issue)`. Suppresses
/// self-notifications except when an agent explicitly names its own user.
/// Mentioned users are auto-subscribed unless they have an existing opt-out row.
pub(super) async fn tell(tx: &mut WriteTx, news: Vec<News>) -> Result<(), Error> {
    let (writer, agent) = (tx.caller.user, tx.caller.agent());
    let (mut issues, mut users, mut reasons, mut comments) = (vec![], vec![], vec![], vec![]);
    for News {
        issue,
        comment,
        named,
        followers,
    } in news
    {
        let named = named.into_iter().map(|(user, reason)| (Some(user), reason));
        // A row without a user stands for everyone who follows.
        let all = named.chain(followers.map(|reason| (None, reason)));
        for (user, reason) in all.filter(|(user, _)| agent || user.is_none() || *user != writer) {
            issues.push(issue.0);
            users.push(user.map(|user| user.0));
            reasons.push(reason);
            comments.push(comment.map(|comment| comment.0));
        }
    }
    if issues.is_empty() {
        return Ok(());
    }
    let told = sqlx::query_scalar!(
        r#"with news as (
             select * from unnest($1::uuid[], $2::uuid[], $3::text[], $4::uuid[])
               as n(issue_id, user_id, reason, comment_id)
           ), followed as (
             insert into subscriptions (issue_id, user_id, follows)
             select issue_id, user_id, true from news
             where user_id is not null and reason = 'mentioned' on conflict do nothing
           ), told as (
             select n.issue_id, n.user_id, n.reason, n.comment_id
             from news n join members m on m.id = n.user_id and m.removed_at is null
             union all
             select n.issue_id, f.user_id, n.reason, n.comment_id
             from news n cross join lateral followers_of(n.issue_id) f
             where n.user_id is null and f.user_id is distinct from $5 and not exists (
               select from news o where o.issue_id = n.issue_id and o.user_id = f.user_id)
           )
           insert into notifications (id, user_id, issue_id, comment_id, reason, created_by_user_id,
                                      created_by_is_agent, created_by_client, created_at)
           select uuidv7(), user_id, issue_id, comment_id, reason, $5, $6, $7, $8 from told
           returning user_id as "user: UserId""#,
        &issues,
        &users as _,
        &reasons as _,
        &comments as _,
        writer as _,
        agent,
        tx.caller.client,
        tx.now.to_sqlx() as _,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    for user in told {
        tx.record_own(user);
    }
    Ok(())
}

struct Told {
    row: NotificationRow,
    key: String,
    title: String,
    /// Its issue went to the trash after it.
    hidden: bool,
}

async fn load(tx: &mut Tx, user: Option<UserId>) -> Result<Vec<Told>, Error> {
    let rows = sqlx::query!(
        r#"select n.id as "id: Uuid", n.issue_id as "issue_id: IssueId",
                  n.reason as "reason: NotificationReason",
                  n.comment_id as "comment_id: CommentId", left(c.body, $3) as text,
                  n.created_by_user_id as "created_by_user_id: UserId", n.created_by_is_agent, n.created_by_client,
                  n.created_at, n.read_at,
                  t.key || '-' || i.number as "key!", i.title,
                  i.team_id as "team_id: TeamId", i.number, i.trashed_at
           from (select * from notifications where user_id = $1
                 order by read_at is not null, created_at desc, id desc limit $2) n
           -- First the notification, then its issue: see `load` in issue.rs.
           cross join lateral (select * from issues where id = n.issue_id offset 0) i
           join teams t on t.id = i.team_id
           left join lateral (select body from comments where id = n.comment_id offset 0) c on true
           order by n.read_at is not null, n.created_at desc, n.id desc"#,
        user as _,
        MOST,
        READ,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let told = rows.into_iter().map(|row| {
        let created_at = row.created_at.to_jiff();
        let trashed_at = row.trashed_at.map(jiff_sqlx::Timestamp::to_jiff);
        let hidden = trashed_at.is_some_and(|trashed_at| created_at < trashed_at);
        let trashed = trashed_at.filter(|_| !hidden).map(|_| TrashedIssue {
            team_id: row.team_id,
            number: row.number,
            title: row.title.clone(),
        });
        Told {
            key: row.key,
            title: row.title,
            hidden,
            row: NotificationRow {
                id: topos_api::NotificationId(row.id),
                issue_id: row.issue_id,
                reason: row.reason,
                comment_id: row.comment_id,
                text: row.text.map(|text| mention::plain(&text, SHOWN)),
                created_by_user_id: row.created_by_user_id,
                created_by_is_agent: row.created_by_is_agent,
                created_by_client: row.created_by_client,
                created_at,
                read_at: row.read_at.map(jiff_sqlx::Timestamp::to_jiff),
                trashed,
            },
        }
    });
    Ok(told.collect())
}

/// Includes those that a trashed issue hides: the browser hides them too, as it
/// holds no such issue.
pub(super) async fn own(tx: &mut Tx) -> Result<Vec<NotificationRow>, Error> {
    let user = tx.caller.user;
    Ok(load(tx, user)
        .await?
        .into_iter()
        .map(|told| told.row)
        .collect())
}

pub async fn list(tx: &mut Tx, query: NotificationQuery) -> Result<Page<Notification>, Error> {
    let NotificationQuery { unread } = query;
    let user = tx.caller.user;
    let mut told = shown(tx, user).await?;
    told.retain(|told| unread.is_none_or(|unread| told.read_at.is_none() == unread));
    Ok(whole(tx, told))
}

async fn shown(tx: &mut Tx, user: impl Into<Option<UserId>>) -> Result<Vec<Notification>, Error> {
    let told = load(tx, user.into()).await?;
    let names = names::load(tx).await?;
    let base = format!("{}/{}/issue", tx.public_url, tx.caller.workspace_slug);
    let shown = told.into_iter().filter(|told| !told.hidden).map(|told| {
        let Told {
            row, key, title, ..
        } = told;
        let actor = row.created_by_user_id.and_then(|user| names.user_of(user));
        Notification {
            id: row.id,
            reason: row.reason,
            url: format!("{base}/{key}"),
            issue: key,
            title,
            trashed: row.trashed.is_some(),
            comment: row.comment_id,
            text: row.text,
            actor: Actor {
                user: actor.map(|user| user.username.clone()),
                agent: row.created_by_is_agent,
                client: row.created_by_client,
            },
            created_at: row.created_at,
            read_at: row.read_at,
        }
    });
    Ok(shown.collect())
}

/// Sets `mail_done = true` even when marking unread so an already-seen
/// notification does not trigger mail again.
pub async fn update(
    tx: &mut WriteTx,
    by: &Person,
    patch: NotificationsPatch,
) -> Result<InboxState, Error> {
    let NotificationsPatch {
        read,
        issues,
        until,
    } = patch;
    let issues = match issues.0 {
        None => None,
        Some(issues) => {
            let found = issue::resolve_all(tx, &issues).await?;
            let mut unresolved = UnresolvedRefs::default();
            let find = |issue: &_| {
                found
                    .id(issue)
                    .ok_or_else(|| topos_api::UnresolvedRef::issue(issue))
            };
            let ids = unresolved.check_all("issues", &issues, find);
            unresolved.done()?;
            Some(ids.into_iter().map(|id| id.0).collect::<Vec<_>>())
        }
    };
    let changed = sqlx::query!(
        "update notifications set read_at = case when $2 then $3::timestamptz end, mail_done = true
         where user_id = $1 and (read_at is null) = $2
           and ($4::uuid[] is null or issue_id = any($4))
           and ($5::timestamptz is null or created_at <= $5)",
        by.id.0,
        read,
        tx.now.to_sqlx() as _,
        issues.as_deref(),
        until.0.map(Timestamp::to_sqlx) as _,
    )
    .execute(&mut *tx.db)
    .await?;
    if changed.rows_affected() > 0 {
        tx.record_own(by.id);
    }
    let told = shown(tx, by.id).await?;
    let unread = told.iter().filter(|told| told.read_at.is_none()).count();
    Ok(InboxState { unread })
}

/// Sends the inboxes that show `object` again: a comment, or an issue.
pub(super) async fn resend(tx: &mut WriteTx, object: Uuid) -> Result<(), Error> {
    let users = sqlx::query_scalar!(
        r#"select user_id as "user: UserId" from notifications
           where issue_id = $1 or comment_id = $1"#,
        object,
    );
    for user in users.fetch_all(&mut *tx.db).await? {
        tx.record_own(user);
    }
    Ok(())
}

/// Deletes explicitly instead of relying on `ON DELETE CASCADE` so `record_own`
/// notifies affected browsers.
pub(super) async fn remove_all(tx: &mut WriteTx, objects: &[Uuid]) -> Result<(), Error> {
    let users = sqlx::query_scalar!(
        r#"delete from notifications where issue_id = any($1) or comment_id = any($1)
           returning user_id as "user: UserId""#,
        objects,
    );
    for user in users.fetch_all(&mut *tx.db).await? {
        tx.record_own(user);
    }
    Ok(())
}

pub(super) async fn move_all(tx: &mut WriteTx, from: IssueId, to: IssueId) -> Result<(), Error> {
    let users = sqlx::query_scalar!(
        r#"update notifications set issue_id = $2 where issue_id = $1
           returning user_id as "user: UserId""#,
        from.0,
        to.0,
    );
    for user in users.fetch_all(&mut *tx.db).await? {
        tx.record_own(user);
    }
    Ok(())
}

pub(super) async fn prune(tx: &mut WriteTx) -> Result<(), Error> {
    let users = sqlx::query_scalar!(
        r#"delete from notifications where read_at < $1 or id in (
             select id from (
               select id, row_number() over (
                 partition by user_id order by read_at is not null, created_at desc, id desc) as place
               from notifications) placed
             where place > $2)
           returning user_id as "user: UserId""#,
        (tx.now - KEPT).to_sqlx() as _,
        MOST,
    );
    for user in users.fetch_all(&mut *tx.db).await? {
        tx.record_own(user);
    }
    Ok(())
}
