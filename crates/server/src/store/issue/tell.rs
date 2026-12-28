use topos_api::{Category, IssueRow, Names, NotificationReason, UserId};

use crate::store::mention;
use crate::store::notification::{self, News};
use crate::store::tx::WriteTx;
use crate::store::{Caller, Error, subscription};

/// Emits notifications and auto-subscriptions for directly edited issues,
/// avoiding extra DB statements under the workspace lock when nothing triggers.
pub(super) async fn tell(
    tx: &mut WriteTx,
    names: &Names,
    written: &[(Option<&IssueRow>, &IssueRow)],
) -> Result<(), Error> {
    let texts = written.iter().flat_map(|(before, after)| {
        let old = before.and_then(|before| before.description.as_deref());
        let new = after.description.as_deref();
        if old == new {
            [""; 2]
        } else {
            [old, new].map(Option::unwrap_or_default)
        }
    });
    let mentions = mention::of(tx, &texts.collect::<Vec<_>>()).await?;
    let written = written.iter().zip(mentions.chunks(2));
    let news = written.clone().map(|((before, after), mentions)| {
        news_of(
            names,
            *before,
            after,
            mentions[1].difference(&mentions[0]).copied(),
            &tx.caller,
        )
    });
    let news = news.collect();
    notification::tell(tx, news).await?;
    // Auto-subscribe an agent's human user when the agent moves an issue into
    // `Started` so they receive review notifications (agents do not self-assign).
    if let Some(own) = tx.caller.user.filter(|_| tx.caller.agent()) {
        let started = |row: &IssueRow| {
            let status = names.status_of(row.status_id);
            status.is_some_and(|status| status.category == Category::Started)
        };
        let taken = written.filter(|((before, after), _)| {
            before.is_some_and(|before| !started(before)) && started(after)
        });
        let taken: Vec<_> = taken.map(|((_, after), _)| after.id).collect();
        subscription::join(tx, &taken, own).await?;
    }
    Ok(())
}

fn news_of(
    names: &Names,
    before: Option<&IssueRow>,
    after: &IssueRow,
    mentioned: impl Iterator<Item = UserId>,
    caller: &Caller,
) -> News {
    let status = |row: &IssueRow| names.status_of(row.status_id);
    let (old, new) = (before.and_then(status), status(after));
    let mut news = News::of(after.id);
    for user in mentioned {
        news.name(user, NotificationReason::Mentioned);
    }
    let assignee = after.assignee_id;
    if let Some(user) = assignee.filter(|_| before.map(|row| row.assignee_id) != Some(assignee)) {
        news.name(user, NotificationReason::Assigned);
    }
    let in_review = |status: Option<&topos_api::Status>| status.is_some_and(|status| status.review);
    if caller.agent() && in_review(new) && !in_review(old) {
        match caller.user {
            Some(own) => news.name(own, NotificationReason::Review),
            // External programs (such as GitHub PRs) have no user, so notify all followers.
            None => news.follow(NotificationReason::Review),
        }
    }
    if let Some(before) = before.filter(|before| before.is_read() && !after.is_read())
        && let Some(reader) = before.read.read_by_user_id
    {
        news.name(reader, NotificationReason::Changed);
    }
    let is_open = |status: &topos_api::Status| status.category.is_open();
    let is_closed = old.is_some_and(is_open) && !new.is_some_and(is_open);
    if let Some(before) = before {
        let is_rewritten = (&before.title, before.description_version)
            != (&after.title, after.description_version);
        let is_trashed = before.trashed_at.is_none() && after.trashed_at.is_some();
        for (happened, reason) in [
            (is_rewritten, NotificationReason::Changed),
            (is_closed, NotificationReason::Closed),
            (is_trashed, NotificationReason::Trashed),
        ] {
            if happened {
                news.maker(
                    caller,
                    after.created_by_user_id,
                    after.created_by_is_agent,
                    reason,
                );
            }
        }
    }
    if is_closed {
        news.follow(NotificationReason::Closed);
    }
    news
}
