use std::collections::BTreeSet;
use std::fmt::Write as _;

use crate::store::notification::Digest;
use crate::store::{Caller, Error, Store, notification, subscription};
use axum::extract::Path;
use jiff::SignedDuration;
use tokio_util::sync::CancellationToken;
use topos_api::{
    Followers, InboxState, Notification, NotificationQuery, NotificationsPatch, Page, Ref,
};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::mail::Mail;
use crate::request::{HandlerResult, Nothing, Read, Write};

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(list, update))
        .routes(routes!(follow, unfollow))
}

/// List up to 500 notifications, unread first, newest first within each group.
///
/// An agent token sees its user's notifications. Users are not notified of their
/// own writes, except when their agent mentions them, assigns them an issue,
/// moves an issue to review, or edits text they marked as read. An agent that
/// rewrites, closes, merges, or trashes an issue, comment, or file that a person
/// made notifies that person, also when it is their own agent. To ask your user
/// something, mention them in a comment. Cycle transitions and status deletions do
/// not notify. Read notifications are deleted after 30 days.
#[utoipa::path(get, path = "/notifications", operation_id = "listNotifications", tag = "inbox",
    params(NotificationQuery), responses((status = 200, body = Page<Notification>)))]
async fn list(read: Read<NotificationQuery>) -> HandlerResult {
    read.run(async |tx, query| notification::list(tx, *query).await)
        .await
}

/// Mark notifications as read or unread.
#[utoipa::path(patch, path = "/notifications", operation_id = "updateNotifications",
    tag = "inbox", security(("person" = [])), request_body = NotificationsPatch,
    responses((status = 200, body = InboxState)))]
async fn update(write: Write<NotificationsPatch>) -> HandlerResult {
    write
        .run(async |tx, patch| {
            let by = tx.person()?;
            notification::update(tx, &by, patch).await
        })
        .await
}

/// Follow an issue to receive notifications on comments, PR reviews, and closure.
///
/// You automatically follow issues you create, are assigned to, are mentioned in,
/// or that your agent starts. Reassigning an issue removes auto-follow unless
/// another rule still applies.
#[utoipa::path(put, path = "/issues/{issue}/subscription", operation_id = "followIssue", tag = "inbox",
    security(("person" = [])),
    responses((status = 200, body = Followers)))]
async fn follow(Path(issue): Path<Ref>, write: Write<Nothing>) -> HandlerResult {
    write
        .run(async |tx, Nothing {}| {
            let by = tx.person()?;
            subscription::set(tx, &by, &issue, true).await
        })
        .await
}

/// Stop following an issue, even if you created it or are assigned to it.
///
/// Direct mentions still notify you without re-following the issue.
#[utoipa::path(delete, path = "/issues/{issue}/subscription", operation_id = "unfollowIssue",
    tag = "inbox", security(("person" = [])), responses((status = 200, body = Followers)))]
async fn unfollow(Path(issue): Path<Ref>, write: Write<Nothing>) -> HandlerResult {
    write
        .run(async |tx, Nothing {}| {
            let by = tx.person()?;
            subscription::set(tx, &by, &issue, false).await
        })
        .await
}

/// Send one digest email per user for notifications unread for at least `delay`.
///
/// Failed sends retry on a later round. On shutdown, finishes the current email then stops.
pub async fn mail_unread(
    store: &Store,
    mail: &Mail,
    delay: SignedDuration,
    stopping: &CancellationToken,
) -> Result<(), Error> {
    for topos in store.list_workspaces().await? {
        let round = mail_members(store, mail, &topos, delay, stopping).await;
        // Continue to remaining workspaces if one fails (for example, locked by an import).
        if let Err(error) = round {
            let workspace = topos.workspace_slug();
            tracing::warn!(?error, workspace, "mailing what is unread did not finish");
        }
    }
    Ok(())
}

async fn mail_members(
    store: &Store,
    mail: &Mail,
    topos: &Caller,
    delay: SignedDuration,
    stopping: &CancellationToken,
) -> Result<(), Error> {
    for member in store.mail_due(topos, delay).await? {
        if stopping.is_cancelled() {
            break;
        }
        let Some(digest) = store.take_mail(topos, member, delay).await? else {
            continue;
        };
        let (subject, text) = (subject(&digest), text(&digest));
        if mail.send(&digest.to, &subject, text).await {
            store.mailed(topos, &digest).await?;
        }
    }
    Ok(())
}

fn subject(digest: &Digest) -> String {
    let issues: BTreeSet<_> = digest
        .notifications
        .iter()
        .map(|told| &told.issue)
        .collect();
    match (digest.notifications.first(), issues.len()) {
        (Some(told), 1) => format!("{} {}", told.issue, told.title),
        (_, count) => format!("{count} issues wait for you in {}", digest.workspace),
    }
}

fn text(digest: &Digest) -> String {
    let mut text = String::new();
    let mut seen = BTreeSet::new();
    for first in &digest.notifications {
        if !seen.insert(&first.issue) {
            continue;
        }
        let _ = writeln!(text, "{} {}\n{}\n", first.issue, first.title, first.url);
        let same = |told: &&Notification| told.issue == first.issue;
        for told in digest.notifications.iter().filter(same) {
            let client = &told.actor.client;
            let who = match (&told.actor.user, told.actor.agent) {
                (Some(user), true) => format!("{client}, an agent of {user},"),
                (Some(user), false) => user.clone(),
                // System actors with no user (such as GitHub or Topos).
                (None, _) => client.clone(),
            };
            let _ = writeln!(text, "{who} {}.", told.reason.did(told.comment.is_some()));
            for line in told.text.iter().flat_map(|text| text.lines()) {
                let _ = writeln!(text, "> {line}");
            }
            text.push('\n');
        }
    }
    let settings = &digest.settings;
    let _ = writeln!(text, "To get no such mail, turn it off at {settings}");
    text
}
