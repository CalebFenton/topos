use topos_api::{
    AcceptInvitation, Me, Name, Names, ObjectKind, Page, Problem, ProblemType, Ref, Role,
    UnresolvedRef, User, UserPatch, Username,
};
use uuid::Uuid;

use crate::store::caller::Person;
use crate::store::change::Logged;
use crate::store::page::whole;
use crate::store::tx::{Scope, Tx, WriteTx};
use crate::store::{Error, Session, names, token};

impl Logged for User {
    const OBJECT: ObjectKind = ObjectKind::User;

    fn id(&self) -> Uuid {
        self.id.0
    }

    fn handle(&self) -> Option<String> {
        Some(self.username.clone())
    }
}

pub async fn list(tx: &mut Tx) -> Result<Page<User>, Error> {
    let names = names::load(tx).await?;
    Ok(whole(tx, names.users))
}

pub async fn get(tx: &mut Tx, user: &Ref) -> Result<User, Error> {
    let names = names::load(tx).await?;
    Ok(names.user(user).map_err(UnresolvedRef::in_path)?.clone())
}

pub async fn me(tx: &mut Tx) -> Result<Me, Error> {
    let names = names::load(tx).await?;
    let me = names.user(&"me".into()).map_err(UnresolvedRef::in_path)?;
    Ok(Me {
        user: me.username.clone(),
        role: me.role,
        workspace: tx.caller.workspace_slug.clone(),
        token: token::mine(tx).await?,
    })
}

pub(super) async fn join(
    tx: &mut WriteTx,
    session: &Session,
    role: Role,
    accept: AcceptInvitation,
) -> Result<User, Error> {
    let AcceptInvitation {
        workspace_slug: _,
        name,
        username,
    } = accept;
    let names = names::load(tx).await?;
    let before = names.user_of(session.user);
    let username = username.0.map(Username::into_inner);
    let username = username.or_else(|| before.map(|user| user.username.clone()));
    let after = User {
        id: session.user,
        username: username.unwrap_or_else(|| {
            let taken = |name: &str| names.usernames.iter().any(|(_, other)| other == name);
            Username::of_email(&session.email).free(taken).into_inner()
        }),
        name: name.into_inner(),
        email: session.email.clone(),
        role,
        active: true,
        mail: before.is_some_and(|user| user.mail),
    };
    refuse_taken(&names, &after)?;
    save(tx, &after).await?;
    tx.record(Scope::default(), before, Some(&after));
    Ok(after)
}

pub async fn update(
    tx: &mut WriteTx,
    by: &Person,
    user: &Ref,
    patch: UserPatch,
) -> Result<User, Error> {
    let UserPatch {
        name,
        username,
        mail,
        role,
        expect,
    } = patch;
    let names = names::load(tx).await?;
    let before = names.active_user(user).map_err(UnresolvedRef::in_path)?;
    expect.check(before)?;
    if !role.is_absent() {
        by.admin()?;
    }
    let own = name.is_absent() && username.is_absent() && mail.is_absent();
    if before.id != by.id && !own {
        let detail = "Only the person changes their own name, username and mail.";
        return Err(Problem::new(ProblemType::Forbidden, detail).into());
    }
    let username = username.0.map(Username::into_inner);
    let after = User {
        username: username.unwrap_or_else(|| before.username.clone()),
        name: name.0.map_or_else(|| before.name.clone(), Name::into_inner),
        role: role.or(before.role),
        mail: mail.or(before.mail),
        ..before.clone()
    };
    refuse_taken(&names, &after)?;
    keep_an_admin(&names, &after)?;
    save(tx, &after).await?;
    tx.record(Scope::default(), Some(before), Some(&after));
    Ok(after)
}

/// Soft-removes a member and revokes their workspace tokens; keeps the row for
/// authorship and leaves cross-workspace sessions intact.
pub async fn remove(tx: &mut WriteTx, by: &Person, user: &Ref) -> Result<User, Error> {
    let names = names::load(tx).await?;
    let before = names.user(user).map_err(UnresolvedRef::in_path)?;
    if before.id != by.id {
        by.admin()?;
    }
    let after = User {
        active: false,
        ..before.clone()
    };
    if !before.active {
        return Ok(after);
    }
    keep_an_admin(&names, &after)?;
    sqlx::query!("delete from tokens where user_id = $1", after.id.0)
        .execute(&mut *tx.db)
        .await?;
    save(tx, &after).await?;
    tx.record(Scope::default(), Some(before), Some(&after));
    Ok(after)
}

pub(super) async fn save(tx: &mut WriteTx, user: &User) -> Result<(), Error> {
    sqlx::query!(
        "with kept as (
           insert into usernames (username, user_id) values ($2, $1) on conflict do nothing
         )
         insert into members (id, username, name, role, removed_at, email_notifications)
         values ($1, $2, $3, $4, case when not $5 then now() end, $6)
         on conflict (workspace_id, id) do update
           set username = excluded.username, name = excluded.name, role = excluded.role,
               removed_at = excluded.removed_at,
               email_notifications = excluded.email_notifications",
        user.id.0,
        user.username,
        user.name,
        user.role as _,
        user.active,
        user.mail,
    )
    .execute(&mut *tx.db)
    .await?;
    Ok(())
}

/// Rejects usernames held by another member, including former names in `usernames`.
fn refuse_taken(names: &Names, user: &User) -> Result<(), Problem> {
    let mut usernames = names.usernames.iter();
    match usernames.find(|(id, name)| *id != user.id && *name == user.username) {
        Some((_, name)) => Err(Problem::name_taken("username", name.clone())),
        None => Ok(()),
    }
}

/// Safe against concurrent mutual demotion because `WriteTx` holds the workspace lock.
fn keep_an_admin(names: &Names, after: &User) -> Result<(), Problem> {
    let others = names.users.iter().filter(|user| user.id != after.id);
    let mut admins = others
        .chain([after])
        .filter(|user| user.active && user.role == Role::Admin);
    if admins.next().is_some() {
        return Ok(());
    }
    let detail = "The workspace would have no admin. Make another member an admin first.";
    Err(Problem::new(ProblemType::LastAdmin, detail))
}
