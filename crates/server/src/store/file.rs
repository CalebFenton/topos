//! File metadata; bytes live on disk as long as there is a row, and DB triggers
//! maintain `file_uses` and delete files once no object references them.

use jiff::Timestamp;
use jiff_sqlx::ToSqlx;
use topos_api::{
    Actor, File, FileId, FileName, IssueId, NotificationReason, ObjectKind, Op, Problem,
    ProblemType, Ref, TeamId, UserId,
};
use uuid::Uuid;

use crate::store::change::{Logged, trash_op};
use crate::store::notification::{self, News};
use crate::store::tx::{Scope, Tx, WriteTx};
use crate::store::{Error, issue};

/// Only the trash and erasure are logged, as `named_in` scopes them; creation is
/// implicit in the text change that references the file.
impl Logged for File {
    const OBJECT: ObjectKind = ObjectKind::File;
    const LEFT_OUT: &'static [&'static str] = &["markdown"];

    fn id(&self) -> Uuid {
        self.id.0
    }

    /// The name, which history shows and the diff of a trashed file does not have.
    fn handle(&self) -> Option<String> {
        Some(self.name.clone())
    }

    fn update(&self, after: &Self) -> Op {
        trash_op(self.trashed_at, after.trashed_at)
    }
}

#[derive(Debug)]
pub struct Stored {
    pub id: FileId,
    pub content_type: &'static str,
    pub size: i64,
}

pub async fn create(tx: &mut WriteTx, stored: &Stored, name: FileName) -> Result<File, Error> {
    let Stored {
        id,
        content_type,
        size,
    } = stored;
    let caller = &tx.caller;
    sqlx::query!(
        "insert into files (id, name, content_type, size, created_by_user_id, created_by_is_agent,
                            created_by_client, created_at)
         values ($1, $2, $3, $4, $5, $6, $7, $8)",
        id.0,
        name.as_str(),
        content_type,
        size,
        caller.user as _,
        caller.agent(),
        caller.client,
        tx.now.to_sqlx() as _,
    )
    .execute(&mut *tx.db)
    .await?;
    let file = load(tx, &[id.0]).await?.pop();
    Ok(file.ok_or(sqlx::Error::RowNotFound)?.0)
}

pub async fn metadata(tx: &mut Tx, file: &Ref) -> Result<File, Error> {
    Ok(find(tx, file).await?.0)
}

/// A file whose bytes may be read, which those of a trashed one may not.
pub async fn readable(tx: &mut Tx, file: &Ref) -> Result<File, Error> {
    let (file, _) = find(tx, file).await?;
    if file.trashed_at.is_some() {
        let File { id, name, .. } = file;
        let detail = format!(
            "The file \"{name}\" is in the trash. Restore it first: POST /files/{id}/restore."
        );
        return Err(Problem::new(ProblemType::NotFound, detail).into());
    }
    Ok(file)
}

/// Leaves the Markdown that names the file as it is. Idempotent so deleting
/// again does not reset the retention timer.
pub async fn trash(tx: &mut WriteTx, file: &Ref) -> Result<(), Error> {
    let (file, owner) = removable(tx, file).await?;
    if file.trashed_at.is_some() {
        return Ok(());
    }
    let named = set_trashed(tx, &file, Some(tx.now)).await?;
    let news = named.into_iter().map(|issue| {
        let mut news = News::of(issue);
        let by_agent = file.created_by.agent;
        news.maker(&tx.caller, owner, by_agent, NotificationReason::FileTrashed);
        news
    });
    let news = news.collect();
    notification::tell(tx, news).await
}

pub async fn restore(tx: &mut WriteTx, file: &Ref) -> Result<File, Error> {
    let (file, _) = removable(tx, file).await?;
    if file.trashed_at.is_some() {
        set_trashed(tx, &file, None).await?;
    }
    Ok(File {
        trashed_at: None,
        ..file
    })
}

async fn removable(tx: &mut WriteTx, file: &Ref) -> Result<(File, Option<UserId>), Error> {
    let (file, owner) = find(tx, file).await?;
    if tx.caller.user != owner && !tx.caller.admin() {
        let detail = "Whoever uploaded a file or an admin deletes it and puts it back. An agent's \
                      token does not act as an admin.";
        return Err(Problem::new(ProblemType::Forbidden, detail).into());
    }
    Ok((file, owner))
}

/// Returns the issues that name the file.
async fn set_trashed(
    tx: &mut WriteTx,
    before: &File,
    trashed_at: Option<Timestamp>,
) -> Result<Vec<IssueId>, Error> {
    sqlx::query!(
        "update files set trashed_at = $2 where id = $1",
        before.id.0,
        trashed_at.map(ToSqlx::to_sqlx) as _,
    )
    .execute(&mut *tx.db)
    .await?;
    let after = File {
        trashed_at,
        ..before.clone()
    };
    let named = named_in(tx, &[before.id.0]).await?;
    for (_, scope) in &named {
        tx.record(*scope, Some(before), Some(&after));
    }
    Ok(named
        .into_iter()
        .filter_map(|(_, scope)| scope.issue)
        .collect())
}

/// Where a change of each file is logged: for each issue whose texts or comments name
/// it, or once for the workspace when none does, as for a file of a project.
async fn named_in(tx: &mut Tx, files: &[Uuid]) -> Result<Vec<(Uuid, Scope)>, Error> {
    let rows = sqlx::query!(
        r#"select asked.id as "file!", i.id as "issue?: IssueId", i.team_id as "team?: TeamId"
           from unnest($1::uuid[]) as asked(id)
           left join (
             select file_id, issue_id from file_uses
             where file_id = any($1) and issue_id is not null
             union
             select u.file_id, c.issue_id from file_uses u join comments c on c.id = u.comment_id
             where u.file_id = any($1)) named on named.file_id = asked.id
           left join issues i on i.id = named.issue_id order by i.id, asked.id"#,
        files,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let named = rows.into_iter().map(|row| {
        let scope = Scope {
            team: row.team,
            previous_team: None,
            issue: row.issue,
        };
        (row.file, scope)
    });
    Ok(named.collect())
}

/// The issue that stays holds the earlier texts of the one that goes, and so
/// what they name.
pub(super) async fn move_all(tx: &mut Tx, from: IssueId, to: IssueId) -> Result<(), Error> {
    sqlx::query!(
        "insert into file_uses (file_id, issue_id)
         select file_id, $2 from file_uses where issue_id = $1 on conflict do nothing",
        from.0,
        to.0,
    )
    .execute(&mut *tx.db)
    .await?;
    Ok(())
}

pub(super) async fn of_issue(tx: &mut Tx, issue: IssueId) -> Result<Vec<File>, Error> {
    let ids = sqlx::query_scalar!(
        "select file_id from file_uses where issue_id = $1
         union
         select u.file_id from comments c join file_uses u on u.comment_id = c.id
         where c.issue_id = $1 and c.trashed_at is null",
        issue.0,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let ids: Vec<_> = ids.into_iter().flatten().collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let files = load(tx, &ids).await?.into_iter().map(|(file, _)| file);
    Ok(files.filter(|file| file.trashed_at.is_none()).collect())
}

pub async fn known(tx: &mut Tx, ids: &[Uuid]) -> Result<Vec<Uuid>, Error> {
    let known = sqlx::query_scalar!("select id from files where id = any($1)", ids);
    Ok(known.fetch_all(&mut *tx.db).await?)
}

/// Purges one batch of files trashed longer than `issue::KEPT`, and of uploads that nothing
/// has named for as long, so unsent client drafts keep their files; returns `true` when none
/// remain.
pub(super) async fn purge(tx: &mut WriteTx) -> Result<bool, Error> {
    let due = sqlx::query_scalar!(
        "select id from files f
         where trashed_at <= $1 or (trashed_at is null and created_at <= $1
           and not exists (select from file_uses u where u.file_id = f.id))
         order by trashed_at, id limit $2",
        (tx.now - issue::KEPT).to_sqlx() as _,
        issue::BATCH,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    if due.is_empty() {
        return Ok(true);
    }
    let files = load(tx, &due).await?;
    for (id, scope) in named_in(tx, &due).await? {
        if let Some((file, _)) = files.iter().find(|(file, _)| file.id.0 == id) {
            tx.record_erased(scope, file);
        }
    }
    sqlx::query!("delete from files where id = any($1)", &due)
        .execute(&mut *tx.db)
        .await?;
    Ok(false)
}

async fn find(tx: &mut Tx, file: &Ref) -> Result<(File, Option<UserId>), Error> {
    let found = match file.id() {
        Some(id) => load(tx, &[id]).await?.pop(),
        None => None,
    };
    let missing = || Problem::new(ProblemType::NotFound, format!("No file \"{file}\"."));
    Ok(found.ok_or_else(missing)?)
}

async fn load(tx: &mut Tx, ids: &[Uuid]) -> Result<Vec<(File, Option<UserId>)>, Error> {
    let rows = sqlx::query!(
        r#"select f.id as "id: FileId", f.name, f.content_type, f.size, m.username as "user?",
                  f.created_by_user_id as "created_by_user_id: UserId", f.created_by_is_agent, f.created_by_client,
                  f.created_at, f.trashed_at
           from files f left join members m on m.id = f.created_by_user_id
           where f.id = any($1) order by f.created_at, f.id"#,
        ids,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let files = rows.into_iter().map(|row| {
        let file = File {
            id: row.id,
            markdown: File::markdown(row.id, &row.name, &row.content_type),
            name: row.name,
            content_type: row.content_type,
            size: row.size,
            created_by: Actor {
                user: row.user,
                agent: row.created_by_is_agent,
                client: row.created_by_client,
            },
            created_at: row.created_at.to_jiff(),
            trashed_at: row.trashed_at.map(jiff_sqlx::Timestamp::to_jiff),
        };
        (file, row.created_by_user_id)
    });
    Ok(files.collect())
}
