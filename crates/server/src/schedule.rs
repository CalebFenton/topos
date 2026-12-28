use std::time::Duration;

use crate::store::{Error, Store};
use jiff::{SignedDuration, Timestamp};
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;

use crate::mail::Mail;
use crate::notification::mail_unread;
use crate::{App, Disk};

/// Run periodic cycle turns, cleanup, and unread mail digests until `stopping`.
///
/// Finishes the in-flight email on shutdown so it is marked sent and not sent twice.
pub async fn keep_time(
    store: Store,
    disk: Disk,
    mail: Mail,
    mail_delay: Duration,
    stopping: CancellationToken,
) {
    let look = mail_delay.clamp(Duration::from_secs(1), Duration::from_mins(1));
    let mail_delay = SignedDuration::try_from(mail_delay).unwrap_or(SignedDuration::MAX);
    let cycles = every(Duration::from_mins(1), "turning the cycles", || {
        store.turn_cycles(Timestamp::now())
    });
    let clean_up = every(Duration::from_hours(1), "the clean-up", || {
        clean_up(&store, &disk)
    });
    let mails = async {
        let mut period = period(look);
        while stopping.run_until_cancelled(period.tick()).await.is_some() {
            let round = mail_unread(&store, &mail, mail_delay, &stopping);
            report(round.await, "mailing what is unread");
        }
    };
    tokio::join!(
        stopping.run_until_cancelled(Box::pin(cycles)),
        stopping.run_until_cancelled(Box::pin(clean_up)),
        mails,
    );
}

/// Prune database rows before sweeping disk so deleted files are removed in the same pass.
async fn clean_up(store: &Store, disk: &Disk) -> Result<(), Error> {
    let pruned = store.prune().await;
    disk.sweep(store).await?;
    pruned
}

/// Periodically evict idle entries from the in-memory rate limiters.
pub async fn forget_callers(app: App) {
    let stopping = app.stopping.clone();
    let work = every(Duration::from_hours(1), "forgetting callers", || {
        app.limiter.retain_recent();
        app.anonymous_limiter.retain_recent();
        std::future::ready(Ok(()))
    });
    stopping.run_until_cancelled(work).await;
}

async fn every<F>(time: Duration, what: &str, work: impl Fn() -> F)
where
    F: Future<Output = Result<(), Error>>,
{
    let mut period = period(time);
    loop {
        period.tick().await;
        report(work().await, what);
    }
}

fn period(time: Duration) -> tokio::time::Interval {
    let mut period = tokio::time::interval(time);
    period.set_missed_tick_behavior(MissedTickBehavior::Delay);
    period
}

fn report(round: Result<(), Error>, what: &str) {
    if let Err(error) = round {
        tracing::warn!(?error, "{what} did not finish");
    }
}
