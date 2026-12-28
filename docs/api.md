# Topos API: core

The OpenAPI 3.2 document ([docs/openapi.json](openapi.json), which a server serves at `/api/v1/openapi.json`) is the reference for paths, parameters, fields, limits, enums, examples, and per-operation rules; `topos-server` generates it from code doc comments and validates every request against it. `toposctl call OPERATION --help` displays the same text. This document specifies cross-cutting API conventions: transport, authentication, handles, errors, pagination, writes, filters, the change feed, migration, and agent interfaces. Server internals live in [docs/architecture.md](architecture.md).

This API targets coding agents on a developer machine (via `toposctl` or HTTP) and the browser app (which uses the same write endpoints).

## Conventions

### Transport

- All paths below are prefixed with `/api/v1` unless noted otherwise. Bodies are UTF-8 JSON with `snake_case` field names.
- Timestamps are RFC 3339 in UTC. Calendar dates (such as `due_date`) are `YYYY-MM-DD`.
- `/api/v1/openapi.json` requires no credentials; `topos-server openapi` prints it without a database. `mise run api-docs` shows the committed one in a browser.
- A create that answers `201` with one object sends its path in `Location`. A dry run and a batch do not.
- `RateLimit` and `RateLimit-Policy` on every response within a rate limit say how many requests are left. A `401` has `WWW-Authenticate: Bearer`.

### Authentication

- API tokens use `Authorization: Bearer topos_...`. Each token binds to one user in one workspace, so paths do not include a workspace slug.
- Browser sessions use an `HttpOnly` session cookie identifying a person across workspaces. Workspace requests authenticated by cookie must send `Topos-Workspace: <slug>` (omitting it returns `400`; inaccessible or nonexistent workspaces both return `403`).
- Requests with a token may also send `Topos-Workspace`; a mismatch with the token's workspace returns `403`.
- Cookie authentication requires `Sec-Fetch-Site: same-origin` (or `none` on reads so direct file links open in a browser tab); other values return `403`.
- Token kinds (`kind`):
  - `agent`: full member access to issues, teams, statuses, labels, projects, milestones, cycles, views, comments, links, and files; read-only access to users, invitations, tokens, GitHub, and workspace settings (except self-revocation). Restricting admin mutations prevents prompt injection in issue text from inviting users or altering workspace configuration.
  - `read_only`: reads everything a member can read; rejects all writes with `403`.
  - `person`: full user permissions except creating tokens (token creation requires a browser session so a stolen token cannot mint replacements).

### Actors

Every write records an `actor` object on authored resources and change entries:

```json
{ "user": "caleb", "agent": true, "client": "claude-code@laptop" }
```

- `agent` is `true` for `agent` tokens and external integrations.
- `created_by` keeps the first author. A comment that somebody edited also has `edited_by`, so an agent's edit of its person's comment never shows as the person's.
- `client` is the token name, `web` for browser sessions, `topos` for system actions (such as erasing what was in the trash for 30 days, where `user` is `null`), or an integration label such as `GitHub acme/api#7` (`user: null`, `agent: true`).

### Identifiers and handles

Every object has a UUIDv7 `id`. Wherever a path, body, or filter references an object, its handle works interchangeably with `id`:

| Object | Handle |
| --- | --- |
| Issue | `key` (`ENG-123`); keys from prior teams or prior team keys continue to resolve |
| Team | `key` (`ENG`); former team keys continue to resolve |
| Status | `name`, scoped to the issue's team |
| Label | `name` |
| User | `username`, email, or `me`; former usernames continue to resolve |
| Token | `name`, or `me` for the calling token |
| Invitation | Email address |
| Project, view | `name` |
| Milestone | `name`, scoped to the issue's project |
| Cycle | `number`, `active`, or `next`, scoped to the issue's team |

- Handles match case-insensitively and must be percent-encoded in URL paths.
- Names are case-insensitively unique within their scope (status per team, milestone per project, token per user, and label, project, and view per workspace).
- Issue keys, team keys, usernames, and issue numbers are never reassigned, even after erasure.
- `me` and `none` are reserved and rejected as usernames, labels, statuses, projects, or milestones.
- Team-scoped handles resolve against the request's target `team` (for example, `{ "team": "OPS", "status": "Triage" }` resolves `Triage` in `OPS`).
- Responses return handles instead of UUIDs (`"status": "In Progress"`, `"assignee": "caleb"`, `"parent": "ENG-12"`) to save agent tokens.

Unresolved handles return up to 10 nearest `candidates`:

- In a URL path (including malformed issue keys such as `ENG-0x`): `404` with top-level `candidates`.
- In a request body or filter: `422` with `unknown_reference` and `candidates` inside `errors[]`.

Objects in another workspace return the same error as nonexistent objects.

### Errors

Every 4xx and 5xx response returns an RFC 9457 problem document (`application/problem+json`). Branch on `code`; `detail` states the corrective action; `request_id` matches `X-Request-Id` and server logs.

| Status | `code` | Meaning | Retry as is? |
| --- | --- | --- | --- |
| 400 | `malformed_request` | Invalid JSON or missing/malformed header. | No |
| 401 | `unauthenticated` | Missing, unknown, or expired credential, or departed member (`detail` names `toposctl auth login`). | No |
| 403 | `forbidden` | Insufficient role, restricted token kind, browser-only endpoint, or unauthorized workspace. | No |
| 404 | `not_found` | Unknown path or object not in this workspace. | No |
| 405 | `method_not_allowed` | Path does not support this HTTP method. | No |
| 406 | `not_acceptable` | `Accept` takes none of the media types of the operation. | No |
| 409 | `conflict` | State conflict; branch on `reason`. | No |
| 413 | `too_large` | Body exceeds size limit (`detail` gives limit) or workspace file quota is full. | No |
| 415 | `unsupported_media_type` | Expected `application/json` (or `application/octet-stream` for file uploads). | No |
| 416 | `range_not_satisfiable` | The file has no such part. | No |
| 422 | `validation_failed` | Invalid request field(s); inspect `errors[]`. | No |
| 422 | `idempotency_key_reused` | `Idempotency-Key` was previously used for a different request. | No |
| 429 | `rate_limited` | Rate limit exceeded; wait `Retry-After` seconds. | Yes, after wait |
| 500 | `internal` | Server fault. | Yes, with same `Idempotency-Key` |
| 503 | `unavailable` | Server restart or database timeout; write outcome unknown. | Yes, with same `Idempotency-Key` |

Conflict `reason` values on `409` responses (with `existing` naming the blocking handle or `id` when applicable):

| `reason` | Conflict | Extra fields |
| --- | --- | --- |
| `name_taken` | Name, key, username, slug, or issue `number` is already in use. | `existing` |
| `id_taken` | Client-supplied `id` is already in use. | `existing` |
| `cycle` | Parent, `blocks`, or `duplicate_of` chain would loop. | `path` (issue keys in loop) |
| `already_duplicate` | Issue is already a duplicate of another. | `existing` |
| `in_trash` | Target or referenced issue, or the comment, is in the trash; restore first. | `existing` |
| `value_changed` | Field differs from [`expect`](#conditional-writes). | `current` (current values of mismatched fields) |
| `description_changed` | Description is newer than `description_version`. | `current`: `{ "description", "description_version" }` |
| `edit_mismatch` | `old` text in `description_edits` did not occur exactly once. | `entry` (0-based index), `count` |
| `status_in_use` | Issues use this status and `move_to` was omitted. | `count`, `trashed_count` |
| `default_status` | Cannot delete the team's default status. | |
| `project_in_use` | Issues remain in the project or team being removed. | `count` |
| `last_in_category` | Cannot delete the last status in its category for the team. | |
| `last_admin` | Workspace would have no remaining admin. | |

Field error codes in `errors[]`:

| `code` | Meaning |
| --- | --- |
| `required` | Required field is missing. |
| `unknown_field` | Unrecognized field or query parameter (never silently ignored). |
| `unknown_reference` | Handle or `id` matches no object. |
| `ambiguous_reference` | Handle matches more than one object (carries `candidates`). |
| `invalid_value` | Disallowed value (carries `allowed` for enum sets). |
| `too_long` | Value exceeds maximum length. |
| `read_only` | Response-only field; `message` names the writable field (such as `status` for `completed_at`). |

Validation runs in two passes, reporting all errors per pass: schema/shape first (unknown fields, missing fields, types, lengths), then reference resolution. Whole-body errors use an empty `field`.

### Limits

Field-level limits live in the OpenAPI document. Request- and system-level limits:

| Subject | Limit | Exceeded status |
| --- | --- | --- |
| Request body | 2 MiB | `413` |
| Single file upload | 25 MB (25,000,000 bytes) | `413` |
| Workspace total files | 20 GB (or `TOPOS_FILES_GB`); deleted files count until 30 days in the trash are over | `413` |
| Link URL | 2,000 bytes | `422` |
| Filter | 10,000 characters, 50 terms/groups, 200 values per term | `422` |
| API requests | 50/s (burst 200) per token or browser session | `429` |
| Sign-in code requests | 10/min per client IP | `429` |
| Sign-in codes | 4 per email in 10 minutes | `429` |
| Request timeout | 30 seconds (excluding [`wait`](#changes)) | `503` |

- Rate limits are isolated per token/session; `429` responses include `retry_after` in the JSON body alongside `Retry-After`.
- NUL characters are rejected with `invalid_value`. Titles must be single-line and are measured after trimming.

### Reads

- Lists return `{ items, next_cursor, head }`. Pass `next_cursor` as `?cursor=` with the same filter and sort until `next_cursor` is `null`. Malformed or mismatched cursors and out-of-range `limit` values return `422`.
- Only issues and issue comments paginate. `GET /search` and `GET /issues/{issue}/similar` accept `limit` without pagination and include `pending_vectors` (count of descriptions and comments awaiting background embedding); `GET /changes` advances with `after`. All other lists return every item with `next_cursor: null` and reject `limit` and `cursor`.
- `head` is the newest change sequence when the first page was read. Invitations, tokens, and GitHub settings are unlogged and do not advance `head`; per-member favorites and notifications allocate a sequence number without adding a public log row.
- Issue list rows omit `description`, `sub_issues`, and the five relation fields unless requested via `?fields=`.
- `?fields=a,b` selects fields on any workspace read or write response; unselected fields are omitted, and unknown field names return `422`.
- **Sorting.** Issue lists accept `?sort=<field>` (prefix `-` for descending). Ties break by `id` in the sort direction; null dates and estimates sort last in both directions. Unknown sort names return `422` with `allowed`.
- **Consistent full scan.** Sort by `created` (immutable) rather than `-updated` to avoid skipping issues modified mid-scan, then tail `GET /changes?after=<head>` using the first page's `head`.
- **`Topos-Seq`.** Every workspace response includes `Topos-Seq`, the highest change sequence reflected in the response (and the starting `after` cursor for `GET /changes`).
- **`Time-Zone`.** Optional IANA time zone request header (such as `Europe/Berlin`) used to interpret calendar days in filters; defaults to UTC.

### Writes

- `POST` creates return `201` with the created object; other writes return `200` with the updated object; `DELETE` calls that leave no object return `204` with an empty body. `POST /issues?similar=true` embeds the issue's opening passage, stores that vector with the write, and returns up to five nearest existing issues in `similar` (combinable with `?dry_run=true`).
- Creates of teams, statuses, labels, views, projects, milestones, issues, and comments accept an optional client-generated UUIDv7 `id`.
- Creates of issues accept an optional `number` from admins and their agents (see [Migration](#migration)); anybody else gets `403`.
- `PATCH` updates only specified fields. Explicit `null` clears nullable fields and returns `invalid_value` on non-nullable fields.
- `PATCH` replaces `labels` wholesale; `add_labels` and `remove_labels` mutate label membership without a prior read.
- Concurrent writes to distinct fields merge cleanly. On the same field, last write wins except for `description` (requires `description_version`) and [`expect`](#conditional-writes).
- No-op writes return `200` without adding a change row or updating `updated_at`.

#### Conditional writes

Every `PATCH` accepts `expect`: a map of expected current field values in API format. Any mismatch leaves the object unchanged and returns `409` with `reason: "value_changed"` and `current`:

```json
{ "status": "In Progress", "expect": { "status": "Todo" } }
```

- Agents claim issues atomically by moving `status` to `"In Progress"` with `expect` on the observed status; leave `assignee` for the person the issue waits on.
- `expect` may name any field on the object (including read-only fields such as `updated_at`); unknown fields return `unknown_field`.
- Values compare against exact response representations (`"In Progress"`, exact username rather than `me`).
- `description_version` applies the same optimistic concurrency check to `description` replacements.

#### Safe retries

Every `POST`, `PATCH`, `PUT`, and `DELETE` (except the exclusions below) accepts an `Idempotency-Key` header (1 to 255 characters, optionally quoted). Generate a fresh key per logical write and reuse it when retrying.

- Reusing a key with the same credential, method, path, query (ignoring `fields`), and body within 24 hours replays the original response with `Idempotency-Replayed: true` and performs no write. Reusing a key with a different request returns `422` `idempotency_key_reused`.
- Concurrent retries while the first request is in flight wait for its result.
- Failed/refused requests are not cached; fix the request and retry with the same key.
- The CLI generates a key per invocation, reuses it on internal retries, and prints it on ambiguous failure. `toposctl issue create` (and MCP `create_issue`/`create_issues`) derives a deterministic key from the request so duplicate calls within 24 hours return the first issue (`--new` forces a new issue); `toposctl comment create` uses a fresh key per run.
- `/auth/*`, `/account/*`, `POST /invitations`, `POST /tokens`, and `PUT /github` do not store idempotency records (secrets or post-commit mail status must not be cached, and uniqueness constraints prevent duplicates).

#### Dry runs

`?dry_run=true` on a workspace write runs the whole write, including the checks that wait for a commit, answers as the write would, and rolls back: no change, no `seq`, no idempotency record. `POST /files`, `POST /invitations`, `POST /tokens`, and `PUT /github` do not take it (`422` `unknown_field`), because they do more than write to the database or answer with a secret.

### Compatibility

Within `v1`, fields, enum values, and endpoints are only added and `operationId` values do not change; clients must ignore unknown response fields and enum values. Breaking changes remain permitted until a workspace outside the owner's organization exists.

## Filter

A single filter syntax is shared by `?filter=`, the CLI, and the web UI. Space-separated terms form a conjunction; `or` separates alternatives.

| Form | Example | Meaning |
| --- | --- | --- |
| `field:value` | `assignee:me` | Field equals value |
| `field:a,b` | `status:Todo,"In Progress"` | Field matches any listed value |
| `-field:value` | `-label:wontfix` | Negation of the term |
| `field:>value` | `updated:>-7d`, `estimate:<=3` | Comparison (`>`, `>=`, `<`, `<=`) on date, timestamp, or estimate |
| bare word | `password reset` | Case-insensitive substring match in title (`GET /search` searches descriptions and comments too) |
| `or` | `assignee:me or creator:me assignee:none` | Lower precedence than space: `(assignee:me) or (creator:me and assignee:none)` |
| `( )`, `-( )` | `team:ENG (label:bug or priority:urgent)` | Parenthesized group (negatable) |

| Field | Values |
| --- | --- |
| `key` | Issue keys |
| `team`, `status`, `category`, `priority` | Name or handle |
| `assignee` | User handle, `me`, `none` |
| `creator` | User handle, `me` |
| `by` | `agent` or `person` |
| `read` | `yes` or `no` (whether a person marked the current title and description as read) |
| `label` | Label handle, `none` |
| `parent` | Parent issue key (direct children), `none` |
| `project` | Project handle, `none` |
| `milestone` | Milestone name (across all projects), `none` |
| `cycle` | Cycle number, `active`, `next` (across all teams), `none` |
| `blocked`, `blocking` | `yes`, `no` |
| `link` | Full URL, hostname (such as `github.com`), `none` |
| `created`, `updated`, `completed` | Date or RFC 3339 timestamp |
| `closed` | Date or timestamp of completion or cancellation |
| `due` | Date, `none` |
| `estimate` | Integer, `none` |
| `trashed` | `yes`, `no` (defaults to excluding trashed issues when omitted) |

- `label:a,b` matches either label; `label:a label:b` requires both.
- `or` and `and` are case-insensitive (`and` is equivalent to space); space binds tighter than `or`.
- Double quotes escape spaces, commas, colons, parentheses, `or`, and `and`; use `\"` for a literal quote.
- Terms never match empty fields unless `none` is given (`-assignee:caleb` includes unassigned issues).
- Days accept `YYYY-MM-DD`, `today`, or relative offsets (`-7d`, `+7d`). `created:D` spans all of day `D`, `<D` is before it starts, and `>D` is after it ends. Full RFC 3339 timestamps require quotes: `created:>"2026-12-08T15:04:05Z"`.
- `status:Todo` without `team:` matches `Todo` across all teams; a status name absent from every team returns an error.
- `blocked:yes` and `blocking:yes` consider only open, non-trashed issues on both sides. Actionable work is `category:unstarted blocked:no`.
- `link:` values containing `://` match one normalized URL; bare hostnames match the host and subdomains (`link:github.com` matches `gist.github.com` and not `notgithub.com`).
- `parent:none` includes issues whose parent is in the trash.
- Invalid filter terms return `422` naming the term and listing valid fields.

## Changes

Every workspace write appends one ordered log row per modified object in the same transaction. Batches add one row per object, and cascades (deleting a status or label) add a row for each affected issue. Renaming a status, label, project, milestone, or team logs only that object, as does moving an issue between teams; clients caching handle-based responses must propagate renames locally.

Sequence numbers (`seq`) increase monotonically per workspace in commit order and are never reused. Gaps are normal (from rollbacks or per-member `private_seq` writes) and do not indicate lost rows.

Start tailing from a list `head` or response `Topos-Seq` via `GET /changes?after=N` (oldest first; `0` starts from the beginning; `after > head` returns `422`):

- Always pass `next_after` (not `head`) on subsequent calls to avoid skipping rows on truncated pages and to skip non-matching rows when filtering by `issue` or `team`.
- `wait` (up to 30 s) long-polls until a matching row commits or the timer expires.
- `issue` filters to that issue, its comments, links, and files; `team` filters to that team (cross-team issue moves appear under both teams). `reset` rows match every filter.
- Membership joins, removals, and profile/role updates log under `user`.
- `team` holds the object's current team key (needed to disambiguate team-scoped status handles).
- `handle` is the object's handle at the time of the change (`null` for comments and links; a file's name, which is no reference: use its `id`).
- File uploads emit no row (the referencing comment or `description_version` logs the change); moving a file to the trash, restoring it, and erasing it log one row per referencing issue, or one row with `issue: null` when no issue references it.
- Labels and relations log as issue `update` rows; a relation logs on both issues (`blocked_by` on one, `blocks` on the other).
- `changed` maps each changed field to `{ "from", "to" }` (`from` is `null` on `create`). Long text records version numbers rather than text bodies.
- `op: "trash"` and `op: "restore"` mark an issue, comment, or file that went to the trash or came back. An edited comment logs its `version`; `GET /comments/{comment}/versions` has the replaced texts, as `description-versions` has those of an issue or a project.
- `op: "delete"` marks permanent deletion (including issues erased after 30 days in trash, whose prior log rows retain their `seq` with `changed` cleared and `issue: null`).
- `op: "reset"` (emitted after backup restore) invalidates prior incremental state; re-fetch needed objects and resume from the `reset` row's `seq`.

The browser uses a private `/sync` feed excluded from this contract; there is no public event stream.

## Migration

An agent moves issues from another tracker: it reads them with that tracker's own CLI or API, and writes them with `toposctl`. Issues can keep their keys, so that references in branches, commits, and texts still lead to them:

```sh
toposctl issue create --team ENG --number 42 -t "Login fails" --description-file ENG-42.md
```

- `number` (`--number`) on `POST /issues` and in each entry of `POST /issues/batch` fixes the key of a new issue. It takes the role `admin`: an admin's browser session, `person` token, or `agent` token.
- A number that is or was ever in use returns `409` `name_taken` with the key in `existing`. That includes the numbers of issues that were merged, moved to another team, or erased. Two entries of a batch with one number return `422`.
- The team counts on from the highest number: after `ENG-42`, the next issue without a `number` is `ENG-43`.
- Times and authors are those of the write. Put the original ones into the description or a comment if they matter.

`scripts/production backup` writes a complete copy of the database and its files, and `scripts/production restore` brings it back. There is no export through the API.

## Agents

Agents connect via CLI (`toposctl`) or MCP (`toposctl mcp`), authenticated with `toposctl auth login` or `TOPOS_TOKEN` (respecting `agent` and `read_only` token restrictions):

- **Shell agents:** Run `mkdir -p ~/.agents/skills/topos && toposctl skill > ~/.agents/skills/topos/SKILL.md` (regenerate after upgrading `toposctl`).
- **MCP clients:** Configure `{ "mcpServers": { "topos": { "command": "toposctl", "args": ["mcp"] } } }` over stdio.

Both surfaces derive operations dynamically from the server's OpenAPI document:

- High-frequency workflows have dedicated `toposctl` subcommands with compact text output; `toposctl call OPERATION key=value...` invokes any operation (`toposctl call --list` lists permitted operations; `toposctl call OPERATION --help` prints arguments).
- `toposctl mcp` exposes nine core operations as direct tools plus `call_operation` and `describe_operation`, filtered to operations the token's `security` permits.
- Both `toposctl call` and MCP flatten path, query, and body arguments into one object. JSON from `toposctl` omits `null` fields; MCP omits empty arrays too.
- File operations use local filesystem paths: `upload_file` takes `path`, and `get_file_content` takes `save_to`.
- MCP errors are text: field errors or `detail`, the available names, and the `current` values of a `409`.
- `toposctl` maps errors to exit codes: `1` no final answer (network, `429`, `500`, `503`), `2` wrong request, `3` unknown name (`404`, or a `422` whose errors are all `unknown_reference`), `4` not signed in or not allowed (`401`, `403`), `5` conflict (`409`). With `-j`, stderr has one line `{"error": {...}}`, which names flags in place of API fields.
- `toposctl` connects only to the server that `TOPOS_URL` with `TOPOS_TOKEN`, or a saved login, names (`~/.config/topos/login.json`, or the file in `TOPOS_CONFIG`). Debug builds read a saved login only from `TOPOS_CONFIG`.
- `create_issue` and `create_issues` derive deterministic `Idempotency-Key` headers from the request payload (matching `toposctl issue create`).
