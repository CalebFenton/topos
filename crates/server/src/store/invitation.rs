use jiff::SignedDuration;
use jiff_sqlx::ToSqlx as _;
use topos_api::{
    FieldCode, FieldViolation, Invitation, NewInvitations, Page, Problem, ProblemType, Ref, Role,
};

use crate::store::caller::Admin;
use crate::store::page::whole;
use crate::store::tx::{Tx, WriteTx};
use crate::store::{Error, names};

const LIFE: SignedDuration = SignedDuration::from_hours(14 * 24);

pub async fn list(tx: &mut Tx) -> Result<Page<Invitation>, Error> {
    let rows = sqlx::query!(
        r#"select i.email, i.role as "role: Role", m.username, i.created_at, i.expires_at
           from invitations i join members m on m.id = i.invited_by_user_id
           where i.expires_at > now() order by i.email"#
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let items = rows.into_iter().map(|row| Invitation {
        email: row.email,
        role: row.role,
        invited_by: row.username,
        created_at: row.created_at.to_jiff(),
        expires_at: row.expires_at.to_jiff(),
        email_sent: None,
    });
    let items = items.collect();
    Ok(whole(tx, items))
}

pub async fn create(
    tx: &mut WriteTx,
    _by: &Admin,
    new: NewInvitations,
) -> Result<Vec<Invitation>, Error> {
    let NewInvitations { emails, role } = new;
    let mut emails: Vec<_> = emails
        .iter()
        .map(|email| email.as_str().to_owned())
        .collect();
    let names = names::load(tx).await?;
    let member = |email: &str| names.users.iter().find(|u| u.active && u.email == email);
    let errors = emails.iter().enumerate().filter_map(|(place, email)| {
        let message = format!("{email} is in the workspace: {}.", member(email)?.username);
        Some(FieldViolation::new(
            format!("emails[{place}]"),
            FieldCode::InvalidValue,
            message,
        ))
    });
    let errors: Vec<_> = errors.collect();
    if !errors.is_empty() {
        return Err(Problem::invalid(errors).into());
    }
    emails.sort_unstable();
    emails.dedup();
    let expires_at = tx.now + LIFE;
    sqlx::query!(
        "with expired as (
           delete from invitations where expires_at <= $4 and email <> all ($1)
         )
         insert into invitations (email, role, invited_by_user_id, created_at, expires_at)
         select email, $2, $3, $4, $5 from unnest($1::text[]) email
         on conflict (workspace_id, email) do update
           set role = excluded.role, invited_by_user_id = excluded.invited_by_user_id,
               created_at = excluded.created_at, expires_at = excluded.expires_at",
        &emails,
        role as _,
        tx.caller.user as _,
        tx.now.to_sqlx() as _,
        expires_at.to_sqlx() as _,
    )
    .execute(&mut *tx.db)
    .await?;
    let by = tx.caller.user.and_then(|user| names.user_of(user));
    let invited_by = by.map_or_else(String::new, |user| user.username.clone());
    let created = emails.into_iter().map(|email| Invitation {
        email,
        role,
        invited_by: invited_by.clone(),
        created_at: tx.now,
        expires_at,
        email_sent: None,
    });
    Ok(created.collect())
}

pub async fn delete(tx: &mut WriteTx, _by: &Admin, email: &Ref) -> Result<(), Error> {
    let taken = take(tx, &email.as_str().to_lowercase()).await?;
    taken.map(drop).ok_or_else(|| {
        let detail = format!("No invitation for \"{email}\". `GET /invitations` has them all.");
        Problem::new(ProblemType::NotFound, detail).into()
    })
}

pub(super) async fn take(tx: &mut WriteTx, email: &str) -> Result<Option<Role>, Error> {
    let taken = sqlx::query_scalar!(
        r#"delete from invitations where email = $1 and expires_at > now()
           returning role as "role: Role""#,
        email,
    );
    Ok(taken.fetch_optional(&mut *tx.db).await?)
}
