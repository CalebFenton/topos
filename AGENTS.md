# Topos

## Commands

Run commands from the repository root. Agent shells export `RUSTUP_TOOLCHAIN`, which overrides `rust-toolchain.toml` (causing `cargo` to fail with "requires rustc 1.100"). Run `cargo` and `dx` through `env -u RUSTUP_TOOLCHAIN` as the tasks below do.

| Task | Command |
| --- | --- |
| Set up a clone or worktree (required before compiling; installs the shared `sccache` wrapper named in `.cargo/config.toml`) | `scripts/setup` (requires [mise](https://mise.jdx.dev); idempotent) |
| Run one static check | `prek run <hook-id> --files <paths>`, with `--stage pre-push` for a hook of that stage (IDs in `.pre-commit-config.yaml`) |
| Run every static check (~3 s each when warm, ~15 s at push after a Rust edit; `scripts/build` runs both before it makes an image) | `prek run --all-files`, then `prek run --stage pre-push --all-files` |
| Run a targeted test module (10-25 s with build, 2 s without; `it` holds server tests) | `mise run test --test it team::` (forwards arguments to `cargo test`) |
| Pre-merge verification: every static check (clippy is a push hook), the generated schema and `.sqlx/`, all tests, and the browser checks (~3 min after an edit) | `mise run check` (logs duration via `scripts/timed`) |
| Pre-release verification: browser checks, and 100,000-issue query budget (~3 min build, 1 min check) | `mise run release-check` |
| Start this checkout's PostgreSQL | `mise run db` (`TOPOS_POSTGRES_PORT`, default `54390`; set another port per additional checkout) |
| Serve with hot reload | `mise run dev` (<http://127.0.0.1:7310>, `TOPOS_PORT`) |
| Create a dev workspace and print a token | `mise run workspace` (then `TOPOS_URL=http://127.0.0.1:7310 TOPOS_TOKEN=... target/debug/toposctl issue list`; a debug build never reads the saved login) |
| Sign in during development | Enter `dev@example.com`; read the code from `mise run dev` logs (`TOPOS_MAIL_URL=log`) |
| Install the CLI as `~/.local/bin/toposctl` | `mise run install` |
| Build and run the release server (also builds `topos:COMMIT` on a clean checkout) | `mise run build`, then `mise run serve` |
| Run clippy for host and WebAssembly targets | `mise run clippy` |
| Deploy, roll back, or restore production | `scripts/production` (prints subcommands) |
| Test deploy, rollback, and restore locally (~2 min plus any missing image builds; fails on a busy host) | `TOPOS_PORT=... mise run drill` (`drill restore` and `drill deploy` run each half) |
| Run Playwright browser checks (~40 s for one file, 75 s for all) | `mise run e2e people.spec.ts` (`mise run e2e-many` benchmarks 100,000 issues) |
| Exercise CLI or MCP against fresh agents | `scripts/try-agents` (run `seed` once, then a surface and model) |
| Regenerate the API document after an edit of a handler or of `topos-api` (`mise run api-docs` shows it in a browser) | `mise run openapi` and commit `docs/openapi.json` |
| Regenerate the schema snapshot and the offline SQLx query cache after query or migration edits | `mise run sqlx-prepare` and commit `crates/server/schema.generated.sql` and `crates/server/.sqlx/` |

Build with `--workspace` rather than `-p` (for example, `cargo build --workspace --bin topos-server`): `-p` compiles most crates a second time with a different feature set.

Read [crates/server/schema.generated.sql](crates/server/schema.generated.sql) first for anything about the database: it is the schema after every migration, and `mise run check` fails when it is stale.

Identifiers, schema names, and column names use standard industry terminology; simplified English is for prose, comments, and user-facing messages.

Architecture and resource recipes live in [docs/architecture.md](docs/architecture.md). API conventions live in [docs/api.md](docs/api.md). Follow [Add a resource](docs/architecture.md#add-a-resource) when adding a table, endpoint, or command.

## Work tracking

Work items live in Topos team `TOPOS` (`toposctl auth status` shows the connection; run `toposctl skill` for the full CLI guide). Read an item with `toposctl issue get TOPOS-12`, search before creating with `toposctl search "TEXT" --team TOPOS`, claim work with `toposctl issue claim TOPOS-12`, and file with `toposctl issue create --team TOPOS -t "TITLE" -d "MARKDOWN"`. Record open work, follow-ups, and owner decisions in Topos, not in repository docs or `TODO` comments. End commit subjects with the item ID when applicable, such as `Add the issue list view (TOPOS-12)`.
