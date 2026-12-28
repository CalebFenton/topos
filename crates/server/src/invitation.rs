use crate::store::{invitation, workspace};
use axum::extract::Path;
use futures_util::future::join_all;
use topos_api::{Invitation, Invitations, NewInvitations, Page, Ref};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::request::{HandlerResult, Nothing, Read, Write};

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(delete))
}

/// List pending invitations by email address.
#[utoipa::path(get, path = "/invitations", operation_id = "list_invitations", tag = "invitations",
    responses((status = 200, body = Page<Invitation>)))]
async fn list(read: Read<Nothing>) -> HandlerResult {
    read.run(async |tx, Nothing {}| invitation::list(tx).await)
        .await
}

/// Invite people by email address and send invitation mail. Admin only.
///
/// Invitations expire after 14 days.
#[utoipa::path(post, path = "/invitations", operation_id = "create_invitations",
    tag = "invitations", security(("admin" = [])), request_body = NewInvitations,
    responses((status = 201, body = Invitations)))]
async fn create(write: Write<NewInvitations>) -> HandlerResult {
    let app = write.app().clone();
    let mut workspace = String::new();
    let (body, shape) = write
        .commit(async |tx, new| {
            let by = tx.admin()?;
            workspace = workspace::get(tx).await?.name;
            let items = invitation::create(tx, &by, new).await?;
            Ok(Invitations { items })
        })
        .await?;
    // Send mail after commit so no database lock waits on SMTP.
    let mut made: Invitations = serde_json::from_slice(&body).expect("written just now");
    let subject = format!("Join {workspace} on Topos");
    let mails = made.items.iter_mut().map(async |invitation| {
        let text = format!(
            "{} invites you to {workspace} on Topos.\n\n\
             Open {} and sign in with this address, {}. You get a code by mail; there is no \
             password. The invitation counts until {}.\n",
            invitation.invited_by,
            app.store.public_url(),
            invitation.email,
            invitation.expires_at.strftime("%-d %B %Y"),
        );
        let sent = app.mail.send(&invitation.email, &subject, text).await;
        invitation.email_sent = Some(sent);
    });
    join_all(mails).await;
    Ok(shape.reply(serde_json::to_vec(&made).expect("an API object serializes to JSON")))
}

/// Withdraw a pending invitation. Admin only.
#[utoipa::path(delete, path = "/invitations/{invitation}", operation_id = "delete_invitation",
    tag = "invitations", security(("admin" = [])), responses((status = 204)))]
async fn delete(Path(email): Path<Ref>, write: Write<Nothing>) -> HandlerResult {
    write
        .run(async |tx, Nothing {}| {
            let by = tx.admin()?;
            invitation::delete(tx, &by, &email).await
        })
        .await
}
