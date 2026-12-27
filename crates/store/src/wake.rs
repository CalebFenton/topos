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
#[derive(Clone, Debug, Default)]
pub struct Wakes(Arc<Inner>);

#[derive(Debug, Default)]
struct Inner {
    bells: Mutex<HashMap<WorkspaceId, watch::Sender<()>>>,
    connected: AtomicBool,
}

pub struct Bell(watch::Receiver<()>);

/// Fallback poll interval in case the listener connection drops unnoticed.
const LOOK_AGAIN: Duration = Duration::from_secs(15);

impl Wakes {
    /// Subscribe before reading the log so commits during the read still wake the bell.
    pub fn bell(&self, workspace: WorkspaceId) -> Bell {
        let mut bells = self.0.bells.lock().unwrap_or_else(PoisonError::into_inner);
        Bell(bells.entry(workspace).or_default().subscribe())
    }

    pub(crate) fn connected(&self) -> bool {
        self.0.connected.load(Ordering::Relaxed)
    }

    pub(crate) async fn listen(&self, pool: &PgPool) {
        while !pool.is_closed() {
            if let Err(error) = self.hear(pool).await {
                self.0.connected.store(false, Ordering::Relaxed);
                tracing::warn!(%error, "the change listener lost its connection");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }

    async fn hear(&self, pool: &PgPool) -> sqlx::Result<()> {
        let mut listener = PgListener::connect_with(pool).await?;
        listener.listen("topos").await?;
        self.0.connected.store(true, Ordering::Relaxed);
        self.ring(None);
        // `Ok(None)` signals that `PgListener` lost its connection and may have missed notifications.
        while let Some(change) = listener.try_recv().await? {
            self.ring(Uuid::try_parse(change.payload()).ok().map(WorkspaceId));
        }
        Err(sqlx::Error::WorkerCrashed)
    }

    fn ring(&self, workspace: Option<WorkspaceId>) {
        let bells = self.0.bells.lock().unwrap_or_else(PoisonError::into_inner);
        for (of, bell) in bells.iter() {
            if workspace.is_none_or(|workspace| workspace == *of) {
                bell.send_replace(());
            }
        }
    }
}

impl Bell {
    pub async fn wait(&mut self) {
        let _ = tokio::time::timeout(LOOK_AGAIN, self.0.changed()).await;
    }
}
