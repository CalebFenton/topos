# Topos architecture

This document records system-wide design decisions, request paths, cross-cutting invariants, extension recipes, and operating procedures for Topos. Resource-specific rules live in each resource's store module and tests (`crates/server/tests/it/`). API conventions live in [docs/api.md](api.md).

## Purpose and scale

Topos is a hosted issue tracker modeled on Linear for both keyboard-driven browser users and coding agents:

- The browser holds the workspace in memory, applies edits optimistically, and receives live updates.
- Coding agents use a low-token JSON HTTP API, the `toposctl` CLI, and `toposctl mcp` with readable handles, actionable error messages, idempotent retries, and a change feed.
- Primary failure modes to prevent: silently wrong agent writes, duplicate writes on retry, missed client updates, and cross-workspace data leaks.
- Deliberate non-goals: Topos hosts no agents or session logs, and omits custom fields, workflow engines, and wiki pages.

Target scale (unconfirmed estimates derived from an organization with ~11,000 existing issues): 10,000 to 50,000 issues initially, scaling up to 100,000 issues, 50 people, 100 agents, bursts of 50 writes/s per workspace, a few hundred workspaces, one or two server processes, and one PostgreSQL instance. Past ~200,000 issues in a single workspace, the browser can no longer load every issue into memory and list fetching must change. A multi-tenant public product with large customers would also outgrow the single-writer-per-workspace lock (ceiling ~60-180 writes/s) and in-transaction stream wake-ups.

## Shape

Topos deploys as `Caddy -> topos-server -> PostgreSQL 18` plus a local directory for uploaded file bytes. There is no message queue, cache service, separate worker process, or admin app.

| Crate | Owns | Key dependencies | Built into |
| --- | --- | --- | --- |
| `topos-api` | Request/response types, typed `Call` builders, IDs, handles and `Names` lookup, `Problem`, filter parser and matcher, issue timestamp rules, HTTP `Client` (`client`), and the browser's workspace replica in `replica/` (`replica`): confirmed rows, pending edit queue, sync stream reader, undo stack | `serde`, `uuid`, `jiff`; `reqwest` (`client`); `futures-util` (`replica`); `utoipa` (`schema`); `sqlx` (`sqlx`) | server, browser, CLI |
| `topos-server` | HTTP routes, auth, OpenAPI validation, error mapping, browser sync endpoints, scheduled tasks, local embedding model, static assets, and in `store/` SQL queries, migrations, read/write transactions, RLS tenancy, and the change log | `topos-api`, `axum`, `utoipa-axum`, `sqlx`, `ort` | server |
| `topos-web` | Dioxus screens, key bindings, browser-only requests | `topos-api` (`replica`), `dioxus` | browser |
| `topos-cli` | CLI commands, compact text output, skill file, MCP server (`toposctl mcp`) | `topos-api` (`client`), `clap`, `rmcp` | CLI |

Structural rules across crates:

- Dependencies flow one way: `web -> api`, `cli -> api`, and `server -> api`. Within `topos-server`, route modules call `store`, and `store` calls none of them.
- `topos_api::replica` depends on no `dioxus` or `web-sys` type, so the server's tests follow the sync stream with the code that the browser runs, and the UI framework stays replaceable. `topos-cli` does not enable the feature.
- The store returns `topos-api` types directly; there is no repository trait or service layer. A private row type exists only where SQL answers with a JSON column (`teams.cycles`, `cycles.progress`), so what is stored does not depend on the names of the API.
- `topos-server` is a single binary with subcommands `serve`, `migrate`, `create-workspace`, `create-token`, `after-restore`, and `openapi`.
- Features on `topos-api` are strictly additive so any combination of crates compiles in one `cargo` invocation.
- Files group by resource (`issue.rs`, `team.rs`, `comment.rs`) rather than by architectural layer. Clippy caps functions at 80 lines (`clippy.toml`).

## Write path

A browser edit begins at step 1; a CLI or HTTP API call enters at step 3.

1. `topos-web` enqueues the edit in its `Replica` and renders the new state immediately.
2. The queue sends `PATCH /api/v1/issues/{id}` requests sequentially with an `Idempotency-Key`.
3. The `Write<IssuePatch>` extractor authenticates the caller (user, workspace, and token or session), enforces rate limits, and validates the request against the OpenAPI schema.
4. `write.run(async |tx, patch| issue::update(tx, &issue, patch).await)` opens a transaction, locks the workspace row, and replays any stored response for a previously seen `Idempotency-Key` without invoking the closure.
5. The store function loads the issue row and `Names`, checks `expect`, calls `IssuePatch::apply` (shared with the browser in `topos-api`), writes the row, and calls `tx.record(scope, before, after)`.
6. On return, `run` assigns sequence numbers from the workspace counter, inserts change log rows, stores the idempotency record, calls `pg_notify`, and commits. Any error rolls back the transaction. Because only `run` builds a response, commits cannot be forgotten.
7. Every server process receives `pg_notify`. Open browser streams for that workspace query changes after their last sequence number and send full current rows.
8. The browser merges the rows and drops a pending edit once its replica reaches the edit's `Topos-Seq`.
9. If the server rejects an edit, the browser drops that edit and surfaces the problem `detail` without discarding other pending edits or remote updates.

**Lock-first serialization.** Every write (including background tasks) locks its `workspaces` row (`FOR NO KEY UPDATE` at `READ COMMITTED`) before reading workspace data. All subsequent reads, including the idempotency lookup, execute in statements after the lock wait completes so they see committed state under `READ COMMITTED`. Serializing one writer per workspace provides four guarantees from one mechanism: commit-ordered sequence numbers, gap-free unique issue numbers, race-free invariants (parent cycles, in-use statuses, last admin, idempotency keys), and deadlock freedom via a single lock order.

Measured throughput at 100,000 issues with 20 concurrent clients in one workspace: 70-80 edits/s and 90-110 creates/s on a busy workstation, dropping to 16 writes/s at 5 ms DB RTT. Constraints imposed by the lock:

- Deploy `topos-server` and PostgreSQL on the same host or low-latency private network.
- Minimize round trips inside the lock. `names::load` fetches non-issue workspace metadata with compile-time-checked queries (`store/names.rs`) and caches `Names` across reads, and `topos-api`'s `Names` resolves handles and candidates in memory. Batch issue statements operate on arrays so a 50-issue batch uses the same round-trip count as a single issue.
- Cache `Names` per workspace keyed by `workspaces.names_seq` (the sequence of the latest change to an object that `Names` holds). Transaction start reads `names_seq`; the first `names::load` in a transaction returns the cached `Names` on a match, while any subsequent load in the same transaction queries the database. Store functions that mutate `Names` objects must load `Names` before writing and call `tx.record` to advance `names_seq`.
- Join workspace tables on plain columns or `CASE`, never `COALESCE`: under PostgreSQL RLS, `COALESCE` is treated as potentially leaky and disables index scans (45 ms vs 0.5 ms on 100,000 issues).
- Keep statement timeouts active and perform no network, disk, or embedding work inside a write transaction.
- Queue writers per workspace in-process before acquiring a database connection so one busy workspace cannot exhaust the pool and stall reads or other workspaces; the database lock remains the cross-process arbiter.
- Keep database constraints authoritative so bugs in Rust fail loudly.

## Read path and browser replica

- **API and CLI reads.** Handlers take `Read<Query>`, open a read transaction scoped to the caller, and return a `Topos-Seq` header matching the latest included change.
- **Search.** `GET /search?query=` returns lexical matches (all query words present) before semantic matches for queries up to three words; longer queries and `GET /issues/{issue}/similar` rank by vector cosine similarity plus 0.2 times lexical word overlap. Descriptions and non-trashed comments split into ~1,200-character `passages` prefixed with the issue title. `passages` stores 384-bit sign vectors (`bit(384)`) for an exact Hamming top-800 prefilter over admitted issues (no ANN index, preserving recall under selective filters), and `passage_vectors` stores `halfvec(384)` embeddings for cosine rescoring. `similar` and `POST /issues?similar=true` compare head passages (`part = 0`, excluding comments); `POST /issues?similar=true` embeds before locking and writes `part = 0` inside the workspace transaction so concurrent duplicate creates see each other immediately. Triggers update full-text vectors and mark `passages` unread inside the write transaction, and the in-process ONNX Runtime model (512 tokens) embeds unread passages ~1 s later. The browser surfaces server results in `Cmd+K` (`web/src/search.rs`, including `#comment-<id>` jumps), the new-issue draft strip and issue-page similar list (`web/src/similar.rs`), and a `"Related & text matches"` group below list filters (`web/src/text_matches.rs`).
- **Public change feed.** `GET /changes?after=N` reads the change log (`wait=30` long-polls until a matching row commits). There is no public SSE/WebSocket stream.
- **Browser authentication.** `web/src/account.rs` queries `GET /account`; unauthenticated requests render sign-in at the current URL. The leading path segment is the workspace slug sent in `Topos-Workspace`.
- **Browser initial sync.** `GET /sync/rows` returns `seq`, the caller, `Names`, and all non-trashed issues in 5,000-row pages without descriptions. The UI renders once the full load finishes.
- **Browser live stream.** `GET /sync/stream?after=N` streams NDJSON over `fetch`. The first event closes the gap since initial load or reconnect. The server emits a heartbeat at least every 15 s; the browser reconnects after 45 s of silence and aborts unanswered requests after 20 s to recover from silent TCP drops. Descriptions, comments, links, and history load on demand when an issue opens.
- **Post-deploy schema changes.** If a browser tab fails to decode a `/sync/*` response, it halts and prompts to reload, so private `Sync` types require no protocol versioning.

`/changes` and `/sync` share the same underlying log. `/changes` is the stable public contract (handles and diffs); `/sync` is browser-private, excluded from OpenAPI, and sends full current rows by ID. Because the browser replaces full rows rather than replaying deltas, duplicate or missed intermediate messages are harmless and stale log formats never reach new clients. Clients more than 10,000 changes behind or ahead of the workspace head receive a `reset` and reload.

**Two read primitives.** `names::load` (`store/names.rs`) fetches all non-issue objects into `Names` via compile-time-checked SQLx queries (cached by `names_seq` on read transactions), powering lists, lookups, handle resolution, initial sync, and sync stream refreshes (re-sent whole on any metadata change so embedded handles like project lead usernames never go stale). Issues load as `IssueRow` (foreign keys by ID) via `to_json`/`jsonb_populate_record` so queries do not enumerate columns, and `IssueRow::shown` projects handles using `Names`.

**Replica state and lists.** `Replica` stores `Names`, confirmed `IssueRow` entries by ID, `seq`, and the ordered pending write queue (`replica/edit.rs` and `replica/api.rs`) without any Dioxus types, enabling pure `cargo test` unit coverage. Lists sort integer keys from `Sort::rank` rather than comparing rows directly (26 ms vs 58 ms per incoming update at 100,000 issues). Screens derive filtered, sorted, grouped views from the replica and hold no separate row caches or counters. The URL encodes filter, sort, grouping, and layout (`Listing` and `Address` in `topos_api::replica`), unifying team lists, "My issues", and saved views into one screen. `List` renders as one pane in list layout or one pane per admitted status (`Filter::admits`) in board layout, each virtualized around the viewport; `web/src/list_cursor.rs` handles keyboard navigation, selection, and scrolling independently of the DOM.

**Client-side undo.** `api/src/replica/undo.rs` keeps the last 100 tab-local actions (issue edits, trashing, view deletions, inbox read/unread toggles). Undo sends normal edits restoring prior values while skipping fields modified remotely since, restores drag position behind the prior neighbor, restores trashed issues, and recreates deleted views with their original IDs. Because these actions are reversible, they skip confirmation prompts; descriptions rely on version history instead.

**Per-member state.** Favorites and inbox `notifications` belong to one member and stay out of the workspace change log. Writes call `WriteTx::record_own`, advancing `members.private_seq` and waking streams. Only that member's stream re-sends their favorites and inbox whole (`own` in `server/src/store/sync.rs`; inbox capped at 500 rows), syncing across tabs in real time. `GET /changes` observes the sequence gap without a row. Trashed issues are not held in the replica and are fetched on demand when opening the trash screen.

**Browser write patterns.** Every screen uses one of three helpers depending on where feedback appears:

- Issue field edits go through `Workspace::edit` (optimistic update, queued send, undoable).
- Feed-reflected writes (issue parts, settings, favorites) go through `Workspace::change(issue, call)` (non-blocking; refusals appear in the page's refused-changes list).
- Forms awaiting a direct response (sign-in, tokens, invitations, view names, and authored text) use `use_form_request()` (`web/src/api.rs`) over `topos_api::replica::Api` with `form.send`, `form.busy()`, and `Failure { form }`.

Authored text (descriptions, comments, new issues) shares one autosave/draft core (`web/src/saved_text.rs` and `web/src/draft.rs`), reusing the same idempotency key on retry. Non-replicated reads use `Workspace::read` (`RequestError` distinguishes `Refused`, `ServerFault`, and `Offline`), and open issue details refetch whenever the issue row's `updatedAt` changes (`web/src/issue_details.rs`).

## Cross-cutting invariants

Resource-specific rules live in each resource's store module and tests (`crates/server/tests/it/`). Every resource inherits these system-wide mechanisms:

- **Caller enforcement.** Only the store constructs a `Caller` from a verified token or session. Handlers must extract `Read` or `Write` (`server/src/request.rs`) to open a transaction; operations modifying people, tokens, or workspace settings require `Person` or `Admin` witnesses (`server/src/store/caller.rs`) obtained from a write transaction.
- **Tenant isolation.** PostgreSQL RLS protects every workspace table using the transaction's workspace setting (queries without one error), all inter-table foreign keys are composite with `workspace_id`, and `topos-server` connects as the unprivileged `topos_app` role. Pre-workspace queries run through narrow owner-owned SQL functions that explicitly name the target workspace on writes. The role `topos_analyst` reads across workspaces through policies of its own (`analyst_reads`), and has no right on a table with a secret or an email address. `server/tests/catalog.rs` verifies RLS policies, composite keys, log triggers, and owner functions against PostgreSQL catalogs.
- **OpenAPI request validation.** `server/src/contract.rs` validates requests against the generated OpenAPI document before deserialization, and `callers` in `server/src/document.rs` declares allowed caller classes used by both contract tests and agent tooling. `Field<T>` in `topos-api` distinguishes omitted fields from `null`.
- **Single handle resolver.** `Names` in `topos-api` resolves handles and computes suggestions for both server and browser; store functions accept typed IDs.
- **Mandatory change logging.** `tx.record` diffs API-shaped before/after states, and a commit trigger rejects any modified logged row lacking a log entry.
- **Single issue mutation path.** `IssuePatch::apply` in `topos-api` executes edits for both server writes and optimistic browser updates; server issue writes converge in `rewrite` (`server/src/store/issue.rs`).
- **Single filter semantics.** `topos-api` parses filters once; SQL translation and in-memory matching are fuzz-checked against each other in `crates/server/tests/it/filter.rs`.
- **Idempotency and preconditions.** `Store::write` caches responses by `Idempotency-Key`, `dryRun` rolls the same write back after every check, and `Expect::check` enforces optimistic `expect` preconditions.
- **Transactional notifications.** `server/src/store/notification.rs` computes recipients inside the write transaction. A person who created an issue or a comment, or uploaded a file, always hears when an agent rewrites, closes, merges, or trashes it (`News::maker`); this news stays in the inbox while the issue is in the trash. `assignee` identifies the person an issue waits on; agents take work with `POST /issues/{issue}/claim`, which moves only the status, leaving their person following the issue.
- **Generated client surfaces.** Each operation defines one `Call` builder in `topos-api`; `toposctl mcp` derives directly from the compile-time-embedded `docs/openapi.json` (`cli/src/mcp/operation.rs`), and `cli/tests/topos/coverage.rs` enforces that every agent-callable operation has a dedicated `toposctl` command.

### Add a resource

Use `label.rs` across crates as the reference implementation (or `comment.rs` for an issue part). The compiler or named tests enforce each step except step 8.

1. **Migration.** Read `crates/server/schema.generated.sql` for the present schema, then add `crates/server/migrations/NNNN_<what>.sql` with the next free number (never edit or rename a migration after it is merged: `sqlx` verifies checksums and `scripts/migrations-append-only` refuses the push, `migrate` applies any missing version regardless of order, and `/ready` requires all build migrations). Migrations adding foreign keys to live tables (`issues`, `members`, `projects`, ...) must begin with `lock table workspaces in access exclusive mode;` to match the write lock order ([Operating](#operating)). Follow `labels`'s table shape (`workspace_id` default, primary key starting with `workspace_id`, composite foreign keys), then call `enable_workspace_rls(...)` and, if synced or logged, `require_change_log(...)` (passing ignored columns like `updatedAt` as the second argument, or parent column `id => 'issue_id'` for part tables).
2. **`crates/api/src/<resource>.rs`.** Define the response struct matching table columns, request structs with `#[serde(deny_unknown_fields)]` and OpenAPI `example`, `Call` builders, and add the variant to `ObjectKind`. Field doc comments populate the OpenAPI document.
3. **`Names` (`crates/api/src/names.rs` and `crates/server/src/store/names.rs`).** For non-issue resources held whole by the browser, add a field and handle lookup on `Names` and one select to `names::load`. Lists of such resources return all rows and accept no `limit`.
4. **`crates/server/src/store/<resource>.rs`.** Implement `Logged` and one function per operation. Load `Names`, destructure request structs exhaustively (`let LabelPatch { name, color, expect } = patch;`) so forgotten fields fail clippy/check, call `expect.check`, write, and call `tx.record` for each changed row. Issue parts pass their team and issue to `tx.record` so changes update `updatedAt`, history, and browser streams.
5. **`crates/server/src/<resource>.rs` and `lib.rs`.** Add one handler per operation, register it in `api()`, and declare `person`, `admin`, or `browser` in `security` when restricting callers beyond the HTTP method default.
6. **Agent surfaces.** `toposctl mcp` reads handler and field doc comments from the embedded `docs/openapi.json` automatically; document every caller rule there. Add a CLI module (`crates/cli/src/<resource>.rs`) with the verbs `list`, `get`, `create`, `update`, and `delete`, register it in `main.rs`, name it in `help.txt`, and add its commands to `COMMANDS` in `crates/cli/tests/topos/coverage.rs`; `Confirm` (`input.rs`) requires `--yes` where nothing brings the object back, and `global_flags` (`parse.rs`) declares which global flags a verb accepts.
7. **Contract sweep (`crates/server/tests/it/contract.rs`).** Seed objects referenced by examples in `seed`, one foreign object in `seed_foreign`, and any new path parameter in `PATH_PARAMETERS` (`document/components.rs`). Add resource-specific tests beside `contract.rs`.
8. **Random-write sync tests (`crates/server/tests/it/random_writes.rs`).** Add creates, updates, and deletes to `write_at_random` (or `move_people` for non-agent operations) and an `assert_same` check to `changes.rs`. Without this manual step, neither `/changes` nor `/sync` follower tests exercise the new resource.
9. **Generated files.** Run `mise run sqlx-prepare` and commit `crates/server/.sqlx/` and `crates/server/schema.generated.sql`. Run `mise run openapi` and commit `docs/openapi.json`.

### Add a field to an issue

Issue SQL queries serialize and deserialize `IssueRow` as JSON rather than listing columns, so adding a scalar column touches four areas without renumbering SQL parameters:

1. **Migration:** `alter table issues add column ...`, then `mise run sqlx-prepare`.
2. **`topos-api`:** Add the field to `IssueRow` (matching the column name), `Issue`, `NewIssue`, and `IssuePatch` (`crates/api/src/issue.rs`); and handle it in `IssueRow::shown`, `NewIssue::row`, and `IssuePatch::change` (`crates/api/src/issue/edit.rs`, enforced by exhaustive destructuring). Store referenced objects as IDs on `IssueRow`, handles on `Issue`, and resolve via `unresolved.check`.
3. **`topos-cli`:** Add the flag and wiring in `crates/cli/src/issue/create.rs` and `update.rs` (or `Fields` in `issue.rs` for both), and the output line in `issue/show.rs`. `toposctl mcp` inherits the `topos-api` field doc comment from `docs/openapi.json`.
4. **Filter and sort (if applicable):** Add a `Test` or `Sort` variant in `topos-api` (and extend `Around` in `filter/matches.rs` if non-row state is needed); exhaustive matches enforce parser, in-memory matcher, and SQL updates. Add distinguishing issues to `crates/server/tests/it/filter.rs`.
5. **Web UI:** Render in `IssueFields` (`crates/web/src/issue_fields.rs` and `issue_page/fields.rs`); edits flow through `Workspace::edit` and `IssuePatch::apply` with no replica changes. Add pickable fields to `FieldPicker` (`field_picker.rs` / `issue_fields.rs`) and `BINDINGS` (`keys/bindings.rs`); map ID fields to readable history labels in `phrases` (`crates/api/src/change/phrase.rs`), which the browser and `toposctl` share.

Child collections stored in separate tables (labels, relations, link URLs) live on `Parts` (`crates/api/src/issue/parts.rs`). Add the field to `Parts` and one `select` to `add_parts` (`server/src/store/issue/parts.rs`), which destructures `Parts` exhaustively.

### Add a screen

Use `crates/web/src/tokens.rs` as the template for form screens, labels in `crates/web/src/teams.rs` for replica-backed live-saving rows, and `Links` in `crates/web/src/relations.rs` for issue parts.

1. **Route.** Add a `Route` variant (`route.rs`) and matching component. Place settings screens in `Settings` and `pages` (`settings.rs`). Register keyboard scope with `use_screen_commands` (`commands.rs`), and mount non-list screens in `Main` (`shell.rs`).
2. **Reads.** Read replica state (`Names`, issues, favorites, inbox) from `workspace.replica.read()` inside `use_memo` so components re-render only when selected data changes. Fetch non-replicated data with `workspace.read(call)` in `use_resource` or via `form.send`. Never duplicate feed-backed rows in local component state.
3. **Writes.** Use one of the three write patterns in [Read path and browser replica](#read-path-and-browser-replica). Only await `form.ask(call)` manually when a refusal requires custom UI handling (such as a description conflict or reused key).
4. **Confirmations.** Skip confirmation prompts when undo or trash can reverse the action. Use `Delete` (`delete.rs`) for deletes that no key takes back (comments, files, labels, statuses) and `ConfirmMerge` (`relations.rs`) for merges.
5. **Keys and navigation.** Add shortcuts to `BINDINGS` (`keys/bindings.rs`) and handle them in `commands.rs` or the page's handler; register `G`-chord destinations and palette targets in `navigation.rs`.
6. **Per-member replicated data.** Call `tx.record_own(member)` in the store, load the data in `own` (`server/src/store/sync.rs`) and `sync::page`, and merge in `Rows::merge` (`api/src/replica/rows.rs`). Send small collections whole; for large collections, track per-row sequence numbers and tombstones.
7. **Browser test.** Add keyboard-driven Playwright coverage in `e2e/`. `mise run release-check` verifies e2e tests on the release build and enforces the 1 MB compressed asset budget.

## Data model

`crates/server/schema.generated.sql` is the schema after every migration, as `pg_dump` prints it, and `mise run sqlx-prepare` writes it. The migrations in `crates/server/migrations/` have the reason for each table and constraint. Cross-table conventions:

- IDs are UUIDv7. Every workspace table uses primary key `(workspace_id, id)` and composite foreign keys including `workspace_id`.
- Historical handles (issue numbers, team keys, usernames) are retained in lookup tables and never reassigned.
- Authorship (`<role>_user_id`, `<role>_is_agent`, `<role>_client`, where the role is `created_by`, `edited_by` or `actor`) is copied onto authored rows so deleting a token preserves history.
- `changes` is what clients read, and no statement of the store looks a fact up in its `changed` JSON. A fact that a query needs has a column. `changes.request_id` is the `X-Request-Id` of the request that made the change, and `null` for background work.
- Issues, comments, and files go to a 30-day trash (`trashed_at`); all other deletions are permanent. `Store::prune` erases what stayed there for its time, with a `delete` log row that has no fields. Nothing erases a comment or a file sooner, so a secret pasted into one must be revoked.
- `description_versions` holds every text that is not blank, the present one too, and `comment_versions` holds the texts that an edit replaced. Each row has who wrote the text and when. The saves of one person within 10 minutes are one edit (`description::write`). A merge moves the texts of the issue that goes (`merged_from`).
- Per-member data (favorites, notifications) bypasses the workspace change log and advances `members.private_seq`. Issue followers are neither logged nor replicated; they load with the issue.
- Uploaded files emit change rows only when they go to the trash, come back, or are erased (one per referencing issue so open tabs follow, or one without an issue).
- Tables are added only alongside the endpoint or screen that uses them.
- The schema `telemetry` is the exception to these rules. Its rows belong to the operator and not to a workspace: they have no foreign keys, so an insert waits for no workspace lock, and no row-level policy. Instead `topos_app` can only insert, and `telemetry.prune()` deletes what is older than 90 days.

## Background work

Scheduled loops run as Tokio tasks inside `topos-server` (`server/src/schedule.rs`): query due rows, process them, sleep. Row state replaces a separate job queue, and loops remain safe across multiple server instances by taking the workspace lock (a mail digest is claimed under it for 10 minutes). Side effects (history, notifications, due mail) are recorded in the originating write transaction so background failures never fail committed writes. Failures in one workspace do not block others, and graceful shutdown finishes in-flight mail. `serve` watches the loops and the change listener: when one ends by itself, the server logs an error, stops, and exits non-zero, so that the container restarts instead of serving half of its work. A fault of the embedding model never blocks a create, which then answers without `similar`.

## Operating

- **Process model.** One binary serves the API, static web assets, and sync streams, catches panics as `500`, and shuts down cleanly on `SIGTERM` (ending streams first, then draining requests for up to 10 s).
- **Deployment topology.** Four containers on one host (`deploy/compose.yaml`): Caddy, `topos-server`, PostgreSQL, and backup, managed by `scripts/production` locally or over a Docker context with an external env file (`deploy/production.env.example`). An upstream lab proxy terminates TLS; Caddy serves plain HTTP. For single-machine trials without Caddy or a backup mount, `deploy/quickstart.yaml` runs PostgreSQL, a one-shot `operator` migration service, and `topos-server` from the published GHCR image (`scripts/check-quickstart` verifies it during `mise run release-check`).
- **Deploy and rollback.** `mise run build` and `mise run release-check` produce the `topos:COMMIT` image so deploys, rollbacks, restores, and drills reuse the verified artifact without recompiling. `scripts/production deploy` stops the server, writes a dump when there is a workspace, runs `migrate`, and starts the new server. No release runs against the schema of another one, so a migration may rename or rewrite what the release before it reads. If the dump or `migrate` fails, the old server starts again. If `/ready` fails for 90 s and no migration ran, the image before it comes back; after a migration the deploy names the dump to restore instead, because the old release may not read the new schema. `scripts/production rollback` puts the image before back once per deploy, but not the schema. Migrations altering live tables must open with `lock table workspaces in access exclusive mode;` to match the write lock order; `tokens` is read before workspace locking during auth, so schema changes to `tokens` must ship in isolated migrations.
- **Restarts lose no request.** Caddy holds incoming requests up to 30 s while a deploy stops, dumps, migrates, and starts, and retries interrupted `GET` requests and writes carrying `Idempotency-Key` (writes without a key may receive `502`).
- **Health endpoints.** `GET /health` checks process liveness and names the build. `GET /ready` checks PostgreSQL connectivity, presence of every migration version built into the binary, and an active `LISTEN` connection.
- **Logging.** One JSON log line per request with `request_id` matching the `requestId` of every error body, who asked, from where, and why it was refused; a `/health` or `/ready` that succeeds has none. Paths, queries, request bodies, credentials, and email addresses are never logged. The server logs to the host's journal (`journald`), which keeps the lines of a container that a deploy replaced.
- **Telemetry.** `middleware::wrap` makes one row for each `/api/` request, and `POST /api/v1/telemetry` takes what people did in the browser; both are private to the operator, who reads them with `scripts/production query` as `topos_analyst` ([docs/telemetry.md](telemetry.md)). Rows wait in a bounded queue, and one task (`server/src/telemetry.rs`) writes them in batches. No request waits for it: rows are dropped and counted when the queue is full or the database refuses them. `serve` writes what still waits before it ends.
- **Configuration.** `serve` reads required env vars `TOPOS_DATABASE_URL` (`topos_app`), `TOPOS_LISTEN`, `TOPOS_PUBLIC_URL`, `TOPOS_WEB_DIR`, `TOPOS_FILES_DIR`, `TOPOS_MODEL_DIR`, `TOPOS_MAIL_URL`, and `TOPOS_MAIL_FROM`, plus optional `TOPOS_MAIL_DELAY` (default `1800` s), `TOPOS_FILES_GB` (default `20`), and `TOPOS_DATABASE_CONNECTIONS` (default `16`). Operator subcommands read `TOPOS_OWNER_DATABASE_URL`. Missing variables halt startup with their name. No signing key is configured; sessions and tokens are random secrets stored as hashes.
- **Mail.** `server/src/mail.rs` sends plain-text SMTP after commit with a timeout so locks never wait on SMTP. `TOPOS_MAIL_URL` accepts `smtp://...`, `smtps://...`, or `log` (dev-only log output including sign-in codes).
- **Client IP.** Rate limits on sign-in and telemetry use `X-Real-IP` set by Caddy (`RequestContext::client_address`); do not expose `topos-server` directly without a proxy that overwrites `X-Real-IP`. Caddy takes the client from `X-Forwarded-For` only when the request comes from Docker's own `172.16.0.0/12`, where the upstream proxy arrives, so clients on the LAN and the VPN keep their address and cannot make one up. <!-- check-private: allow Docker bridge range --> Docker gives a network another range when that one is used up, and then every client has the address of the gateway: set `TOPOS_TRUSTED_PROXIES` in the env file to the subnet that `docker network inspect topos_default` shows. Set it to the address of the upstream proxy when that is on another host.
- **File storage.** Uploaded bytes live in `TOPOS_FILES_DIR` beside the database (`server/src/disk.rs` isolates storage if a multi-host setup later needs object storage). Uploads stream to disk and `fsync` before opening the database transaction; per-workspace quota counts bytes on disk (including in-flight uploads and files in the trash). Failed uploads delete immediately; an hourly sweep cleans orphans. Browser image URLs use `File::address` with `?workspace=` because `<img>` requests cannot set `Topos-Workspace`.
- **Interrupted uploads.** During deploy shutdown, in-flight uploads get 10 s to finish. Caddy buffers up to 4 MB and retries smaller uploads automatically; larger interrupted uploads fail with `502` (never a partial file, because `Content-Length` is checked) and clients retry with the same `Idempotency-Key`.
- **GitHub webhook.** Only `POST /api/v1/webhooks/github/{workspaceSlug}` requires internet exposure, restricted where possible to GitHub's `hooks` IP ranges (<https://api.github.com/meta>). Because GitHub does not retry after its 10 s timeout, Caddy retries deliveries interrupted by a deploy (handling is idempotent).
- **Embedding model.** `scripts/model` downloads three pinned Hugging Face files (`MongoDB/mdbr-leaf-mt` int8 ONNX, 24 MB, 512 tokens) and ONNX Runtime 1.28.3 (24 MB) verified by SHA-256 into the shared host cache (`.model`) and bakes them into the container image so runtime fetches nothing. Changing models requires updating the file list, `Model::NAME`, and a migration if vector dimensions change, after which the server re-embeds all passages.
- **Backup.** A daily backup container writes a PostgreSQL dump to remote storage, verifies it by reading it back, retains the newest 14 dumps, and copies referenced immutable files (deduplicated across dumps; unreferenced files are pruned). If referenced files are missing, it retries up to three times before keeping the dump, logging missing files, and exiting non-zero. The container reports unhealthy if the latest dump is older than 26 hours.
- **Restore.** `scripts/production restore DUMP` builds the restored database and file tree beside the live ones and swaps names last so the replaced copy remains available. Before starting `serve`, `topos-server after-restore` advances every workspace change sequence by 1,000,000, advances every team issue counter by 1,000, and appends a `reset` log row so existing clients reload and post-backup issue keys cannot collide.

## Verification

Tests exercise real entry points against the full router, migrated PostgreSQL, the `toposctl` binary, and Playwright without mocking the store. [AGENTS.md](../AGENTS.md) lists the three check tiers. Rules are proven once at the HTTP layer (`crates/server/tests/it/`); CLI and browser tests verify reachability through each surface.

Key automated proofs (extend each when adding a resource):

- **OpenAPI document** (`server/tests/openapi_document.rs`): the committed `docs/openapi.json` is what the server serves, it is valid OpenAPI 3.2, and every operation documents its errors. It needs no database. In every other server and CLI test, `server/tests/it/world/documented.rs` fails a test that meets an error status or a conflict that its operation does not document.
- **Contract sweep** (`server/tests/it/contract.rs`): reads the OpenAPI document and exercises every operation across six caller classes, cross-workspace IDs/handles (no answer, refused or not, holds a name, ID, or secret of another workspace), unknown fields, missing auth, and idempotent replays. What an extractor refuses before the handler runs (wrong types, oversized bodies, unknown parameters and sessions) is tried once per extractor (`EXTRACTORS`), not on every operation.
- **Catalog test** (`server/tests/catalog.rs`): verifies RLS policies, composite foreign keys, change-log triggers, an index for each foreign key, leakproof key columns, the functions of the owner, the rights of `topos_app` and of `topos_analyst`, and that `IssueRow` has a field for each column of `issues`.
- **Schema snapshot** (`server/tests/schema_snapshot.rs`): checks names, schemas, `search_path` and deletes in `schema.generated.sql`, and the joins in `.sqlx/`, without a database. `mise run check` fails when either is stale.
- **Feed followers** (`changes.rs`, `sync.rs`): apply random concurrent writes while followers consume `/changes` and `/sync/stream` with random disconnects and assert equality with a fresh load.
- **Filter parity** (`filter.rs`): compares SQL and in-memory filter/sort evaluation on random queries.
- **Query budget at scale** (`scripts/check-size`, release tier): checks PostgreSQL buffer reads per endpoint at 100,000 issues.

Expensive checks run outside the default tiers: `mise run search-eval` measures duplicate retrieval on real issue pairs after search or model changes, `scripts/try-agents` exercises CLI/MCP usability on fresh agents after interface or help changes, and `mise run drill` verifies live deploy, rollback, and restore on real images before risky migrations.

## Complexity alarms

Treat any proposal to introduce the following as an architectural regression:

- A second struct layer between the store and `topos-api`, beyond the private row types for stored JSON.
- Repository traits, a service layer, or an in-process event bus.
- A separate browser write router.
- Hand-maintained field lists for history, change feeds, filters, or CLI output.
- An embedded rich-text editor, browser IndexedDB/SQLite store, or offline write queue.
- Tests that mock the store.
