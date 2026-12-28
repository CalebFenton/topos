use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use sqlx::PgPool;
use sqlx::postgres::PgListener;
use tokio::sync::watch;
use topos_api::WorkspaceId;
use uuid::Uuid;

/// Best-effort workspace change broadcaster; missed or duplicate wakes are safe
/// because callers read the change log.
#[derive(Clone, Debug)]
pub struct Wakes {
    inner: Arc<Inner>,
    /// How long a bell waits at most, in case the listener lost its connection unnoticed.
    look_again: Duration,
}

#[derive(Debug, Default)]
struct Inner {
    bells: Mutex<HashMap<WorkspaceId, watch::Sender<()>>>,
    connected: AtomicBool,
}

pub struct Bell {
    rung: watch::Receiver<()>,
    look_again: Duration,
}

impl Default for Wakes {
    fn default() -> Self {
        Self {
            inner: Arc::default(),
            look_again: Duration::from_secs(15),
        }
    }
}

impl Wakes {
    pub(crate) fn look_again_after(&mut self, time: Duration) {
        self.look_again = time;
    }

    /// Subscribe before reading the log so commits during the read still wake the bell.
    pub fn bell(&self, workspace: WorkspaceId) -> Bell {
        let mut bells = self
            .inner
            .bells
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Bell {
            rung: bells.entry(workspace).or_default().subscribe(),
            look_again: self.look_again,
        }
    }

    pub(crate) fn connected(&self) -> bool {
        self.inner.connected.load(Ordering::Relaxed)
    }

    pub(crate) async fn listen(&self, pool: &PgPool) {
        while !pool.is_closed() {
            if let Err(error) = self.hear(pool).await {
                self.inner.connected.store(false, Ordering::Relaxed);
                tracing::warn!(%error, "the change listener lost its connection");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }

    async fn hear(&self, pool: &PgPool) -> sqlx::Result<()> {
        let mut listener = PgListener::connect_with(pool).await?;
        listener.listen("topos").await?;
        self.inner.connected.store(true, Ordering::Relaxed);
        self.ring(None);
        // `Ok(None)` signals that `PgListener` lost its connection and may have missed notifications.
        while let Some(change) = listener.try_recv().await? {
            self.ring(Uuid::try_parse(change.payload()).ok().map(WorkspaceId));
        }
        Err(sqlx::Error::WorkerCrashed)
    }

    fn ring(&self, workspace: Option<WorkspaceId>) {
        let bells = self
            .inner
            .bells
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for (of, bell) in bells.iter() {
            if workspace.is_none_or(|workspace| workspace == *of) {
                bell.send_replace(());
            }
        }
    }
}

impl Bell {
    pub async fn wait(&mut self) {
        let _ = tokio::time::timeout(self.look_again, self.rung.changed()).await;
    }
}
