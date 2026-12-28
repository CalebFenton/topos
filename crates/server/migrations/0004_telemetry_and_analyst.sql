-- Who asked for what and how it went (`telemetry.requests`), what people did in
-- the browser (`telemetry.events`), and a login that reads both beside the
-- issues. docs/telemetry.md is the contract of the names.
--
-- These rows are the operator's and of no workspace: some requests come before
-- a workspace is known. So they are in a schema of their own, where the server
-- can only insert. No fault of it shows one workspace the requests of another.
--
-- No server runs meanwhile: `scripts/production deploy` stops it first.
lock table workspaces in access exclusive mode;

create schema telemetry;
grant usage on schema telemetry to topos_app;

-- No foreign keys: a check of one would wait for the lock of a write on
-- `workspaces`, and a row outlives what it names.
create table telemetry.requests (
  id uuid primary key,                -- `X-Request-Id`, and `changes.request_id`
  started_at timestamptz not null,
  build text not null,
  method text not null,
  http_route text,                    -- `null` for a path that the API does not have
  operation_id text,
  path text not null,
  query text,
  status_code smallint not null,
  duration_ms integer not null,       -- to the first byte of a stream
  response_bytes bigint,              -- `null` for a stream
  seq bigint,                         -- `Topos-Seq`
  replayed boolean not null,          -- `Idempotency-Replayed`
  problem_type text,
  problem_fields text[],
  problem_detail text,
  workspace_id uuid,
  user_id uuid,
  credential_id uuid,
  credential_kind text constraint chk_requests_credential_kind
    check (credential_kind in ('session', 'person', 'agent', 'read_only', 'github')),
  client_name text,                   -- the name of the token, `web`, or `github`
  client_surface text constraint chk_requests_client_surface
    check (client_surface in ('cli', 'mcp', 'web')),
  client_command text,
  client_address inet,
  user_agent text,
  client_session text
);
create index idx_requests_started_at on telemetry.requests (started_at);
create index idx_requests_client_session on telemetry.requests (client_session)
  where client_session is not null;

-- An event says itself who and where: the row of the request that brought it is
-- dropped when too many wait to be written.
create table telemetry.events (
  request_id uuid not null,
  ordinal smallint not null,          -- the place in that request, from 0
  workspace_id uuid not null,
  user_id uuid,
  client_session text,
  occurred_at timestamptz not null,   -- by the clock of the browser
  received_at timestamptz not null,
  event_name text not null,
  properties jsonb not null,
  primary key (request_id, ordinal)
);
create index idx_events_occurred_at on telemetry.events (occurred_at);

grant insert on telemetry.requests, telemetry.events to topos_app;

-- `Store::prune` calls it. The server has no other way to delete a row here.
create function telemetry.prune() returns void
language sql security definer set search_path = telemetry, pg_temp
begin atomic
  delete from telemetry.requests where started_at < now() - interval '90 days';
  delete from telemetry.events where occurred_at < now() - interval '90 days';
end;
revoke execute on function telemetry.prune() from public;
grant execute on function telemetry.prune() to topos_app;

-- The analyst --------------------------------------------------------------

-- `scripts/production query` logs in as this role. It has no password, so only
-- the socket inside the container of the database takes it. A role is of the
-- whole server, and two databases can come here at once.
do $$
begin
  create role topos_analyst login;
exception when duplicate_object or unique_violation then null;
end
$$;

grant usage on schema telemetry, public to topos_analyst;
grant select on telemetry.requests, telemetry.events to topos_analyst;

-- It reads these tables of every workspace. No table with a secret or with an
-- email address is among them, and one that comes later is not either.
do $$
declare
  name text;
begin
  foreach name in array array[
    'workspaces', 'teams', 'statuses', 'labels', 'projects', 'milestones', 'cycles', 'views',
    'members', 'issues', 'comments', 'links', 'relations', 'files', 'changes']
  loop
    execute format('grant select on public.%I to topos_analyst', name);
    execute format(
      'create policy analyst_reads on public.%I for select to topos_analyst using (true)', name);
  end loop;
end
$$;
