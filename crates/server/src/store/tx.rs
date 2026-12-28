use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Mutex, PoisonError};

use jiff::Timestamp;
use jiff_sqlx::ToSqlx as _;
use serde::Serialize;
use sqlx::{AssertSqlSafe, PgPool, Postgres, Transaction};
use topos_api::{
    IssueId, Names, ObjectKind, Problem, ProblemType, Role, TeamId, UserId, WorkspaceId,
};
use uuid::Uuid;

use crate::store::change::{Logged, Recorded};
use crate::store::{Caller, Error, Store};

pub struct Tx {
    pub(super) db: Transaction<'static, Postgres>,
    pub(super) caller: Caller,
    pub(super) seq: i64,
    pub(super) public_url: Arc<str>,
    /// Taken on first `names::load` so subsequent loads in a write transaction
    /// read fresh state from Postgres.
    pub(super) cached_names: Option<CachedNames>,
}

/// Cached `Names` per workspace keyed by `names_seq`.
pub(super) type NamesCache = Arc<Mutex<HashMap<WorkspaceId, (i64, Arc<Names>)>>>;

/// What a transaction may do with the cache.
pub(super) struct CachedNames {
    /// The workspace's `names_seq` when the transaction began.
    pub seq: i64,
    pub cache: NamesCache,
    /// False in a write transaction: what it loads may hold changes of its own, which another
    /// transaction must not see under `seq`, and never if this one rolls back.
    pub may_fill: bool,
}

/// Transaction holding the workspace write lock from open to commit.
pub struct WriteTx {
    tx: Tx,
    pub(super) now: Timestamp,
    /// When true (erasure of old trash), child-object changes do not bump `issues.updated_at`.
    pub(super) keeps_times: bool,
    recorded: Vec<Recorded>,
    /// Members whose unlogged per-user rows (favorites, notifications) changed.
    own: Vec<UserId>,
    retry: Option<Retry>,
    /// Undo everything at the end, after every check that a commit makes.
    dry_run: bool,
    /// Cached `(request_hash, answer)` for a replayed `Idempotency-Key`.
    first: Option<(Vec<u8>, Answer)>,
}

impl Deref for WriteTx {
    type Target = Tx;

    fn deref(&self) -> &Tx {
        &self.tx
    }
}

impl DerefMut for WriteTx {
    fn deref_mut(&mut self) -> &mut Tx {
        &mut self.tx
    }
}

/// `Idempotency-Key` and SHA-256 hash of the request payload.
pub struct Retry {
    pub key: String,
    pub request: [u8; 32],
}

#[derive(Debug)]
pub struct Answer {
    pub status: u16,
    /// JSON bytes, or empty when the serialized response is `null`.
    pub body: Vec<u8>,
    pub seq: i64,
    pub replayed: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Scope {
    pub team: Option<TeamId>,
    /// The team that the issue leaves with this change.
    pub previous_team: Option<TeamId>,
    pub issue: Option<IssueId>,
}

impl Tx {
    /// Latest workspace change sequence visible to this transaction.
    pub fn seq(&self) -> i64 {
        self.seq
    }
}

impl Store {
    /// Runs `work` in a `REPEATABLE READ` read-only snapshot, returning `(value, seq)`.
    pub async fn read<T>(
        &self,
        caller: &Caller,
        work: impl AsyncFnOnce(&mut Tx) -> Result<T, Error>,
    ) -> Result<(T, i64), Error> {
        let workspace = caller.workspace;
        let db = begin(
            &self.pool,
            format!(
                "begin isolation level repeatable read read only; \
                 set local topos.workspace_id = '{workspace}'"
            ),
        )
        .await?;
        let mut tx = Tx {
            db,
            caller: caller.clone(),
            seq: 0,
            public_url: self.public_url.clone(),
            cached_names: None,
        };
        let at = sqlx::query!("select seq, names_seq from workspaces")
            .fetch_one(&mut *tx.db)
            .await?;
        tx.seq = at.seq;
        tx.cached_names = Some(CachedNames {
            seq: at.names_seq,
            cache: self.names.clone(),
            may_fill: true,
        });
        let value = work(&mut tx).await?;
        Ok((value, tx.seq))
    }

    /// Runs `work` under the workspace write lock, replaying matching `Retry`
    /// answers without executing `work`.
    pub async fn write<T: Serialize>(
        &self,
        caller: &Caller,
        retry: Option<Retry>,
        status: u16,
        work: impl AsyncFnOnce(&mut WriteTx) -> Result<T, Error>,
    ) -> Result<Answer, Error> {
        self.transact(caller, retry, false, status, work).await
    }

    /// A write, or with `dryRun` the same work and checks and answer, and nothing saved: no row,
    /// no change, no `Idempotency-Key`.
    pub async fn transact<T: Serialize>(
        &self,
        caller: &Caller,
        retry: Option<Retry>,
        dry_run: bool,
        status: u16,
        work: impl AsyncFnOnce(&mut WriteTx) -> Result<T, Error>,
    ) -> Result<Answer, Error> {
        caller.may_write()?;
        let writers = {
            let mut writers = self.writers.lock().unwrap_or_else(PoisonError::into_inner);
            writers.entry(caller.workspace).or_default().clone()
        };
        let _turn = writers.lock().await;
        let (public_url, names) = (self.public_url.clone(), Some(self.names.clone()));
        let mut tx = WriteTx::open(&self.pool, caller.clone(), public_url, names, retry).await?;
        tx.dry_run = dry_run;
        if let Some(answer) = tx.first_answer()? {
            return Ok(answer);
        }
        let value = work(&mut tx).await?;
        let body = match serde_json::to_vec(&value) {
            Ok(body) if body == b"null" => Vec::new(),
            Ok(body) => body,
            Err(error) => unreachable!("an API object serializes to JSON: {error}"),
        };
        tx.finish(status, body).await
    }
}

/// Sends transaction setup statements in one round trip.
async fn begin(pool: &PgPool, sql: String) -> sqlx::Result<Transaction<'static, Postgres>> {
    // Safe: callers only interpolate validated `Uuid` values.
    pool.begin_with(AssertSqlSafe(sql)).await
}

impl WriteTx {
    /// Locks the workspace row with `FOR NO KEY UPDATE` so concurrent
    /// foreign-key checks in other transactions do not block.
    pub(super) async fn open(
        pool: &PgPool,
        caller: Caller,
        public_url: Arc<str>,
        names: Option<NamesCache>,
        retry: Option<Retry>,
    ) -> Result<Self, Error> {
        let workspace = caller.workspace;
        let db = begin(
            pool,
            format!(
                "begin; set local topos.workspace_id = '{workspace}'; \
                 select from workspaces where id = '{workspace}' for no key update"
            ),
        )
        .await?;
        let mut tx = Tx {
            db,
            caller,
            seq: 0,
            public_url,
            cached_names: None,
        };
        // Separate statement from `FOR NO KEY UPDATE`: under READ COMMITTED,
        // the locking statement still sees pre-wait rows for other tables.
        // Reads `clock_timestamp()` under the lock so timestamps follow commit
        // order, and prunes idempotency keys older than 24 hours. Names the workspace
        // for the operator, who writes as the owner and whom no policy binds.
        let row = sqlx::query!(
            r#"with expired as (
                 delete from idempotency_keys
                 where workspace_id = $1 and created_at < now() - interval '24 hours'
               )
               select clock_timestamp() as "now!", w.seq as "seq?", w.names_seq as "names_seq?",
                      k.request_hash as "request_hash?",
                      k.status as "status?", k.body as "body?", k.seq as "first_seq?",
                      m.role as "role?: Role"
               from (select) one
               left join workspaces w on w.id = $1
               left join members m on m.id = $4 and m.removed_at is null
               left join idempotency_keys k on k.credential_id = $2 and k.key = $3
                 and k.created_at >= now() - interval '24 hours'"#,
            workspace.0,
            tx.caller.credential,
            retry.as_ref().map(|retry| retry.key.as_str()),
            tx.caller.user as _,
        )
        .fetch_one(&mut *tx.db)
        .await?;
        // `workspace::create` opens a `WriteTx` before the workspace row exists.
        tx.seq = row.seq.unwrap_or_default();
        tx.cached_names = row.names_seq.zip(names).map(|(seq, cache)| CachedNames {
            seq,
            cache,
            may_fill: false,
        });
        // Read again under the lock, in case the role changed while waiting for it, or the
        // member left. A person who joins came without a role.
        if tx.caller.user.is_some() {
            if tx.caller.role.is_some() && row.role.is_none() {
                let detail = "You are no longer in this workspace.";
                return Err(Problem::new(ProblemType::Forbidden, detail).into());
            }
            tx.caller.role = row.role;
        }
        let first = match (row.request_hash, row.status, row.body, row.first_seq) {
            (Some(request), Some(status), Some(body), Some(seq)) => {
                let answer = Answer {
                    status: u16::try_from(status).expect("an HTTP status was stored"),
                    body,
                    seq,
                    replayed: true,
                };
                Some((request, answer))
            }
            _ => None,
        };
        Ok(Self {
            tx,
            now: row.now.to_jiff(),
            keeps_times: false,
            recorded: Vec::new(),
            own: Vec::new(),
            retry,
            dry_run: false,
            first,
        })
    }

    fn first_answer(&mut self) -> Result<Option<Answer>, Problem> {
        let Some((request, answer)) = self.first.take() else {
            return Ok(None);
        };
        if self
            .retry
            .as_ref()
            .is_some_and(|now| now.request[..] != request)
        {
            let detail = "This Idempotency-Key was used for a different request. \
                          Make a new key for each write.";
            return Err(Problem::new(ProblemType::IdempotencyKeyReused, detail));
        }
        Ok(Some(answer))
    }

    /// Queues a change-log row when `before != after`. Must be called for every
    /// modified row of a logged table or the deferred trigger rejects the commit.
    pub(super) fn record<T: Logged>(
        &mut self,
        scope: Scope,
        before: Option<&T>,
        after: Option<&T>,
    ) {
        self.recorded.extend(Recorded::new(scope, before, after));
    }

    /// Logs permanent erasure with an empty diff; the caller must blank prior
    /// `changes.changed` rows.
    pub(super) fn record_erased<T: Logged>(&mut self, scope: Scope, object: &T) {
        self.recorded.push(Recorded::erased(scope, object));
    }

    /// Marks a member's unlogged per-user rows (favorites, notifications) dirty,
    /// bumping `members.private_seq` so `sync::own` resends them.
    pub(super) fn record_own(&mut self, member: UserId) {
        self.own.push(member);
    }

    pub(super) async fn finish(mut self, status: u16, body: Vec<u8>) -> Result<Answer, Error> {
        let rows = &self.recorded;
        let first = self.tx.seq + 1;
        // Reserve one sequence number for unlogged per-user changes so `private_seq` advances.
        let numbers = rows.len() + usize::from(!self.own.is_empty());
        let seq = self.tx.seq + i64::try_from(numbers).expect("a write fits in memory");
        let caller = &self.tx.caller;
        sqlx::query!(
            r#"with log as (
                 insert into changes (seq, created_at, actor_user_id, actor_is_agent, actor_client,
                                      request_id, object, object_id, team_id, previous_team_id,
                                      issue_id, handle, op, changed)
                 select $1 + c.place - 1, $2, $3, $4, $5, $23,
                        c.object, c.object_id, c.team_id, c.previous_team_id, c.issue_id, c.handle,
                        c.op, c.changed
                 from unnest($6::text[], $7::uuid[], $8::uuid[], $9::uuid[], $10::text[],
                             $11::text[], $12::json[], $24::uuid[]) with ordinality
                   as c(object, object_id, team_id, issue_id, handle, op, changed,
                        previous_team_id, place)
               ), touched as (
                 -- A change to a part of an issue moves the issue's time. An
                 -- issue's own change says for itself whether it does.
                 update issues set updated_at = $2 where id in (
                   select part.issue_id
                   from unnest($6::text[], $9::uuid[]) as part(object, issue_id)
                   where part.object <> 'issue' and not $20)
               ), answered as (
                 insert into idempotency_keys
                   (credential_id, key, request_hash, status, body, seq, created_at)
                 select $13, $14::text, $15, $16, $17, $18, $2 where $14::text is not null
               ), own as (
                 update members set private_seq = $18 where id = any($22)
               )
               update workspaces
               set seq = $18, names_seq = case when $21 then $18 else names_seq end
               where id = $19
               returning case when $18 >= $1 then pg_notify('topos', id::text) end as sent"#,
            first,
            self.now.to_sqlx() as _,
            caller.user as _,
            caller.agent(),
            caller.client,
            &rows.iter().map(|r| r.object).collect::<Vec<_>>() as _,
            &rows.iter().map(|r| r.id).collect::<Vec<Uuid>>(),
            &rows.iter().map(|r| r.scope.team).collect::<Vec<_>>() as _,
            &rows.iter().map(|r| r.scope.issue).collect::<Vec<_>>() as _,
            &rows.iter().map(|r| r.handle.clone()).collect::<Vec<_>>() as _,
            &rows.iter().map(|r| r.op).collect::<Vec<_>>() as _,
            &rows.iter().map(|r| r.changed.clone()).collect::<Vec<_>>(),
            caller.credential,
            self.retry.as_ref().map(|retry| retry.key.as_str()),
            self.retry.as_ref().map(|retry| retry.request.as_slice()),
            i16::try_from(status).expect("an HTTP status"),
            body,
            seq,
            caller.workspace.0,
            self.keeps_times,
            // Must match `sync::changes`: a change without `issue_id` invalidates `Names`,
            // which holds no file.
            rows.iter()
                .any(|r| r.object != ObjectKind::File && r.scope.issue.is_none()),
            &self
                .own
                .iter()
                .map(|member| member.0)
                .collect::<Vec<Uuid>>(),
            caller.request_id,
            &rows
                .iter()
                .map(|r| r.scope.previous_team)
                .collect::<Vec<_>>() as _,
        )
        .fetch_one(&mut *self.tx.db)
        .await?;
        let seq = if self.dry_run { first - 1 } else { seq };
        self.end().await?;
        Ok(Answer {
            status,
            body,
            seq,
            replayed: false,
        })
    }

    async fn end(mut self) -> Result<(), Error> {
        if !self.dry_run {
            return Ok(self.tx.db.commit().await?);
        }
        // Runs now the triggers and foreign keys that wait for a commit.
        sqlx::query("set constraints all immediate")
            .execute(&mut *self.tx.db)
            .await?;
        Ok(self.tx.db.rollback().await?)
    }
}
