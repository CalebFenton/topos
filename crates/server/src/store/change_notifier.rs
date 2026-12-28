use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use sqlx::PgPool;
use sqlx::postgres::PgListener;
use tokio::sync::watch;
use topos_api::WorkspaceId;
use uuid::Uuid;

/// Best-effort workspace change broadcaster; missed or duplicate notifications are safe
/// because callers read the change log.
#[derive(Clone, Debug)]
pub struct ChangeNotifier {
    inner: Arc<Inner>,
    /// How long a subscriber waits at most, in case the listener lost its connection unnoticed.
    poll_interval: Duration,
}

#[derive(Debug, Default)]
struct Inner {
    subscribers: Mutex<HashMap<WorkspaceId, watch::Sender<()>>>,
    connected: AtomicBool,
}

pub struct ChangeSubscription {
    changed: watch::Receiver<()>,
    poll_interval: Duration,
}

impl Default for ChangeNotifier {
    fn default() -> Self {
        Self {
            inner: Arc::default(),
            poll_interval: Duration::from_secs(15),
        }
    }
}

impl ChangeNotifier {
    pub(super) fn poll_every(&mut self, time: Duration) {
        self.poll_interval = time;
    }

    /// Subscribe before reading the log so commits during the read still wake the subscriber.
    pub fn subscribe(&self, workspace: WorkspaceId) -> ChangeSubscription {
        let mut subscribers = self
            .inner
            .subscribers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        ChangeSubscription {
            changed: subscribers.entry(workspace).or_default().subscribe(),
            poll_interval: self.poll_interval,
        }
    }

    pub(super) fn connected(&self) -> bool {
        self.inner.connected.load(Ordering::Relaxed)
    }

    pub(super) async fn listen(&self, pool: &PgPool) {
        while !pool.is_closed() {
            if let Err(error) = self.receive(pool).await {
                self.inner.connected.store(false, Ordering::Relaxed);
                tracing::warn!(%error, "the change listener lost its connection");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }

    async fn receive(&self, pool: &PgPool) -> sqlx::Result<()> {
        let mut listener = PgListener::connect_with(pool).await?;
        listener.listen("topos").await?;
        self.inner.connected.store(true, Ordering::Relaxed);
        self.notify(None);
        // `Ok(None)` signals that `PgListener` lost its connection and may have missed notifications.
        while let Some(change) = listener.try_recv().await? {
            self.notify(Uuid::try_parse(change.payload()).ok().map(WorkspaceId));
        }
        Err(sqlx::Error::WorkerCrashed)
    }

    fn notify(&self, workspace: Option<WorkspaceId>) {
        let subscribers = self
            .inner
            .subscribers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for (of, subscriber) in subscribers.iter() {
            if workspace.is_none_or(|workspace| workspace == *of) {
                subscriber.send_replace(());
            }
        }
    }
}

impl ChangeSubscription {
    pub async fn wait(&mut self) {
        let _ = tokio::time::timeout(self.poll_interval, self.changed.changed()).await;
    }
}
