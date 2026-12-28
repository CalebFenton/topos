use topos_api::{Favorite, IssueId, ObjectKind, Page, Ref, UnresolvedRef, UserId};
use uuid::Uuid;

use crate::store::page::whole;
use crate::store::tx::{Tx, WriteTx};
use crate::store::{Error, issue, names};

pub async fn list(tx: &mut Tx) -> Result<Page<Favorite>, Error> {
    let favorites = own(tx).await?;
    Ok(whole(tx, favorites))
}

pub(super) async fn own(tx: &mut Tx) -> Result<Vec<Favorite>, Error> {
    let favorites = sqlx::query_as!(
        Favorite,
        r#"select case when view_id is not null then 'view' when project_id is not null then 'project'
                    else 'issue' end as "object!: ObjectKind",
                  object_id as "id!"
           from favorites where user_id = $1 order by created_at, object_id"#,
        tx.caller.user as _,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    Ok(favorites)
}

pub enum Target {
    View(Ref),
    Project(Ref),
    Issue(Ref),
}

async fn find(tx: &mut Tx, target: &Target) -> Result<Favorite, Error> {
    let found = match target {
        Target::View(view) => {
            let names = names::load(tx).await?;
            names.view(view).map(|view| Favorite::view(view.id))
        }
        Target::Project(project) => {
            let names = names::load(tx).await?;
            let project = names.project(project);
            project.map(|project| Favorite::project(project.id))
        }
        Target::Issue(issue) => issue::resolve(tx, issue).await?.map(Favorite::issue),
    };
    Ok(found.map_err(UnresolvedRef::in_path)?)
}

pub async fn add(tx: &mut WriteTx, target: &Target) -> Result<Favorite, Error> {
    let favorite = find(tx, target).await?;
    let of = |object| (favorite.object == object).then_some(favorite.id);
    let user = tx.caller.user;
    let saved = sqlx::query!(
        "insert into favorites (user_id, view_id, project_id, issue_id) values ($1, $2, $3, $4)
         on conflict do nothing",
        user as _,
        of(ObjectKind::View),
        of(ObjectKind::Project),
        of(ObjectKind::Issue),
    )
    .execute(&mut *tx.db)
    .await?;
    if let Some(user) = user.filter(|_| saved.rows_affected() > 0) {
        tx.record_own(user);
    }
    Ok(favorite)
}

pub async fn remove(tx: &mut WriteTx, target: &Target) -> Result<(), Error> {
    let favorite = find(tx, target).await?;
    let user = tx.caller.user;
    let gone = sqlx::query!(
        "delete from favorites where user_id = $1 and object_id = $2",
        user as _,
        favorite.id,
    )
    .execute(&mut *tx.db)
    .await?;
    if let Some(user) = user.filter(|_| gone.rows_affected() > 0) {
        tx.record_own(user);
    }
    Ok(())
}

/// Deletes favorites explicitly instead of relying on `ON DELETE CASCADE` so
/// `record_own` notifies affected browsers.
pub(super) async fn remove_all(tx: &mut WriteTx, objects: &[Uuid]) -> Result<(), Error> {
    let owners = sqlx::query_scalar!(
        r#"delete from favorites where object_id = any($1) returning user_id as "user: UserId""#,
        objects,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    for user in owners {
        tx.record_own(user);
    }
    Ok(())
}

pub(super) async fn move_all(tx: &mut WriteTx, from: IssueId, to: IssueId) -> Result<(), Error> {
    let moved = sqlx::query_scalar!(
        r#"update favorites had set issue_id = $2 where issue_id = $1 and not exists
             (select from favorites has where has.user_id = had.user_id and has.issue_id = $2)
           returning user_id as "user: UserId""#,
        from.0,
        to.0,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    for user in moved {
        tx.record_own(user);
    }
    Ok(())
}
