//! Database access. Workspace queries take a `Tx` or `WriteTx` opened for
//! a `Caller`, where row-level security scopes every statement to that workspace.
//! Pre-workspace operations call `SECURITY DEFINER` functions directly on the pool.

mod account;
mod caller;
pub mod change;
mod change_notifier;
pub mod comment;
pub mod cycle;
mod description;
mod error;
pub mod favorite;
pub mod file;
pub mod github;
pub mod invitation;
pub mod issue;
pub mod label;
pub mod link;
mod mention;
pub mod milestone;
mod names;
pub mod notification;
mod page;
mod position;
pub mod project;
mod prune;
pub mod search;
pub mod status;
pub mod subscription;
pub mod sync;
pub mod team;
pub mod telemetry;
pub mod token;
mod tx;
pub mod user;
pub mod view;
pub mod workspace;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sqlx::migrate::Migrator;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{Connection as _, PgPool};
use topos_api::WorkspaceId;

pub use caller::{Admin, Attribution, Caller, Person, Session};
pub use change_notifier::{ChangeNotifier, ChangeSubscription};
pub use error::Error;
pub use tx::{Answer, Retry, Tx, WriteTx};

pub static MIGRATOR: Migrator = sqlx::migrate!();

/// Database handle using the RLS-restricted application role.
#[derive(Clone, Debug)]
pub struct Store {
    pool: PgPool,
    public_url: Arc<str>,
    /// Per-workspace write queue held before acquiring a pool connection so a
    /// burst in one workspace cannot exhaust the pool. Cross-process ordering
    /// uses the database lock in `WriteTx::open`.
    writers: Arc<Mutex<HashMap<WorkspaceId, Arc<tokio::sync::Mutex<()>>>>>,
    names: tx::NamesCache,
    notifier: ChangeNotifier,
    statement_timeout: Duration,
}

impl Store {
    /// Connects lazily so the server can start while Postgres is down.
    /// `connections` must reserve one connection for `listen`.
    pub fn new(
        database: PgConnectOptions,
        connections: u32,
        public_url: &str,
        statement_timeout: Duration,
    ) -> Self {
        let limit = format!("{}ms", statement_timeout.as_millis());
        let pool = PgPoolOptions::new()
            .max_connections(connections)
            .acquire_timeout(statement_timeout)
            .connect_lazy_with(database.options([
                ("statement_timeout", &limit),
                ("lock_timeout", &limit),
                ("idle_in_transaction_session_timeout", &limit),
            ]));
        Self {
            pool,
            public_url: public_url.trim_end_matches('/').into(),
            writers: Arc::default(),
            names: tx::NamesCache::default(),
            notifier: ChangeNotifier::default(),
            statement_timeout,
        }
    }

    /// Sets how long a follower waits for news of a change before it reads the log anyway
    /// (default 15 s).
    #[must_use]
    pub fn poll_every(mut self, time: Duration) -> Self {
        self.notifier.poll_every(time);
        self
    }

    /// Total database budget per request (3x `statement_timeout`), covering both
    /// workspace-lock wait and query execution, scaled so slower test hosts
    /// adjust automatically.
    pub fn time_to_answer(&self) -> Duration {
        self.statement_timeout * 3
    }

    /// Checks database connectivity, the change listener, and that every
    /// migration in `MIGRATOR` is applied by version. Extra newer migrations
    /// pass so an older build can roll back safely.
    pub async fn ready(&self) -> Result<(), String> {
        let mut connection = self.pool.acquire().await.map_err(|e| e.to_string())?;
        connection.ping().await.map_err(|e| e.to_string())?;
        let applied = sqlx::query_scalar!("select version from _sqlx_migrations where success")
            .fetch_all(&mut *connection)
            .await
            .map_err(|e| e.to_string())?;
        if MIGRATOR.iter().any(|m| !applied.contains(&m.version)) {
            return Err("the database needs `topos-server migrate`".to_owned());
        }
        if !self.notifier.connected() {
            return Err("the change listener is not connected".to_owned());
        }
        Ok(())
    }

    /// Normalized without a trailing slash.
    pub fn public_url(&self) -> &str {
        &self.public_url
    }

    pub fn notifier(&self) -> &ChangeNotifier {
        &self.notifier
    }

    /// Closes the pool, which also stops `listen`.
    pub async fn close(&self) {
        self.pool.close().await;
    }

    pub async fn listen(&self) {
        self.notifier.listen(&self.pool).await;
    }
}

/// Runs migrations using the table-owner role, which must differ from `topos_app`.
pub async fn migrate(owner: &PgPool) -> Result<(), String> {
    let role = sqlx::query_scalar!("select 1 from pg_roles where rolname = 'topos_app'")
        .fetch_optional(owner)
        .await
        .map_err(|e| e.to_string())?;
    if role.is_none() {
        return Err("The role topos_app does not exist. Create it first: \
             create role topos_app login password '…'"
            .to_owned());
    }
    MIGRATOR.run(owner).await.map_err(|e| e.to_string())
}
