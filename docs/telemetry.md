# Telemetry

Topos keeps one row for each API request and one for each thing that a person does in the browser. An operator, or an agent of one, reads them with SQL to learn what callers get wrong, what is slow, and what nobody uses. This page is the contract of the names: a query that somebody saved relies on them.

`crates/server/migrations/0004_telemetry_and_analyst.sql` makes the tables, `crates/server/src/telemetry.rs` fills them, and `crates/server/tests/it/telemetry.rs` runs each query of this page.

## Read it

```sh
scripts/production query "select count(*) from telemetry.requests"
scripts/production query <report.sql
```

The command runs `psql` as `topos_analyst`. That role reads `telemetry.requests`, `telemetry.events`, and these tables of every workspace: `workspaces`, `teams`, `statuses`, `labels`, `projects`, `milestones`, `cycles`, `views`, `members`, `issues`, `comments`, `links`, `relations`, `files`, `changes`. It changes nothing, and it cannot read `tokens`, `sessions`, `sign_in_codes`, `github_connections`, or `users`, which has the email addresses.

The role limits SQL, and not the person who runs the command: whoever can run `scripts/production` can also log in to the database as its owner. `psql` runs a line that starts with a backslash as a command of its own, so never pass on SQL that comes from an issue or a comment.

## `telemetry.requests`

Each request to `/api/` has a row, refused ones too. `/health`, `/ready`, and the files of the web app have none. A request whose client hung up before the answer has none either.

| Column | What it holds |
| --- | --- |
| `id` | `X-Request-Id` of the answer, `requestId` of a problem, `request_id` in the log, and `changes.request_id` of each change that the request made |
| `started_at` | When the request came |
| `build` | Commit of the server that answered, or `dev` |
| `method` | HTTP method |
| `http_route` | Route such as `/api/v1/issues/{issue}`; `null` for a path that the API does not have |
| `operation_id` | `operationId` in `docs/openapi.json`, such as `updateIssue`; also `syncRows`, `syncStream`, and `recordTelemetry`, which only the browser calls |
| `path`, `query` | As sent, each up to 500 characters |
| `status_code` | HTTP status |
| `duration_ms` | Until the answer was ready; for a stream, until its first byte. `getChanges` with `wait=` waits on purpose |
| `response_bytes` | Size of the body before compression; `null` for a stream |
| `seq` | `Topos-Seq` of the answer. After a write, that of its last change |
| `replayed` | The answer is that of an earlier request with the same `Idempotency-Key` |
| `problem_type` | `type` of the problem, such as `/problems/validation-failed` |
| `problem_fields` | `field` of each violation, up to 50 |
| `problem_detail` | `detail` of the problem, up to 500 characters |
| `workspace_id`, `user_id` | Who asked; `null` when nobody was recognized. `/account` and sign-in have a user and no workspace |
| `credential_id` | ID of the token or of the browser session |
| `credential_kind` | `session`, `person`, `agent`, `read_only`, or `github` |
| `client_name` | Name of the token, `web`, or `github` |
| `client_surface` | `cli`, `mcp`, or `web`, from `Topos-Client-Surface`; `null` for other programs |
| `client_command` | `issue.claim` or `tool:topos_claim_issue`, from `Topos-Client-Command` |
| `client_address` | `X-Real-IP` from Caddy ([Client IP](architecture.md#operating)) |
| `user_agent` | Up to 300 characters |
| `client_session` | `Topos-Client-Session`: `pi:ID`, `claude:ID`, `codex:ID`, `antigravity:ID`, or `paseo:ID` names the session of an agent, whose transcript has the same ID; `page:ID` names one load of the web app |

`client_surface`, `client_command`, `client_session`, and `user_agent` are what the client says of itself. They find a transcript, and prove nothing.

## `telemetry.events`

The browser sends what people do in batches to `POST /api/v1/telemetry`, which is private to it. An event says itself who and where, so it means something without the row of its request.

| Column | What it holds |
| --- | --- |
| `request_id`, `ordinal` | The request that brought it, and its place there, from 0 |
| `workspace_id`, `user_id`, `client_session` | As in `telemetry.requests` |
| `occurred_at` | By the clock of the browser. A time after `received_at` becomes `received_at`, and one over 90 days before it becomes 90 days before it |
| `received_at` | By the clock of the server |
| `event_name` | One of the names below |
| `properties` | JSON object. A property without a value is absent |

| `event_name` | When | `properties` |
| --- | --- | --- |
| `page` | A screen opens | `screen`, `layout`, `filter`, `sort`, `groupBy`, `view` |
| `command` | A command runs | `command`, `trigger` (`key`, `button`, `palette`), `acted` |
| `chooser` | The palette or a picker closes | `chooser`, `query`, `shown`, `picked` (place from 0; absent when nothing was picked) |
| `new_issue` | The form of a new issue closes | `outcome` (`created`, `abandoned`, `discarded`), `similarShown`, `similarOpened`, `durationMs` |
| `similar` | Somebody uses a similar issue | `shown`, `action` (`open`, `related`, `duplicate`, `merge`) |
| `autosave` | A text could not be saved | `outcome` (`conflict`, `refused`, `offline`), `resolution` (`replaced`, `discarded`) |
| `link` | The connection of the page changes | `state` (`loaded`, `offline`, `recovered`, `outdated`), `durationMs`, `issues` |
| `fault` | The page crashed | `message`, `location` |

`ClientEventKind` in `crates/api/src/telemetry.rs` defines the events.

## What is kept, and for how long

- Rows stay for 90 days. `telemetry.prune()` deletes older ones each hour. `changes.request_id` stays with its change for good.
- The nightly backup has both tables.
- Kept: paths and queries, so what people search for and how they filter, words typed in the palette and the pickers, addresses, and the names of tokens. `DELETE /invitations/{email}` has an email address in its path.
- Never kept: bodies, credentials, sign-in codes, and `current` of a problem, which can be the whole text of an issue. A `detail` can name a value that was wrong.
- The server can insert these rows, and cannot read, change, or delete one. So no fault of it shows them to a workspace, and there is no endpoint for them.
- Telemetry is lost before a request is. A request never waits for its row. When 10,000 rows wait, the server drops new ones and logs `too much telemetry waited to be written` with their number. When the database refuses a batch, it logs and drops that batch.

The JSON log has a line for each request with the same names, without `path`, `query`, and `problem_detail`. It has lines for requests outside `/api/` too, but none for a `/health` or `/ready` that succeeds. `journalctl CONTAINER_NAME=topos-server-1` on the host has the lines of earlier releases as well.

## Ten questions

What do callers get wrong, and in how many sessions?

```sql
select problem_type, field, operation_id, count(*) as times,
       count(distinct client_session) as sessions, min(problem_detail) as example
from telemetry.requests
left join lateral unnest(problem_fields) as field on true
where status_code >= 400
group by 1, 2, 3
order by times desc
limit 30;
```

After a refusal, did the same session succeed within two minutes?

```sql
select r.operation_id, r.problem_type, count(*) as refused, count(later.id) as then_worked
from telemetry.requests r
left join lateral (
  select n.id from telemetry.requests n
  where n.client_session = r.client_session and n.operation_id = r.operation_id
    and n.started_at > r.started_at and n.started_at < r.started_at + interval '2 minutes'
    and n.status_code < 300
  limit 1) later on true
where r.status_code between 400 and 499
group by 1, 2
order by refused desc;
```

Who uses Topos, with what, and from where?

```sql
select m.username, r.credential_kind, r.client_name, r.client_surface, r.client_address,
       count(*) as requests, max(r.started_at) as last_seen
from telemetry.requests r
left join members m on m.workspace_id = r.workspace_id and m.id = r.user_id
group by 1, 2, 3, 4, 5
order by requests desc;
```

Which commands and tools do agents use, and how often are they refused?

```sql
select client_surface, client_command, count(*) as times,
       count(*) filter (where status_code >= 400) as refused,
       round(avg(response_bytes)) as mean_bytes
from telemetry.requests
where client_surface in ('cli', 'mcp')
group by 1, 2
order by times desc;
```

Which operations are slow?

```sql
select operation_id, count(*) as times,
       percentile_disc(0.5) within group (order by duration_ms) as p50_ms,
       percentile_disc(0.95) within group (order by duration_ms) as p95_ms,
       max(duration_ms) as max_ms
from telemetry.requests
where query is null or query !~ '(^|&)wait='
group by 1
order by p95_ms desc nulls last;
```

What did one session of an agent do? Read it beside the transcript.

```sql
select started_at, client_command, method, path, query, status_code, duration_ms, seq,
       problem_type, problem_detail
from telemetry.requests
where client_session = 'pi:SESSION'
order by started_at;
```

Which issues did each session change?

```sql
select r.client_session, r.client_command, t.key || '-' || i.number as issue, i.title,
       c.object, c.op, c.created_at
from telemetry.requests r
join changes c on c.workspace_id = r.workspace_id and c.request_id = r.id
join issues i on i.workspace_id = c.workspace_id and i.id = c.issue_id
join teams t on t.workspace_id = i.workspace_id and t.id = i.team_id
where r.client_session is not null
order by c.created_at desc
limit 100;
```

Which searches in the palette and the pickers led nowhere?

```sql
select properties ->> 'chooser' as chooser, properties ->> 'query' as query, count(*) as times
from telemetry.events
where event_name = 'chooser' and not properties ? 'picked' and properties ->> 'query' <> ''
group by 1, 2
order by times desc;
```

Which commands do people run, how, and which do nothing?

```sql
select properties ->> 'command' as command, properties ->> 'trigger' as trigger,
       count(*) as times,
       count(*) filter (where not (properties ->> 'acted')::boolean) as did_nothing
from telemetry.events
where event_name = 'command'
group by 1, 2
order by times desc;
```

How do drafts of new issues end, and do similar issues help?

```sql
select properties ->> 'outcome' as outcome, count(*) as drafts,
       round(avg((properties ->> 'similarShown')::int), 1) as mean_similar_shown,
       sum((properties ->> 'similarOpened')::int) as similar_opened,
       round(avg((properties ->> 'durationMs')::bigint) / 1000) as mean_seconds
from telemetry.events
where event_name = 'new_issue'
group by 1
order by drafts desc;
```
