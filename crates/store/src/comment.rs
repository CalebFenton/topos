use std::collections::BTreeSet;

use jiff::Timestamp;
use jiff_sqlx::ToSqlx;
use serde_json::json;
use sqlx::types::Json;
use topos_api::{
    Actor, Code, Comment, CommentBody, CommentId, CommentPatch, CommentQuery, CommentVersion,
    ImportComment, Imported, IssueId, Miss, Names, NewComment, NotificationReason, ObjectKind, Op,
    Page, Problem, Reason, Ref, TeamId, UserId,
};
use uuid::Uuid;

use crate::change::{Logged, trash_op};
use crate::import::{Lines, whose};
use crate::mention;
use crate::notification::{self, News};
use crate::page::{Paged, whole};
use crate::tx::{Scope, Tx, WriteTx};
use crate::{Error, description, issue};

impl Logged for Comment {
    const OBJECT: ObjectKind = ObjectKind::Comment;
    /// Omitted so erasing a comment leaves no body text in the change log. `edited_by` is the
    /// actor of the row that has the `version`.
    const LEFT_OUT: &'static [&'static str] = &["body", "mentions", "edited_by", "updated_at"];

    fn id(&self) -> Uuid {
        self.id.0
    }

    fn handle(&self) -> Option<String> {
        None
    }

    fn update(&self, after: &Self) -> Op {
        trash_op(self.trashed_at, after.trashed_at)
    }
}

pub(crate) struct Found {
    comment: Comment,
    author: Option<UserId>,
    mentions: BTreeSet<UserId>,
    issue: IssueId,
    scope: Scope,
    /// The issue, whose comments then are read-only.
    issue_trashed: bool,
}

pub async fn list(tx: &mut Tx, issue: &Ref, query: &CommentQuery) -> Result<Page<Comment>, Error> {
    let id = issue::resolve(tx, issue).await?.map_err(Miss::in_path)?;
    of_issue(tx, id, query).await
}

pub(crate) async fn of_issue(
    tx: &mut Tx,
    issue: IssueId,
    query: &CommentQuery,
) -> Result<Page<Comment>, Error> {
    let list = format!("comments {issue}");
    let paged = Paged::new(tx, query.limit, query.cursor.as_deref(), &list)?;
    let (after_time, after_id) = paged.after.clone().unzip();
    let after_time: Option<Timestamp> = after_time.flatten().and_then(|time| time.parse().ok());
    let ids = sqlx::query_scalar!(
        "select id from comments
         where issue_id = $1 and trashed_at is null
           and ($2::timestamptz is null or (created_at, id) > ($2, $3))
         order by created_at, id limit $4",
        issue.0,
        after_time.map(ToSqlx::to_sqlx) as _,
        after_id,
        paged.fetch(),
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let found = load(tx, &ids).await?;
    let comments = found.into_iter().map(|found| found.comment).collect();
    Ok(paged.page(comments, |last: &Comment| {
        (Some(last.created_at.to_string()), last.id.0)
    }))
}

pub async fn get(tx: &mut Tx, comment: &Ref) -> Result<Comment, Error> {
    Ok(find(tx, comment).await?.comment)
}

pub async fn create(tx: &mut WriteTx, issue: &Ref, new: NewComment) -> Result<Comment, Error> {
    let NewComment { id, body } = new;
    let issue = issue::writable(tx, issue).await?;
    let id = id.0.unwrap_or_else(CommentId::new);
    let created = add(tx, issue, id, &body.into_inner()).await?;
    let mut news = News::of(issue).comment(id);
    for user in created.mentions {
        news.name(user, NotificationReason::Mentioned);
    }
    news.follow(NotificationReason::Commented);
    notification::tell(tx, vec![news]).await?;
    Ok(created.comment)
}

/// Inserts and logs a comment without sending notifications; callers such as `create` notify.
pub(crate) async fn add(
    tx: &mut WriteTx,
    issue: IssueId,
    id: CommentId,
    body: &str,
) -> Result<Found, Error> {
    let mentions = mentions(tx, body).await?;
    let caller = &tx.caller;
    sqlx::query!(
        "insert into comments (id, issue_id, body, created_by, created_by_agent,
                               created_by_client, created_at, updated_at, mentions)
         values ($1, $2, $3, $4, $5, $6, $7, $7, $8)",
        id.0,
        issue.0,
        body,
        caller.user as _,
        caller.agent(),
        caller.client,
        tx.now.to_sqlx() as _,
        &mentions,
    )
    .execute(&mut *tx.db)
    .await?;
    let after = by_id(tx, id).await?;
    tx.record(after.scope, None, Some(&after.comment));
    Ok(after)
}

/// Stored on the comment row so issue reads do not re-parse comment Markdown.
async fn mentions(tx: &mut Tx, body: &str) -> Result<Vec<Uuid>, Error> {
    let of = mention::of(tx, &[body]).await?;
    Ok(of.into_iter().flatten().map(|user| user.0).collect())
}

pub async fn update(
    tx: &mut WriteTx,
    comment: &Ref,
    patch: CommentPatch,
) -> Result<Comment, Error> {
    let CommentPatch { body, expect } = patch;
    let before = writable(tx, comment).await?;
    if tx.caller.user != before.author {
        let detail = "Only the author of a comment edits it. Write a comment of your own.";
        return Err(Problem::new(Code::Forbidden, detail).into());
    }
    if before.comment.trashed_at.is_some() {
        let id = before.comment.id;
        let detail =
            format!("The comment is in the trash. Restore it first: POST /comments/{id}/restore.");
        let conflict = Problem::conflict(Reason::InTrash, detail);
        return Err(Problem {
            existing: Some(id.to_string()),
            ..conflict
        }
        .into());
    }
    expect.check(&before.comment)?;
    let body = body.0.map(CommentBody::into_inner);
    let Some(body) = body.filter(|body| *body != before.comment.body) else {
        return Ok(before.comment);
    };
    let mentions = mentions(tx, &body).await?;
    sqlx::query!(
        "with replaced as (
           insert into comment_versions (comment_id, version, body)
           select id, version, body from comments where id = $1)
         update comments set body = $2, version = version + 1, updated_at = $3, mentions = $4
         where id = $1",
        before.comment.id.0,
        body,
        tx.now.to_sqlx() as _,
        &mentions,
    )
    .execute(&mut *tx.db)
    .await?;
    let mut after = by_id(tx, before.comment.id).await?;
    // The log row that `load` reads this from is written at the end of the transaction.
    after.comment.edited_by = Some(Actor {
        user: before.comment.created_by.user.clone(),
        agent: tx.caller.agent(),
        client: tx.caller.client.clone(),
    });
    tx.record(after.scope, Some(&before.comment), Some(&after.comment));
    notification::resend(tx, after.comment.id.0).await?;
    let mut news = News::of(after.issue).comment(after.comment.id);
    for user in after.mentions.difference(&before.mentions) {
        news.name(*user, NotificationReason::Mentioned);
    }
    let by_agent = before.comment.created_by.agent;
    news.maker(
        &tx.caller,
        before.author,
        by_agent,
        NotificationReason::Changed,
    );
    notification::tell(tx, vec![news]).await?;
    Ok(after.comment)
}

/// Idempotent so deleting again does not reset the retention timer.
pub async fn trash(tx: &mut WriteTx, comment: &Ref) -> Result<(), Error> {
    let found = removable(tx, comment).await?;
    if found.comment.trashed_at.is_some() {
        return Ok(());
    }
    set_trashed(tx, &found, Some(tx.now)).await?;
    let id = found.comment.id;
    notification::remove_all(tx, &[id.0]).await?;
    let mut news = News::of(found.issue).comment(id);
    let by_agent = found.comment.created_by.agent;
    news.maker(
        &tx.caller,
        found.author,
        by_agent,
        NotificationReason::Trashed,
    );
    notification::tell(tx, vec![news]).await
}

pub async fn restore(tx: &mut WriteTx, comment: &Ref) -> Result<Comment, Error> {
    let found = removable(tx, comment).await?;
    if found.comment.trashed_at.is_none() {
        return Ok(found.comment);
    }
    set_trashed(tx, &found, None).await
}

async fn removable(tx: &mut WriteTx, comment: &Ref) -> Result<Found, Error> {
    let found = writable(tx, comment).await?;
    if tx.caller.user != found.author && !tx.caller.admin {
        let detail = "The author of a comment or an admin deletes it and puts it back. An agent's \
                      token does not act as an admin.";
        return Err(Problem::new(Code::Forbidden, detail).into());
    }
    Ok(found)
}

async fn set_trashed(
    tx: &mut WriteTx,
    before: &Found,
    trashed_at: Option<Timestamp>,
) -> Result<Comment, Error> {
    sqlx::query!(
        "update comments set trashed_at = $2 where id = $1",
        before.comment.id.0,
        trashed_at.map(ToSqlx::to_sqlx) as _,
    )
    .execute(&mut *tx.db)
    .await?;
    let after = Comment {
        trashed_at,
        ..before.comment.clone()
    };
    tx.record(before.scope, Some(&before.comment), Some(&after));
    Ok(after)
}

/// Purges one batch of comments trashed longer than `issue::KEPT`; returns `true` when none
/// remain.
pub(crate) async fn purge(tx: &mut WriteTx) -> Result<bool, Error> {
    let due = sqlx::query_scalar!(
        "select id from comments where trashed_at <= $1 order by trashed_at, id limit $2",
        (tx.now - issue::KEPT).to_sqlx() as _,
        issue::BATCH,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    if due.is_empty() {
        return Ok(true);
    }
    for found in load(tx, &due).await? {
        tx.record_erased(found.scope, &found.comment);
    }
    notification::remove_all(tx, &due).await?;
    sqlx::query!("delete from comments where id = any($1)", &due)
        .execute(&mut *tx.db)
        .await?;
    Ok(false)
}

pub async fn versions(tx: &mut Tx, comment: &Ref) -> Result<Page<CommentVersion>, Error> {
    let id = find(tx, comment).await?.comment.id;
    // An import logs the first text that it brings as its own.
    let rows = sqlx::query!(
        r#"select v.version, v.body, m.username as "username?",
                  case when c.op = 'create' then k.created_at else c.at end as "at!",
                  case when c.op = 'create' then k.created_by_agent else c.agent end as "agent!",
                  case when c.op = 'create' then k.created_by_client else c.client end as "client!"
           from comment_versions v
           join comments k on k.id = v.comment_id
           join changes c on c.object_id = v.comment_id
             and (c.changed #>> '{version,to}')::int = v.version
           left join members m
             on m.id = case when c.op = 'create' then k.created_by else c.user_id end
           where v.comment_id = $1 order by v.version desc"#,
        id.0,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let versions = rows.into_iter().map(|row| CommentVersion {
        version: row.version,
        actor: Actor {
            user: row.username,
            agent: row.agent,
            client: row.client,
        },
        at: row.at.to_jiff(),
        body: row.body,
    });
    let versions = versions.collect();
    Ok(whole(tx, versions))
}

pub async fn version(tx: &mut Tx, comment: &Ref, version: &Ref) -> Result<CommentVersion, Error> {
    let versions = versions(tx, comment).await?.items;
    let missing =
        format!("The comment has no replaced text \"{version}\". The present one is its `body`.");
    let found = description::pick_version(versions, |known| known.version, version, missing);
    Ok(found?)
}

pub(crate) async fn move_all(tx: &mut WriteTx, from: IssueId, to: IssueId) -> Result<(), Error> {
    let ids = of_issues(tx, &[from.0]).await?;
    let moved = load(tx, &ids).await?;
    sqlx::query!(
        "update comments set issue_id = $2 where issue_id = $1",
        from.0,
        to.0,
    )
    .execute(&mut *tx.db)
    .await?;
    let there = load(tx, &ids).await?;
    for (before, after) in moved.iter().zip(&there) {
        tx.record(after.scope, Some(&before.comment), Some(&after.comment));
    }
    Ok(())
}

pub(crate) async fn erase_all(tx: &mut WriteTx, issue: IssueId) -> Result<(), Error> {
    let ids = of_issues(tx, &[issue.0]).await?;
    for found in load(tx, &ids).await? {
        tx.record_erased(found.scope, &found.comment);
    }
    Ok(())
}

async fn of_issues(tx: &mut Tx, issues: &[Uuid]) -> Result<Vec<Uuid>, Error> {
    let ids = sqlx::query_scalar!("select id from comments where issue_id = any($1)", issues);
    Ok(ids.fetch_all(&mut *tx.db).await?)
}

async fn find(tx: &mut Tx, comment: &Ref) -> Result<Found, Error> {
    let found = match comment.id() {
        Some(id) => load(tx, &[id]).await?.pop(),
        None => None,
    };
    let missing = || Problem::new(Code::NotFound, format!("No comment \"{comment}\"."));
    Ok(found.ok_or_else(missing)?)
}

async fn writable(tx: &mut Tx, comment: &Ref) -> Result<Found, Error> {
    let found = find(tx, comment).await?;
    if found.issue_trashed {
        return Err(Problem::in_trash(&found.comment.issue).into());
    }
    Ok(found)
}

async fn by_id(tx: &mut Tx, id: CommentId) -> Result<Found, Error> {
    let found = load(tx, &[id.0]).await?.pop();
    Ok(found.ok_or(sqlx::Error::RowNotFound)?)
}

/// Loads comments by ID (callers fetch IDs first so Postgres keeps one query plan).
async fn load(tx: &mut Tx, ids: &[Uuid]) -> Result<Vec<Found>, Error> {
    let rows = sqlx::query!(
        r#"select c.id as "id: CommentId", t.key || '-' || i.number as "issue!", c.body, c.version,
                  m.username as "user?", c.created_by_agent, c.created_by_client,
                  c.created_at, c.updated_at, c.created_by as "author: UserId",
                  i.id as "issue_id: IssueId", i.team_id as "team_id: TeamId",
                  i.trashed_at is not null as "issue_trashed!", c.trashed_at, c.mentions,
                  editor.username as "editor?", e.agent as "edited_by_agent?",
                  e.client as "edited_by_client?",
                  array(select username from members where id = any(c.mentions) order by 1)
                    as "mentioned!"
           from comments c
           -- First the comment, then its issue: see `load` in issue.rs.
           cross join lateral (select * from issues where id = c.issue_id offset 0) i
           join teams t on t.id = i.team_id
           left join members m on m.id = c.created_by
           -- Who wrote the present text, when that was an edit.
           left join lateral (
             select user_id, agent, client from changes
             where c.version > 1 and object_id = c.id and op = 'update'
               and (changed #>> '{version,to}')::int = c.version
             order by seq desc limit 1) e on true
           left join members editor on editor.id = e.user_id
           where c.id = any($1) order by c.created_at, c.id"#,
        ids,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let found = rows.into_iter().map(|row| Found {
        author: row.author,
        issue_trashed: row.issue_trashed,
        issue: row.issue_id,
        scope: Scope {
            team: Some(row.team_id),
            issue: Some(row.issue_id),
        },
        comment: Comment {
            id: row.id,
            issue: row.issue,
            body: row.body,
            version: row.version,
            mentions: row.mentioned,
            created_by: Actor {
                user: row.user,
                agent: row.created_by_agent,
                client: row.created_by_client,
            },
            created_at: row.created_at.to_jiff(),
            edited_by: row
                .edited_by_agent
                .zip(row.edited_by_client)
                .map(|(agent, client)| Actor {
                    user: row.editor,
                    agent,
                    client,
                }),
            updated_at: row.updated_at.to_jiff(),
            trashed_at: row.trashed_at.map(jiff_sqlx::Timestamp::to_jiff),
        },
        mentions: row.mentions.into_iter().map(UserId).collect(),
    });
    Ok(found.collect())
}

pub(crate) async fn import(
    tx: &mut WriteTx,
    names: &Names,
    comments: Vec<ImportComment>,
    done: &mut Imported,
) -> Result<(), Error> {
    let issues: Vec<_> = comments.iter().map(|line| &line.issue).collect();
    let issues = issue::resolve_all(tx, issues).await?;
    let mut lines = Lines::of("comments");
    let (mut rows, mut texts) = (Vec::new(), Vec::new());
    for line in comments {
        let whose = whose(names, &issues, &line.issue, &line.author);
        let row = line.id().and_then(|id| Ok((id, whose?)));
        let Some((id, (issue, user))) = lines.next(row) else {
            continue;
        };
        let ImportComment {
            issue: key,
            comment: NewComment { id: _, body },
            version,
            author,
            created_at,
            updated_at,
        } = line;
        rows.push(json!({
            "id": id, "issue_id": issue, "body": body, "version": version.or(1),
            "created_by": user, "created_by_agent": author.agent,
            "created_by_client": author.client, "created_at": created_at,
            "updated_at": updated_at.or(created_at)
        }));
        texts.push((id, key, body.into_inner()));
    }
    lines.done()?;
    let bodies: Vec<_> = texts.iter().map(|(.., body)| body.as_str()).collect();
    let mentions = mention::of(tx, &bodies).await?;
    for (row, mentions) in rows.iter_mut().zip(mentions) {
        row["mentions"] = json!(mentions);
    }
    let created = sqlx::query_scalar!(
        "insert into comments (id, issue_id, body, version, created_by, created_by_agent,
                               created_by_client, created_at, updated_at, mentions)
         select id, issue_id, body, version, created_by, created_by_agent,
                created_by_client, created_at, updated_at, mentions
         from jsonb_populate_recordset(null::comments, $1)
         on conflict (workspace_id, id) do nothing returning id",
        Json(rows) as _,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    done.count(created.len(), 0);
    let ids: Vec<_> = texts.iter().map(|(id, ..)| id.0).collect();
    let here = load(tx, &ids).await?;
    for (id, key, body) in texts {
        let found = here.iter().find(|found| found.comment.id == id);
        let found = found.ok_or(sqlx::Error::RowNotFound)?;
        if created.contains(&id.0) {
            tx.record(found.scope, None, Some(&found.comment));
        } else if found.comment.body == body {
            done.count(0, 1);
        } else {
            let left = format!("comment {id} on {key}: it is here with another text");
            done.left_out.push(left);
        }
    }
    Ok(())
}

pub(crate) async fn export(
    tx: &mut Tx,
    names: &Names,
    issues: &[Uuid],
) -> Result<Vec<ImportComment>, Error> {
    let ids = of_issues(tx, issues).await?;
    let comments = load(tx, &ids).await?.into_iter();
    let comments = comments.filter(|found| found.comment.trashed_at.is_none());
    Ok(comments
        .map(|found| ImportComment::of(found.comment, names))
        .collect())
}
