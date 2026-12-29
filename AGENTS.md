# Topos

## Commands

Run `scripts/setup` once per clone or worktree before compiling. It generates `.cargo/sccache` (required by `.cargo/config.toml`), downloads the embedding model to `.model`, and installs `prek` hooks.

Use the narrowest check during editing:

- Targeted Rust tests: `mise run test --test it team::` (starts Postgres, sets `SQLX_OFFLINE=true`, and passes `--include-ignored`; use instead of bare `cargo test`).
- Host and WebAssembly clippy: `mise run clippy` (checks both host and `wasm32-unknown-unknown`; bare `cargo clippy` skips the browser crate).
- Single static check: `prek run <hook-id> --files <paths>` (add `--stage pre-push` for push-stage hooks; IDs are in `.pre-commit-config.yaml`).
- Targeted browser test: `mise run e2e people.spec.ts` (rebuilds `topos-web`, `topos-server`, and `toposctl`, then runs Playwright).
- Database artifacts after migration or query changes: `mise run sqlx-prepare` (updates `crates/server/schema.generated.sql` and `crates/server/.sqlx/`; commit both).
- API document after handler or `topos-api` changes: `mise run openapi` (updates `docs/openapi.json`; commit it).

Pass `--workspace` (and `env -u RUSTUP_TOOLCHAIN` if your shell exports `RUSTUP_TOOLCHAIN`) to direct debug `cargo` commands, such as `env -u RUSTUP_TOOLCHAIN cargo check --workspace`. Passing `-p` changes active `topos-api` features and recompiles shared crates.

Run full gates before merging or releasing:

- Pre-merge gate: `mise run check` (both `prek` stages, `sqlx-prepare -- --check`, all Rust tests, and the Playwright suite).
- Pre-release gate (before a release, or after bundle-size or query-plan changes): `mise run release-check` (release build, 1 MB compressed bundle budget, 100,000-issue query budget, and release browser tests).

Run `mise tasks` for dev servers, local workspaces, and operational tasks.

## Conventions

Code identifiers, schema names, and database columns use standard industry terminology. Prose, comments, and user-facing messages use simplified English: short sentences, active voice, and familiar words.

## Read Before Changing

| Task | Read | Why |
| --- | --- | --- |
| Reading or changing database tables, constraints, or queries | `crates/server/schema.generated.sql` | Current schema after all migrations in one file |
| Adding a resource, issue field, or screen, or changing write or sync paths | `docs/architecture.md` | Required touchpoints ("Add a resource", "Add a field to an issue", "Add a screen") and sync-test hooks |
| Changing HTTP endpoints, handles, errors, filters, retries, or CLI/MCP behavior | `docs/api.md` | Cross-cutting API and client contract rules not encoded in `docs/openapi.json` |
| Changing request logging, browser events, or analyst SQL | `docs/telemetry.md` | Table and column contract that saved operator queries rely on |
