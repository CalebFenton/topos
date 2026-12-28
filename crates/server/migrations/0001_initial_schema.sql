-- The schema of Topos. Read schema.generated.sql for what it is after every migration.
--
-- Every table of a workspace has one shape, and crates/server/tests/catalog.rs
-- fails for a table that breaks it:
--   * `workspace_id` defaults to the caller's workspace and starts the primary
--     key, and every reference to another such table includes it;
--   * `call enable_workspace_rls(…)` turns on tenancy;
--   * `call require_change_log(…)` refuses a changed row without a row in
--     `changes`, for every table whose rows a client holds. A table of parts
--     names the column with the id of the object that its changes are logged under.
--
-- Names: `idx_<table>_<columns>`, `uq_<table>_<columns>`, `chk_<table>_<rule>` and
-- `fk_<table>_<target>`, without the `workspace_id` that nearly all of them have,
-- and with the role at the end when one table refers to a target more than once.
--
-- Who wrote a row is `<role>_user_id`, `<role>_is_agent` and `<role>_client`: the
-- person, whether an agent of theirs did it, and the name of the token. They are
-- copied, so a deleted token leaves history as it was. The person is `null` for
-- Topos itself and for GitHub.
--
-- The server logs in as `topos_app`, which owns nothing and is bound by every
-- policy here. That role is created outside migrations (`mise run db`).
--
-- Some questions come before a workspace is known, or span all of them. The
-- functions that are `security definer` answer these. They run as the owner,
-- which no policy binds, and they are the only way out of a workspace: each
-- answers one question, and names the workspace of every row that it writes.

create extension vector;

grant select on _sqlx_migrations to topos_app;

-- An error when no workspace is set. Never "all rows".
create function current_workspace() returns uuid
language sql stable
return current_setting('topos.workspace_id')::uuid;

create procedure enable_workspace_rls(name regclass)
language plpgsql as $$
begin
  execute format('alter table %s enable row level security', name);
  execute format(
    'create policy workspace_isolation on %s using (workspace_id = (select current_workspace()))', name);
  execute format('grant select, insert, update, delete on %s to topos_app', name);
end
$$;

-- `unlogged` names the columns that no client holds, or that move together
-- with a change logged for another object. `id` names the column with the id
-- of the logged object: its own `id`, or for a part of an issue that has no
-- log rows of its own (a label on an issue), `issue_id`.
create procedure require_change_log(name regclass, unlogged text[] default '{}', id text default 'id')
language plpgsql as $$
begin
  execute format(
    'create constraint trigger require_change_row after insert or update or delete on %s
       deferrable initially deferred for each row execute function require_change_row(%s)',
    name, (select string_agg(quote_literal(c), ', ') from unnest(id || unlogged) c));
end
$$;

-- Runs at commit. The newest log row of a changed object is from this
-- transaction, or the write is refused. A part that moves is one of the object
-- that it leaves. Its arguments are those of `require_change_log`: the column with
-- the object's id, then the unlogged columns.
create function require_change_row() returns trigger
language plpgsql as $$
declare
  unlogged text[] := tg_argv[1:];
  now_row jsonb := to_jsonb(coalesce(new, old)) - unlogged;
  logged_id uuid := (to_jsonb(coalesce(old, new)) ->> tg_argv[0])::uuid;
  logged_by xid8;
begin
  if tg_op = 'UPDATE' and now_row = to_jsonb(old) - unlogged then
    return null;
  end if;
  select c.txid into logged_by from changes c
    where c.workspace_id = (now_row ->> 'workspace_id')::uuid and c.object_id = logged_id
    order by c.seq desc limit 1;
  if logged_by is distinct from pg_current_xact_id() then
    raise exception '% of %.% has no row in changes', lower(tg_op), tg_table_name, logged_id
      using hint = 'Record every changed row: WriteTx::record.';
  end if;
  return null;
end
$$;

-- Workspaces and people ---------------------------------------------------

create table workspaces (
  id uuid primary key,
  -- The page of a workspace is at its slug, so no slug is another path.
  slug text not null
    constraint uq_workspaces_slug unique
    constraint chk_workspaces_slug_format check (slug ~ '^[a-z0-9-]{3,48}$')
    constraint chk_workspaces_slug_reserved
      check (slug not in ('api', 'assets', 'healthz', 'readyz')),
  name text not null,
  -- The number of the newest change. It moves only under this row's lock.
  seq bigint not null default 0,
  -- The number of the newest change that was not to an issue or a part of one:
  -- to anything that `Names` of topos-api holds. The server keeps the last
  -- `Names` of a workspace under this number (`names::load`).
  names_seq bigint not null default 0,
  created_at timestamptz not null default now()
);
alter table workspaces enable row level security;
create policy workspace_isolation on workspaces using (id = (select current_workspace()));
grant select, update on workspaces to topos_app;

create table users (
  id uuid primary key,
  email text not null
    constraint uq_users_email unique
    constraint chk_users_email_lowercase check (email = lower(email)),
  created_at timestamptz not null default now()
);

-- `id` is the user's id: a person is the same row in no two workspaces.
create table members (
  workspace_id uuid not null default current_workspace()
    constraint fk_members_workspaces references workspaces on delete restrict,
  id uuid not null constraint fk_members_users references users,
  username text not null
    constraint chk_members_username
      check (length(username) <= 32 and lower(username) not in ('me', 'none')),
  name text not null,
  role text not null constraint chk_members_role check (role in ('admin', 'member')),
  created_at timestamptz not null default now(),
  removed_at timestamptz,
  -- The number of the newest change to what this member holds alone, such as
  -- favorites. Such a write takes a change number without a row in `changes`,
  -- and stamps it here (`WriteTx::record_own`). The stream of this member, and
  -- of nobody else, then sends the member's rows again.
  private_seq bigint not null default 0,
  -- Whether Topos mails the person what stays unread.
  email_notifications boolean not null default true,
  primary key (workspace_id, id)
);
call enable_workspace_rls('members');
call require_change_log('members', '{private_seq}');

alter table users enable row level security;
create policy workspace_isolation on users
  using (exists (select from members m where m.id = users.id));
grant select on users to topos_app;

-- Every username that a member has had. One never passes to another member.
create table usernames (
  workspace_id uuid not null default current_workspace()
    constraint fk_usernames_workspaces references workspaces on delete restrict,
  username text not null
    constraint chk_usernames_username
      check (username ~ '^[a-z0-9][a-z0-9._-]{0,31}$' and username not in ('me', 'none')),
  user_id uuid not null,
  primary key (workspace_id, username),
  constraint uq_usernames_user_id_username unique (workspace_id, user_id, username),
  constraint fk_usernames_members foreign key (workspace_id, user_id) references members
);
call enable_workspace_rls('usernames');

-- Checked at commit, because a member and the username need each other.
alter table members
  add constraint fk_members_usernames foreign key (workspace_id, id, username)
    references usernames (workspace_id, user_id, username) deferrable initially deferred;

-- It holds no secret: the invited person proves the mailbox by signing in.
create table invitations (
  workspace_id uuid not null default current_workspace()
    constraint fk_invitations_workspaces references workspaces on delete restrict,
  email text not null constraint chk_invitations_email_lowercase check (email = lower(email)),
  role text not null constraint chk_invitations_role check (role in ('admin', 'member')),
  invited_by_user_id uuid not null,
  created_at timestamptz not null,
  expires_at timestamptz not null,
  primary key (workspace_id, email),
  constraint fk_invitations_members foreign key (workspace_id, invited_by_user_id) references members
);
create index idx_invitations_email on invitations (email);
call enable_workspace_rls('invitations');

create table tokens (
  workspace_id uuid not null default current_workspace()
    constraint fk_tokens_workspaces references workspaces on delete restrict,
  id uuid not null,
  user_id uuid not null,
  name text not null,
  kind text not null constraint chk_tokens_kind check (kind in ('person', 'agent', 'read_only')),
  secret_hash bytea not null constraint uq_tokens_secret_hash unique,
  created_at timestamptz not null default now(),
  expires_at timestamptz,
  last_used_at timestamptz,
  primary key (workspace_id, id),
  constraint fk_tokens_members foreign key (workspace_id, user_id) references members
);
create unique index uq_tokens_user_id_name on tokens (workspace_id, user_id, lower(name));
call enable_workspace_rls('tokens');

-- A browser that a person signed in with. It ends after 30 days without use.
-- The server's login has no right on this table and the next one.
create table sessions (
  id uuid primary key,
  user_id uuid not null constraint fk_sessions_users references users,
  secret_hash bytea not null constraint uq_sessions_secret_hash unique,
  created_at timestamptz not null default now(),
  last_used_at timestamptz not null default now()
);
create index idx_sessions_user_id on sessions (user_id);
alter table sessions enable row level security;

-- An emailed code. It works for 10 minutes and for five tries.
create table sign_in_codes (
  id uuid primary key,
  email text not null,
  -- Empty for an address that nobody invited: no mail goes out, no code is right.
  code_hash bytea,
  attempts integer not null default 0 constraint chk_sign_in_codes_attempts check (attempts <= 5),
  created_at timestamptz not null default now()
);
create index idx_sign_in_codes_email on sign_in_codes (email);
alter table sign_in_codes enable row level security;

-- Who is calling, and signing in ------------------------------------------

-- The holder of a token's secret.
create function authenticate_token(secret_hash bytea) returns table (
  token_id uuid, token_name text, token_kind text, expires_at timestamptz,
  user_id uuid, role text, active boolean, workspace_id uuid, workspace_slug text)
language sql volatile security definer set search_path = public, pg_temp
begin atomic
  update tokens t set last_used_at = now()
  where t.secret_hash = authenticate_token.secret_hash
    and (t.last_used_at is null or t.last_used_at < now() - interval '1 minute');
  select t.id, t.name, t.kind, t.expires_at, t.user_id, m.role, m.removed_at is null, w.id, w.slug
  from tokens t
  join workspaces w on w.id = t.workspace_id
  join members m on m.workspace_id = t.workspace_id and m.id = t.user_id
  where t.secret_hash = authenticate_token.secret_hash;
end;

-- The holder of a session's secret, and the workspace with that slug if the
-- person is in it.
create function authenticate_session(secret_hash bytea, slug text) returns table (
  session_id uuid, user_id uuid, email text, workspace_id uuid, workspace_slug text, role text)
language sql volatile security definer set search_path = public, pg_temp
begin atomic
  update sessions s set last_used_at = now()
  where s.secret_hash = authenticate_session.secret_hash
    and s.last_used_at between now() - interval '30 days' and now() - interval '1 minute';
  select s.id, s.user_id, u.email, w.id, w.slug, m.role
  from sessions s
  join users u on u.id = s.user_id
  left join (members m join workspaces w on w.id = m.workspace_id)
    on m.id = s.user_id and m.removed_at is null and w.slug = lower(authenticate_session.slug)
  where s.secret_hash = authenticate_session.secret_hash
    and s.last_used_at > now() - interval '30 days';
end;

-- The workspaces that a person is in, and those that invite them: these have
-- `expires_at`.
create function list_user_workspaces(person uuid) returns table (
  workspace_id uuid, slug text, name text, role text, invited_by text, expires_at timestamptz)
language sql stable security definer set search_path = public, pg_temp
begin atomic
  select w.id, w.slug, w.name, m.role, null::text, null::timestamptz
  from members m join workspaces w on w.id = m.workspace_id
  where m.id = person and m.removed_at is null
  union all
  select w.id, w.slug, w.name, i.role, b.name, i.expires_at
  from users u
  join invitations i on i.email = u.email and i.expires_at > now()
  join workspaces w on w.id = i.workspace_id
  join members b on b.workspace_id = i.workspace_id and b.id = i.invited_by_user_id
  where u.id = person
  order by 3, 1;
end;

-- Keeps a new code. `invited` says whether to mail it: the address belongs to a
-- member or has an invitation. The fifth code for one address in 10 minutes is
-- not kept, and `retry_after` has the seconds until the next one is.
create function request_code(new_id uuid, address text, new_hash bytea) returns table (
  retry_after integer, invited boolean)
language plpgsql security definer set search_path = public, pg_temp as $$
begin
  perform pg_advisory_xact_lock(hashtextextended(address, 0));
  delete from sign_in_codes where created_at < now() - interval '10 minutes';
  select ceil(extract(epoch from min(c.created_at) + interval '10 minutes' - now()))
    into retry_after
    from sign_in_codes c where c.email = address having count(*) >= 4;
  invited :=
    exists (select from users u join members m on m.id = u.id
            where u.email = address and m.removed_at is null)
    or exists (select from invitations i where i.email = address and i.expires_at > now());
  if retry_after is null then
    insert into sign_in_codes (id, email, code_hash)
    values (new_id, address, case when invited then new_hash end);
  end if;
  return next;
end
$$;

-- Counts the try first, then compares. The right code makes the user, if the
-- address is new, and the session.
create function sign_in(
  code_id uuid, tried_hash bytea, new_user uuid, new_session uuid, new_secret bytea)
returns boolean
language plpgsql security definer set search_path = public, pg_temp as $$
declare
  code sign_in_codes;
begin
  update sign_in_codes c set attempts = c.attempts + 1
    where c.id = code_id and c.attempts < 5 and c.created_at > now() - interval '10 minutes'
    returning c.* into code;
  if code.code_hash is distinct from tried_hash or tried_hash is null then
    return false;
  end if;
  delete from sign_in_codes c where c.email = code.email;
  delete from sessions s where s.last_used_at < now() - interval '30 days';
  insert into users (id, email) values (new_user, code.email) on conflict (email) do nothing;
  insert into sessions (id, user_id, secret_hash)
    select new_session, u.id, new_secret from users u where u.email = code.email;
  return true;
end
$$;

-- Ends one session, or with `everywhere` each one of the same person.
create function sign_out(session uuid, everywhere boolean) returns void
language sql volatile security definer set search_path = public, pg_temp
begin atomic
  delete from sessions s using sessions this
  where this.id = session and (s.id = this.id or (everywhere and s.user_id = this.user_id));
end;

-- For scheduled work, which then reads and writes in one workspace at a time.
-- It returns no workspace's data.
create function list_workspaces() returns table (id uuid, slug text)
language sql stable security definer set search_path = public, pg_temp
begin atomic
  select w.id, w.slug from workspaces w order by w.id;
end;

-- The write path ----------------------------------------------------------

-- Written once by the end of a write, then never changed, but for the end of an
-- issue, which empties `changed`. It is a feed for clients: no statement reads a
-- fact of an object out of `changed`.
create table changes (
  workspace_id uuid not null default current_workspace()
    constraint fk_changes_workspaces references workspaces on delete restrict,
  seq bigint not null,
  created_at timestamptz not null,
  actor_user_id uuid,
  actor_is_agent boolean not null,
  actor_client text not null,
  -- The request that made the write, as `X-Request-Id` and the log of the server
  -- name it. `null` for the work that Topos does by itself.
  request_id uuid,
  object text not null,
  -- These name objects that the log outlives, so they are not references.
  object_id uuid not null,
  team_id uuid,
  -- Of an issue that left a team: that is a change of both teams.
  previous_team_id uuid,
  issue_id uuid,
  handle text,
  op text not null,
  changed json not null,
  txid xid8 not null default pg_current_xact_id(),
  primary key (workspace_id, seq),
  constraint fk_changes_members foreign key (workspace_id, actor_user_id) references members
);
create index idx_changes_object_id_seq on changes (workspace_id, object_id, seq);
create index idx_changes_issue_id_seq on changes (workspace_id, issue_id, seq)
  where issue_id is not null;
call enable_workspace_rls('changes');

-- Answers kept for 24 hours, so a repeated request gets the first one again.
create table idempotency_keys (
  workspace_id uuid not null default current_workspace()
    constraint fk_idempotency_keys_workspaces references workspaces on delete restrict,
  -- The token. Not a reference: a key may outlive it.
  credential_id uuid not null,
  key text not null,
  request_hash bytea not null,
  status smallint not null,
  body bytea not null,
  seq bigint not null,
  created_at timestamptz not null,
  primary key (workspace_id, credential_id, key)
);
create index idx_idempotency_keys_created_at on idempotency_keys (workspace_id, created_at);
call enable_workspace_rls('idempotency_keys');

-- Teams -------------------------------------------------------------------

create table teams (
  workspace_id uuid not null default current_workspace()
    constraint fk_teams_workspaces references workspaces on delete restrict,
  id uuid not null,
  key text not null,
  name text not null,
  default_status_id uuid not null,
  last_issue_number integer not null default 0,
  -- `ScheduleColumn` of store/cycle.rs, or null for a team without cycles.
  cycles jsonb,
  primary key (workspace_id, id)
);
call enable_workspace_rls('teams');
call require_change_log('teams', '{last_issue_number}');

-- Every key that a team has had. A key never passes to another team.
create table team_keys (
  workspace_id uuid not null default current_workspace()
    constraint fk_team_keys_workspaces references workspaces on delete restrict,
  key text not null constraint chk_team_keys_key check (key ~ '^[A-Z][A-Z0-9]{0,9}$'),
  team_id uuid not null,
  primary key (workspace_id, key),
  constraint uq_team_keys_team_id_key unique (workspace_id, team_id, key),
  constraint fk_team_keys_teams foreign key (workspace_id, team_id) references teams
);
call enable_workspace_rls('team_keys');

create table statuses (
  workspace_id uuid not null default current_workspace()
    constraint fk_statuses_workspaces references workspaces on delete restrict,
  id uuid not null,
  team_id uuid not null,
  name text not null constraint chk_statuses_name check (lower(name) not in ('me', 'none')),
  category text not null constraint chk_statuses_category
    check (category in ('backlog', 'unstarted', 'started', 'completed', 'canceled')),
  position integer not null,
  color text not null,
  -- Work in it waits for a person.
  review boolean not null default false,
  primary key (workspace_id, id),
  constraint uq_statuses_team_id_id unique (workspace_id, team_id, id),
  constraint fk_statuses_teams foreign key (workspace_id, team_id) references teams
);
create unique index uq_statuses_team_id_name on statuses (workspace_id, team_id, lower(name));
call enable_workspace_rls('statuses');
call require_change_log('statuses');

-- A team's key is one of its own, and so is its default status. Checked at
-- commit, because the team is written before either.
alter table teams
  add constraint fk_teams_team_keys foreign key (workspace_id, id, key)
    references team_keys (workspace_id, team_id, key) deferrable initially deferred,
  add constraint fk_teams_statuses foreign key (workspace_id, id, default_status_id)
    references statuses (workspace_id, team_id, id) deferrable initially deferred;

-- The server makes, starts and closes them by the team's schedule.
create table cycles (
  workspace_id uuid not null default current_workspace()
    constraint fk_cycles_workspaces references workspaces on delete restrict,
  id uuid not null,
  team_id uuid not null,
  number integer not null constraint chk_cycles_number check (number > 0),
  state text not null constraint chk_cycles_state
    check (state in ('upcoming', 'active', 'completed')),
  starts_on date not null,
  ends_on date not null constraint chk_cycles_ends_on check (ends_on >= starts_on),
  -- `ProgressColumn` of store/cycle.rs, from when the cycle closed.
  progress jsonb constraint chk_cycles_progress
    check ((progress is null) = (state <> 'completed')),
  primary key (workspace_id, id),
  constraint uq_cycles_team_id_id unique (workspace_id, team_id, id),
  constraint uq_cycles_team_id_number unique (workspace_id, team_id, number),
  constraint fk_cycles_teams foreign key (workspace_id, team_id) references teams
);
create unique index uq_cycles_team_id_active on cycles (workspace_id, team_id) where state = 'active';
call enable_workspace_rls('cycles');
call require_change_log('cycles');

-- Labels, projects and milestones -----------------------------------------

create table labels (
  workspace_id uuid not null default current_workspace()
    constraint fk_labels_workspaces references workspaces on delete restrict,
  id uuid not null,
  name text not null constraint chk_labels_name check (lower(name) not in ('me', 'none')),
  color text not null,
  primary key (workspace_id, id)
);
create unique index uq_labels_name on labels (workspace_id, lower(name));
call enable_workspace_rls('labels');
call require_change_log('labels');

create table projects (
  workspace_id uuid not null default current_workspace()
    constraint fk_projects_workspaces references workspaces on delete restrict,
  id uuid not null,
  name text not null constraint chk_projects_name check (lower(name) not in ('me', 'none')),
  -- `names::load` leaves it out: it can be long, and every write reads `Names`.
  description text constraint chk_projects_description check (description <> ''),
  description_version integer not null,
  status text not null constraint chk_projects_status
    check (status in ('backlog', 'planned', 'started', 'paused', 'completed', 'canceled')),
  lead_id uuid,
  start_date date,
  target_date date constraint chk_projects_target_date check (target_date >= start_date),
  created_by_user_id uuid,
  created_by_is_agent boolean not null,
  created_by_client text not null,
  created_at timestamptz not null,
  updated_at timestamptz not null,
  primary key (workspace_id, id),
  constraint fk_projects_members_lead foreign key (workspace_id, lead_id) references members,
  constraint fk_projects_members_created_by
    foreign key (workspace_id, created_by_user_id) references members
);
create unique index uq_projects_name on projects (workspace_id, lower(name));
call enable_workspace_rls('projects');
call require_change_log('projects', '{updated_at}');

create table project_teams (
  workspace_id uuid not null default current_workspace()
    constraint fk_project_teams_workspaces references workspaces on delete restrict,
  project_id uuid not null,
  team_id uuid not null,
  primary key (workspace_id, project_id, team_id),
  constraint fk_project_teams_projects
    foreign key (workspace_id, project_id) references projects on delete cascade,
  constraint fk_project_teams_teams foreign key (workspace_id, team_id) references teams
);
call enable_workspace_rls('project_teams');
call require_change_log('project_teams', id => 'project_id');

create table milestones (
  workspace_id uuid not null default current_workspace()
    constraint fk_milestones_workspaces references workspaces on delete restrict,
  id uuid not null,
  project_id uuid not null,
  name text not null constraint chk_milestones_name check (lower(name) not in ('me', 'none')),
  target_date date,
  position integer not null,
  primary key (workspace_id, id),
  constraint uq_milestones_project_id_id unique (workspace_id, project_id, id),
  constraint fk_milestones_projects
    foreign key (workspace_id, project_id) references projects on delete cascade
);
create unique index uq_milestones_project_id_name on milestones (workspace_id, project_id, lower(name));
call enable_workspace_rls('milestones');
call require_change_log('milestones');

-- Issues ------------------------------------------------------------------

-- The store reads and writes a row of this table whole, as `IssueRow` of
-- topos-api: its fields are these columns by name, but `workspace_id`.
create table issues (
  workspace_id uuid not null default current_workspace()
    constraint fk_issues_workspaces references workspaces on delete restrict,
  id uuid not null,
  team_id uuid not null,
  number integer not null,
  title text not null constraint chk_issues_title_length check (length(title) between 1 and 255),
  description text constraint chk_issues_description check (description <> ''),
  description_version integer not null default 1,
  status_id uuid not null,
  priority text not null constraint chk_issues_priority
    check (priority in ('urgent', 'high', 'medium', 'low', 'none')),
  assignee_id uuid,
  parent_id uuid constraint chk_issues_parent_id check (parent_id <> id),
  due_date date,
  created_by_user_id uuid,
  created_by_is_agent boolean not null,
  created_by_client text not null,
  created_at timestamptz not null,
  updated_at timestamptz not null,
  started_at timestamptz,
  completed_at timestamptz,
  canceled_at timestamptz,
  estimate integer constraint chk_issues_estimate check (estimate between 0 and 1000),
  trashed_at timestamptz,
  -- The place in the one manual order of the workspace, lowest first. The
  -- numbers lie far apart, so that a moved issue fits between two others
  -- (`rank.rs` in topos-api gives them). The identity serves a script that
  -- writes issues straight into the table.
  rank bigint not null generated by default as identity (increment by 4294967296),
  project_id uuid,
  milestone_id uuid constraint chk_issues_milestone_id
    check (milestone_id is null or project_id is not null),
  cycle_id uuid,
  -- The last time that a person said "I read this": who, when, and which version
  -- of the description. Three columns of the row, as `ReadMark` of topos-api.
  read_version integer,
  read_by_user_id uuid,
  read_at timestamptz constraint chk_issues_read_mark
    check (num_nonnulls(read_version, read_by_user_id, read_at) in (0, 3)),
  -- The mark counts for the title and the description as they were. A change of
  -- either ends that, and leaves who read what (`IssuePatch::apply`).
  read_current boolean not null default false constraint chk_issues_read_current
    check (not read_current or read_by_user_id is not null),
  primary key (workspace_id, id),
  constraint uq_issues_team_id_number unique (workspace_id, team_id, number),
  constraint fk_issues_teams foreign key (workspace_id, team_id) references teams,
  -- A status of another team is impossible.
  constraint fk_issues_statuses foreign key (workspace_id, team_id, status_id)
    references statuses (workspace_id, team_id, id),
  -- The team of an issue is one of its project's.
  constraint fk_issues_project_teams foreign key (workspace_id, project_id, team_id)
    references project_teams (workspace_id, project_id, team_id),
  -- The milestone is one of the issue's project, and the cycle one of its team.
  constraint fk_issues_milestones foreign key (workspace_id, project_id, milestone_id)
    references milestones (workspace_id, project_id, id),
  constraint fk_issues_cycles foreign key (workspace_id, team_id, cycle_id)
    references cycles (workspace_id, team_id, id),
  constraint fk_issues_members_assignee foreign key (workspace_id, assignee_id) references members,
  constraint fk_issues_members_created_by
    foreign key (workspace_id, created_by_user_id) references members,
  constraint fk_issues_members_read_by
    foreign key (workspace_id, read_by_user_id) references members,
  constraint fk_issues_issues foreign key (workspace_id, parent_id) references issues
);
create index idx_issues_team_id_status_id on issues (workspace_id, team_id, status_id);
create index idx_issues_assignee_id on issues (workspace_id, assignee_id);
create index idx_issues_parent_id on issues (workspace_id, parent_id) where parent_id is not null;
create index idx_issues_updated_at_id on issues (workspace_id, updated_at, id);
create index idx_issues_created_at_id on issues (workspace_id, created_at, id);
create index idx_issues_rank_id on issues (workspace_id, rank, id);
create index idx_issues_trashed_at on issues (workspace_id, trashed_at) where trashed_at is not null;
create index idx_issues_project_id_team_id on issues (workspace_id, project_id, team_id)
  where project_id is not null;
create index idx_issues_milestone_id_project_id on issues (workspace_id, milestone_id, project_id)
  where milestone_id is not null;
create index idx_issues_cycle_id_team_id on issues (workspace_id, cycle_id, team_id)
  where cycle_id is not null;
call enable_workspace_rls('issues');
call require_change_log('issues', '{updated_at}');

-- Every number that a team has given, with the issue it names now. A number
-- outlives its issue and is never given again.
create table issue_numbers (
  workspace_id uuid not null default current_workspace()
    constraint fk_issue_numbers_workspaces references workspaces on delete restrict,
  team_id uuid not null,
  number integer not null,
  issue_id uuid,
  -- A merge moves the numbers of the issue that goes to the one that stays, and
  -- this is the issue that had one: so a key of it leads to its own texts. That
  -- issue is gone, so this is not a reference.
  merged_from uuid,
  -- The number that `merged_from` had last. Of all its keys, this one is shown.
  is_last_key boolean not null default false constraint chk_issue_numbers_is_last_key
    check (not is_last_key or merged_from is not null),
  primary key (workspace_id, team_id, number),
  constraint fk_issue_numbers_teams foreign key (workspace_id, team_id) references teams,
  -- Checked at commit: an issue gets its number before it is written.
  constraint fk_issue_numbers_issues foreign key (workspace_id, issue_id)
    references issues on delete set null (issue_id) deferrable initially deferred
);
create index idx_issue_numbers_issue_id on issue_numbers (workspace_id, issue_id);
create unique index uq_issue_numbers_merged_from on issue_numbers (workspace_id, merged_from)
  where is_last_key;
call enable_workspace_rls('issue_numbers');

-- An issue has a number that its team has given. Checked at commit, because each
-- of the two rows needs the other.
alter table issues
  add constraint fk_issues_issue_numbers foreign key (workspace_id, team_id, number)
    references issue_numbers (workspace_id, team_id, number) deferrable initially deferred;

-- Every text that the description of an issue or of a project has had, with who
-- wrote it and when: from the first to the present one, which the row of the issue
-- or the project holds too. Without the blank ones, and without the steps of one
-- edit in the browser (`description::write`).
create table description_versions (
  workspace_id uuid not null default current_workspace()
    constraint fk_description_versions_workspaces references workspaces on delete restrict,
  -- The issue or the project that holds the text now.
  issue_id uuid,
  project_id uuid,
  -- The issue that a merged text was written for. That issue is gone, so this is
  -- not a reference.
  merged_from uuid,
  -- What the text was written for: its versions count from 1.
  object_id uuid not null
    generated always as (coalesce(merged_from, issue_id, project_id)) stored,
  version integer not null,
  description text not null constraint chk_description_versions_description
    check (description <> ''),
  created_by_user_id uuid,
  created_by_is_agent boolean not null,
  created_by_client text not null,
  created_at timestamptz not null,
  primary key (workspace_id, object_id, version),
  constraint chk_description_versions_owner check (num_nonnulls(issue_id, project_id) = 1),
  constraint fk_description_versions_issues
    foreign key (workspace_id, issue_id) references issues on delete cascade,
  constraint fk_description_versions_projects
    foreign key (workspace_id, project_id) references projects on delete cascade,
  constraint fk_description_versions_members
    foreign key (workspace_id, created_by_user_id) references members
);
create index idx_description_versions_issue_id on description_versions (workspace_id, issue_id)
  where issue_id is not null;
create index idx_description_versions_project_id on description_versions (workspace_id, project_id)
  where project_id is not null;
call enable_workspace_rls('description_versions');
-- A text is written with a log row of its `object_id`, moves with the merge that is
-- logged for the issue that goes, and ends with a log row of the issue or the
-- project that held it last.
create constraint trigger require_change_row after insert or update on description_versions
  deferrable initially deferred for each row
  execute function require_change_row('object_id', 'issue_id', 'merged_from');
create constraint trigger require_change_row_of_move
  after update of issue_id, merged_from on description_versions
  deferrable initially deferred for each row
  when ((old.issue_id, old.merged_from) is distinct from (new.issue_id, new.merged_from))
  execute function require_change_row('issue_id');
create constraint trigger require_change_row_of_issue after delete on description_versions
  deferrable initially deferred for each row when (old.issue_id is not null)
  execute function require_change_row('issue_id');
create constraint trigger require_change_row_of_project after delete on description_versions
  deferrable initially deferred for each row when (old.project_id is not null)
  execute function require_change_row('project_id');

-- The parts of an issue ---------------------------------------------------

-- A label on an issue and a relation are fields of the issue: a change to one
-- is logged as a change of the issue, and of both issues for a relation. A
-- link and a comment are objects with log rows of their own.

create table issue_labels (
  workspace_id uuid not null default current_workspace()
    constraint fk_issue_labels_workspaces references workspaces on delete restrict,
  issue_id uuid not null,
  label_id uuid not null,
  primary key (workspace_id, issue_id, label_id),
  constraint fk_issue_labels_issues
    foreign key (workspace_id, issue_id) references issues on delete cascade,
  constraint fk_issue_labels_labels
    foreign key (workspace_id, label_id) references labels on delete cascade
);
create index idx_issue_labels_label_id on issue_labels (workspace_id, label_id);
call enable_workspace_rls('issue_labels');
call require_change_log('issue_labels', id => 'issue_id');

-- `issue_id` blocks, or is a duplicate of, `other_id`. Two related issues are
-- one row, with the smaller id first.
create table relations (
  workspace_id uuid not null default current_workspace()
    constraint fk_relations_workspaces references workspaces on delete restrict,
  kind text not null constraint chk_relations_kind
    check (kind in ('blocks', 'duplicate_of', 'related')),
  issue_id uuid not null,
  other_id uuid not null,
  primary key (workspace_id, issue_id, kind, other_id),
  constraint chk_relations_two_issues check (issue_id <> other_id),
  constraint chk_relations_related_order check (kind <> 'related' or issue_id < other_id),
  constraint fk_relations_issues
    foreign key (workspace_id, issue_id) references issues on delete cascade,
  constraint fk_relations_issues_other
    foreign key (workspace_id, other_id) references issues on delete cascade
);
create index idx_relations_other_id on relations (workspace_id, other_id);
create unique index uq_relations_issue_id_duplicate_of on relations (workspace_id, issue_id)
  where kind = 'duplicate_of';
call enable_workspace_rls('relations');
call require_change_log('relations', id => 'issue_id');
-- The other issue shows the relation too, so it needs its log row as well.
create constraint trigger require_change_row_of_other after insert or update or delete on relations
  deferrable initially deferred for each row execute function require_change_row('other_id');

create table links (
  workspace_id uuid not null default current_workspace()
    constraint fk_links_workspaces references workspaces on delete restrict,
  id uuid not null,
  issue_id uuid not null,
  -- As `LinkUrl` of topos-api normalizes it. An index entry has a size limit.
  url text not null constraint chk_links_url_length check (octet_length(url) <= 2000),
  -- The host of `url`, for the filter `link:github.com`.
  site text not null,
  title text constraint chk_links_title_length check (length(title) between 1 and 255),
  -- Made because a pull request named the issue. It goes when the pull request
  -- names the issue no more, and a link that somebody added stays.
  from_github boolean not null default false,
  created_by_user_id uuid,
  created_by_is_agent boolean not null,
  created_by_client text not null,
  created_at timestamptz not null,
  primary key (workspace_id, id),
  constraint uq_links_issue_id_url unique (workspace_id, issue_id, url),
  constraint fk_links_issues foreign key (workspace_id, issue_id) references issues on delete cascade,
  constraint fk_links_members foreign key (workspace_id, created_by_user_id) references members
);
create index idx_links_url on links (workspace_id, url);
call enable_workspace_rls('links');
call require_change_log('links');

create table comments (
  workspace_id uuid not null default current_workspace()
    constraint fk_comments_workspaces references workspaces on delete restrict,
  id uuid not null,
  issue_id uuid not null,
  body text not null constraint chk_comments_body check (body <> ''),
  -- From 1; one more with each edit of the text, which replaces it.
  version integer not null default 1,
  created_by_user_id uuid,
  created_by_is_agent boolean not null,
  created_by_client text not null,
  created_at timestamptz not null,
  -- Who wrote the present text, when that was an edit.
  edited_by_user_id uuid,
  edited_by_is_agent boolean,
  edited_by_client text,
  -- When the present text was written.
  updated_at timestamptz not null,
  trashed_at timestamptz,
  primary key (workspace_id, id),
  constraint chk_comments_edited_by check (
    num_nonnulls(edited_by_is_agent, edited_by_client) in (0, 2)
    and (edited_by_client is not null or edited_by_user_id is null)
    and (version > 1 or edited_by_client is null)),
  constraint fk_comments_issues
    foreign key (workspace_id, issue_id) references issues on delete cascade,
  constraint fk_comments_members_created_by
    foreign key (workspace_id, created_by_user_id) references members,
  constraint fk_comments_members_edited_by
    foreign key (workspace_id, edited_by_user_id) references members
);
create index idx_comments_issue_id_created_at_id on comments (workspace_id, issue_id, created_at, id);
create index idx_comments_trashed_at on comments (workspace_id, trashed_at)
  where trashed_at is not null;
call enable_workspace_rls('comments');
call require_change_log('comments');

-- The texts that a comment had before, with who wrote each and when. The present
-- one is in `comments` alone.
create table comment_versions (
  workspace_id uuid not null default current_workspace()
    constraint fk_comment_versions_workspaces references workspaces on delete restrict,
  comment_id uuid not null,
  version integer not null,
  body text not null constraint chk_comment_versions_body check (body <> ''),
  created_by_user_id uuid,
  created_by_is_agent boolean not null,
  created_by_client text not null,
  created_at timestamptz not null,
  primary key (workspace_id, comment_id, version),
  constraint fk_comment_versions_comments
    foreign key (workspace_id, comment_id) references comments on delete cascade,
  constraint fk_comment_versions_members
    foreign key (workspace_id, created_by_user_id) references members
);
call enable_workspace_rls('comment_versions');
call require_change_log('comment_versions', id => 'comment_id');

-- The members whom the present text of a comment names: they were told.
create table comment_mentions (
  workspace_id uuid not null default current_workspace()
    constraint fk_comment_mentions_workspaces references workspaces on delete restrict,
  comment_id uuid not null,
  user_id uuid not null,
  primary key (workspace_id, comment_id, user_id),
  constraint fk_comment_mentions_comments
    foreign key (workspace_id, comment_id) references comments on delete cascade,
  constraint fk_comment_mentions_members foreign key (workspace_id, user_id) references members
);
create index idx_comment_mentions_user_id on comment_mentions (workspace_id, user_id);
call enable_workspace_rls('comment_mentions');
call require_change_log('comment_mentions', id => 'comment_id');

-- Who is told -------------------------------------------------------------

-- Who follows an issue beside its creator and its assignee: a person who was
-- mentioned, whose agent started it, or who asked for it; or with `follows`
-- false one who left.
create table subscriptions (
  workspace_id uuid not null default current_workspace()
    constraint fk_subscriptions_workspaces references workspaces on delete restrict,
  issue_id uuid not null,
  user_id uuid not null,
  follows boolean not null,
  primary key (workspace_id, issue_id, user_id),
  constraint fk_subscriptions_issues
    foreign key (workspace_id, issue_id) references issues on delete cascade,
  constraint fk_subscriptions_members foreign key (workspace_id, user_id) references members
);
call enable_workspace_rls('subscriptions');

-- The members who follow an issue. Who created it and who has it are read from
-- the issue, so an ordinary write of an issue writes no row in `subscriptions`.
-- It runs as the caller, whom the policies bind.
create function followers_of(issue uuid) returns table (user_id uuid)
language sql stable
begin atomic
  select m.id
  from issues i
  cross join lateral (
    select i.created_by_user_id as id union select i.assignee_id
    union select s.user_id from subscriptions s where s.issue_id = i.id and s.follows) f
  join members m on m.id = f.id and m.removed_at is null
  where i.id = followers_of.issue and not exists (
    select from subscriptions s
    where s.issue_id = i.id and s.user_id = f.id and not s.follows);
end;

-- What one person was told, for that person alone: `NotificationRow` of
-- topos-api. Not logged: the feed of its reader brings it (`WriteTx::record_own`).
create table notifications (
  workspace_id uuid not null default current_workspace()
    constraint fk_notifications_workspaces references workspaces on delete restrict,
  id uuid not null,
  user_id uuid not null,
  issue_id uuid not null,
  comment_id uuid,
  reason text not null constraint chk_notifications_reason check (reason in (
    'mentioned', 'assigned', 'review', 'changed', 'commented', 'closed', 'trashed', 'file_trashed')),
  -- Who did it.
  created_by_user_id uuid,
  created_by_is_agent boolean not null,
  created_by_client text not null,
  created_at timestamptz not null,
  read_at timestamptz,
  -- No mail is due any more: it went out, or the person read this first.
  mail_done boolean not null default false,
  -- When a server last took it to mail it. Another one waits before it tries.
  mail_tried_at timestamptz,
  primary key (workspace_id, id),
  constraint fk_notifications_members foreign key (workspace_id, user_id) references members,
  constraint fk_notifications_issues
    foreign key (workspace_id, issue_id) references issues on delete cascade,
  constraint fk_notifications_comments
    foreign key (workspace_id, comment_id) references comments on delete cascade,
  constraint fk_notifications_members_created_by
    foreign key (workspace_id, created_by_user_id) references members
);
create index idx_notifications_user_id_created_at on notifications (workspace_id, user_id, created_at);
create index idx_notifications_issue_id on notifications (workspace_id, issue_id);
create index idx_notifications_comment_id on notifications (workspace_id, comment_id)
  where comment_id is not null;
create index idx_notifications_created_at on notifications (workspace_id, created_at)
  where not mail_done;
call enable_workspace_rls('notifications');

-- Views and favorites -----------------------------------------------------

-- Everyone shares them.
create table views (
  workspace_id uuid not null default current_workspace()
    constraint fk_views_workspaces references workspaces on delete restrict,
  id uuid not null,
  name text not null constraint chk_views_name check (lower(name) not in ('me', 'none')),
  -- As it was written. The server reads it before it stores it.
  filter text not null,
  -- The names that the API gives them.
  sort text not null,
  group_by text not null constraint chk_views_group_by check (group_by in ('status', 'steps', 'none')),
  layout text not null constraint chk_views_layout check (layout in ('list', 'board')),
  primary key (workspace_id, id)
);
create unique index uq_views_name on views (workspace_id, lower(name));
call enable_workspace_rls('views');
call require_change_log('views');

-- Not logged: only its owner reads a favorite, with a request of its own. It
-- goes when what it names goes.
create table favorites (
  workspace_id uuid not null default current_workspace()
    constraint fk_favorites_workspaces references workspaces on delete restrict,
  user_id uuid not null,
  view_id uuid,
  project_id uuid,
  issue_id uuid,
  object_id uuid not null generated always as (coalesce(view_id, project_id, issue_id)) stored,
  created_at timestamptz not null default clock_timestamp(),
  primary key (workspace_id, user_id, object_id),
  constraint chk_favorites_object check (num_nonnulls(view_id, project_id, issue_id) = 1),
  constraint fk_favorites_members foreign key (workspace_id, user_id) references members,
  constraint fk_favorites_views foreign key (workspace_id, view_id) references views on delete cascade,
  constraint fk_favorites_projects
    foreign key (workspace_id, project_id) references projects on delete cascade,
  constraint fk_favorites_issues
    foreign key (workspace_id, issue_id) references issues on delete cascade
);
create index idx_favorites_view_id on favorites (workspace_id, view_id) where view_id is not null;
create index idx_favorites_project_id on favorites (workspace_id, project_id)
  where project_id is not null;
create index idx_favorites_issue_id on favorites (workspace_id, issue_id) where issue_id is not null;
call enable_workspace_rls('favorites');

-- Search: the words -------------------------------------------------------

-- The words of each issue and comment. These are made from the texts and no
-- client holds them, so they have no log rows. They are written with the text,
-- so a search finds it at once.

create table issue_words (
  workspace_id uuid not null default current_workspace()
    constraint fk_issue_words_workspaces references workspaces on delete restrict,
  issue_id uuid not null,
  -- The title has weight A and the description B.
  words tsvector not null,
  primary key (workspace_id, issue_id),
  constraint fk_issue_words_issues
    foreign key (workspace_id, issue_id) references issues on delete cascade
);
create index idx_issue_words_words on issue_words using gin (words);
call enable_workspace_rls('issue_words');

create table comment_words (
  workspace_id uuid not null default current_workspace()
    constraint fk_comment_words_workspaces references workspaces on delete restrict,
  comment_id uuid not null,
  -- The title of its issue has weight A, so a search for a word of each finds
  -- it. The comment has C.
  words tsvector not null,
  primary key (workspace_id, comment_id),
  constraint fk_comment_words_comments
    foreign key (workspace_id, comment_id) references comments on delete cascade
);
create index idx_comment_words_words on comment_words using gin (words);
call enable_workspace_rls('comment_words');

-- Postgres reads `crates/server/src/store/tx.rs` as one word. Without its ASCII
-- punctuation it is six, and a search for `tx.rs` finds it. One character
-- becomes one character, so a place in the result is a place in `body`.
create function without_punctuation(body text) returns text
language sql immutable
return translate(body, '!"#$%&''()*+,-./:;<=>?@[\]^_`{|}~', repeat(' ', 32));

-- `weight` is what a word of the body counts, beside one of the title.
create function words_of(title text, body text, weight "char") returns tsvector
language sql immutable
return setweight(to_tsvector('english', without_punctuation(title)), 'A')
  || setweight(to_tsvector('english', without_punctuation(body)), weight);

create function keep_issue_words() returns trigger
language plpgsql as $$
begin
  insert into issue_words (workspace_id, issue_id, words)
    values (new.workspace_id, new.id, words_of(new.title, coalesce(new.description, ''), 'B'))
    on conflict (workspace_id, issue_id) do update set words = excluded.words;
  if tg_op = 'UPDATE' and new.title <> old.title then
    update comment_words w set words = words_of(new.title, c.body, 'C') from comments c
      where c.workspace_id = new.workspace_id and c.issue_id = new.id
        and w.workspace_id = c.workspace_id and w.comment_id = c.id;
  end if;
  return null;
end
$$;
create trigger keep_words_of_new after insert on issues
  for each row execute function keep_issue_words();
create trigger keep_words_of_changed after update on issues for each row
  when ((old.title, old.description) is distinct from (new.title, new.description))
  execute function keep_issue_words();

create function keep_comment_words() returns trigger
language plpgsql as $$
begin
  insert into comment_words (workspace_id, comment_id, words)
    select new.workspace_id, new.id, words_of(i.title, new.body, 'C')
    from issues i where i.workspace_id = new.workspace_id and i.id = new.issue_id
    on conflict (workspace_id, comment_id) do update set words = excluded.words;
  return null;
end
$$;
-- `issue_id` too: a merge moves comments to an issue with another title.
create trigger keep_words after insert or update of body, issue_id on comments
  for each row execute function keep_comment_words();

-- The issues that hold every word in the title and one text: the description,
-- or the comment that holds them best, without the comments in the trash.
-- Postgres does not use an index on words under a row-level policy, because it
-- cannot know that the match itself leaks nothing. So this runs as the owner, and
-- names the workspace.
create function search_issue_text(query tsquery)
returns table (issue_id uuid, comment_id uuid, matched_in text, rank real)
language sql stable security definer set search_path = public, pg_temp
begin atomic
  select distinct on (found.issue_id) found.issue_id, found.comment_id, found.matched_in, found.rank
  from (
    select w.issue_id, null::uuid as comment_id,
           case when ts_filter(w.words, '{a}') @@ query then 'title' else 'description' end as matched_in,
           ts_rank(w.words, query, 1) as rank
    from issue_words w
    where w.words @@ query and w.workspace_id = (select current_workspace())
    union all
    select c.issue_id, c.id, 'comment', ts_rank(w.words, query, 1)
    from comment_words w
    join comments c on c.workspace_id = w.workspace_id and c.id = w.comment_id
    where w.words @@ query and w.workspace_id = (select current_workspace())
      and c.trashed_at is null
      -- What the title holds alone, it holds without the comment.
      and not ts_filter(w.words, '{a}') @@ query
  ) found
  order by found.issue_id, found.rank desc, found.comment_id nulls first;
end;

-- Search: the meaning -----------------------------------------------------

-- Search by meaning reads whole texts in passages of about 1,200 characters. A
-- vector takes a model, which no write may wait for: the server makes it a moment
-- later (crates/server/src/search.rs).
--
-- One row for each passage of a description or a comment, without its vector: a
-- search compares the bits of every passage of the workspace, and reads the
-- vectors of the nearest ones only.
create table passages (
  workspace_id uuid not null default current_workspace()
    constraint fk_passages_workspaces references workspaces on delete restrict,
  issue_id uuid not null,
  -- `null` for a passage of the description.
  comment_id uuid,
  -- The text that it is of.
  source_id uuid not null generated always as (coalesce(comment_id, issue_id)) stored,
  -- 0 is the head. Every text has one from the start, and the others come when
  -- the server has read the text.
  part integer not null default 0 constraint chk_passages_part check (part >= 0),
  -- Where it starts in the text, in characters from 0.
  start_offset integer not null default 0,
  -- Of the head: one more with each change of the text. Of another part: the
  -- version that it was cut from.
  version integer not null default 1,
  -- The version that the vectors of the whole text are made from. `null` when
  -- there is none yet, or when the model is not today's.
  embedded_version integer,
  model text,
  -- The signs of the vector.
  bits bit(384),
  -- The head speaks for the whole text. A column of its own, for its statistics:
  -- Postgres guesses that the comparison holds for nearly every row, and then reads
  -- every passage of the workspace to find one text without vectors.
  needs_embedding boolean not null
    generated always as (part = 0 and embedded_version is distinct from version) stored,
  primary key (workspace_id, source_id, part),
  constraint fk_passages_issues
    foreign key (workspace_id, issue_id) references issues on delete cascade,
  constraint fk_passages_comments
    foreign key (workspace_id, comment_id) references comments on delete cascade,
  constraint chk_passages_model_bits check ((model is null) = (bits is null)),
  constraint chk_passages_embedded_version check (embedded_version is null or model is not null)
);
create index idx_passages_needs_embedding on passages (workspace_id) where needs_embedding;
create index idx_passages_issue_id on passages (workspace_id, issue_id);
create index idx_passages_comment_id on passages (workspace_id, comment_id)
  where comment_id is not null;
call enable_workspace_rls('passages');

create table passage_vectors (
  workspace_id uuid not null default current_workspace()
    constraint fk_passage_vectors_workspaces references workspaces on delete restrict,
  source_id uuid not null,
  part integer not null,
  vector halfvec(384) not null,
  primary key (workspace_id, source_id, part),
  constraint fk_passage_vectors_passages
    foreign key (workspace_id, source_id, part) references passages on delete cascade
);
call enable_workspace_rls('passage_vectors');

create function keep_issue_passages() returns trigger
language plpgsql as $$
begin
  insert into passages (workspace_id, issue_id) values (new.workspace_id, new.id)
    on conflict (workspace_id, source_id, part) do update set version = passages.version + 1;
  -- Every passage of a comment starts with the title of its issue.
  if tg_op = 'UPDATE' and new.title <> old.title then
    update passages set version = version + 1
      where workspace_id = new.workspace_id and issue_id = new.id
        and comment_id is not null and part = 0;
  end if;
  return null;
end
$$;
create trigger keep_passages_of_new after insert on issues
  for each row execute function keep_issue_passages();
create trigger keep_passages_of_changed after update on issues for each row
  when ((old.title, old.description) is distinct from (new.title, new.description))
  execute function keep_issue_passages();

-- A comment in the trash has no passages. A merge moves a comment to an issue
-- with another title.
create function keep_comment_passages() returns trigger
language plpgsql as $$
begin
  if new.trashed_at is not null then
    delete from passages where workspace_id = new.workspace_id and source_id = new.id;
    return null;
  end if;
  if tg_op = 'UPDATE' and new.issue_id <> old.issue_id then
    update passages set issue_id = new.issue_id
      where workspace_id = new.workspace_id and source_id = new.id;
  end if;
  insert into passages (workspace_id, issue_id, comment_id)
    values (new.workspace_id, new.issue_id, new.id)
    on conflict (workspace_id, source_id, part) do update set version = passages.version + 1;
  return null;
end
$$;
create trigger keep_passages after insert or update of body, issue_id, trashed_at on comments
  for each row execute function keep_comment_passages();

-- The work of the model. It is Topos's own and spans workspaces, which the
-- server's login cannot see, so these run as the owner. They show ids only.
create function workspaces_needing_embeddings() returns table (id uuid, slug text)
language sql stable security definer set search_path = public, pg_temp
begin atomic
  select w.id, w.slug from workspaces w
  where exists (select from passages p where p.workspace_id = w.id and p.needs_embedding);
end;

create function invalidate_stale_model_embeddings(today text) returns void
language sql security definer set search_path = public, pg_temp
begin atomic
  update passages set embedded_version = null
  where part = 0 and model <> today and embedded_version is not null;
end;

-- Files -------------------------------------------------------------------

-- What a person or an agent uploaded. The bytes are on the disk of the server,
-- under the id of the workspace and of the file, and never here.
--
-- A file belongs to the texts that name it, as `/files/<id>`. Triggers note
-- who names it, as they note the words of a text for the search, so no write
-- can forget to. A note stays while the object does: a description keeps its
-- earlier texts, and an edit can come back. With the last object that named
-- it, the file goes. A file that nothing has named goes after a while
-- (`file::purge`), and the server erases bytes that have no row.

-- A client reads the files of an issue with the issue, whose text is what
-- changed. One that somebody deletes is logged for each issue that named it
-- (`file::trash`); one that goes with its last text is not.
create table files (
  workspace_id uuid not null default current_workspace()
    constraint fk_files_workspaces references workspaces on delete restrict,
  id uuid not null,
  name text not null constraint chk_files_name_length check (length(name) between 1 and 255),
  -- What the server found the bytes to be, whatever the name says.
  content_type text not null,
  size bigint not null,
  created_by_user_id uuid,
  created_by_is_agent boolean not null,
  created_by_client text not null,
  created_at timestamptz not null,
  trashed_at timestamptz,
  primary key (workspace_id, id),
  constraint fk_files_members foreign key (workspace_id, created_by_user_id) references members
);
create index idx_files_trashed_at on files (workspace_id, trashed_at) where trashed_at is not null;
call enable_workspace_rls('files');

create table file_uses (
  workspace_id uuid not null default current_workspace()
    constraint fk_file_uses_workspaces references workspaces on delete restrict,
  file_id uuid not null,
  issue_id uuid,
  comment_id uuid,
  project_id uuid,
  object_id uuid not null generated always as (coalesce(issue_id, comment_id, project_id)) stored,
  primary key (workspace_id, file_id, object_id),
  constraint chk_file_uses_object check (num_nonnulls(issue_id, comment_id, project_id) = 1),
  constraint fk_file_uses_files foreign key (workspace_id, file_id) references files on delete cascade,
  constraint fk_file_uses_issues
    foreign key (workspace_id, issue_id) references issues on delete cascade,
  constraint fk_file_uses_comments
    foreign key (workspace_id, comment_id) references comments on delete cascade,
  constraint fk_file_uses_projects
    foreign key (workspace_id, project_id) references projects on delete cascade
);
create index idx_file_uses_issue_id on file_uses (workspace_id, issue_id) where issue_id is not null;
create index idx_file_uses_comment_id on file_uses (workspace_id, comment_id)
  where comment_id is not null;
create index idx_file_uses_project_id on file_uses (workspace_id, project_id)
  where project_id is not null;
call enable_workspace_rls('file_uses');

-- The files of the workspace that a text names.
create function referenced_file_ids(workspace uuid, body text) returns setof uuid
language sql stable
begin atomic
  select f.id from files f
  where f.workspace_id = workspace and f.id in (
    select named[1]::uuid from regexp_matches(
      body, '/files/([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})', 'gi') named);
end;

-- Every text of an issue or a project was its description once, so its own row is
-- where to look.
create function keep_issue_files() returns trigger
language plpgsql as $$
begin
  insert into file_uses (workspace_id, file_id, issue_id)
    select new.workspace_id, named, new.id
    from referenced_file_ids(new.workspace_id, new.description) named
    on conflict do nothing;
  return null;
end
$$;
create trigger keep_files after insert or update of description on issues for each row
  when (new.description like '%/files/%') execute function keep_issue_files();

create function keep_project_files() returns trigger
language plpgsql as $$
begin
  insert into file_uses (workspace_id, file_id, project_id)
    select new.workspace_id, named, new.id
    from referenced_file_ids(new.workspace_id, new.description) named
    on conflict do nothing;
  return null;
end
$$;
create trigger keep_files after insert or update of description on projects for each row
  when (new.description like '%/files/%') execute function keep_project_files();

create function keep_comment_files() returns trigger
language plpgsql as $$
begin
  insert into file_uses (workspace_id, file_id, comment_id)
    select new.workspace_id, named, new.id
    from referenced_file_ids(new.workspace_id, new.body) named
    on conflict do nothing;
  return null;
end
$$;
create trigger keep_files after insert or update of body on comments for each row
  when (new.body like '%/files/%') execute function keep_comment_files();

create function delete_unreferenced_file() returns trigger
language plpgsql as $$
begin
  delete from files f where f.workspace_id = old.workspace_id and f.id = old.file_id
    and not exists (select from file_uses u
                    where u.workspace_id = f.workspace_id and u.file_id = f.id);
  return null;
end
$$;
create trigger delete_unreferenced after delete on file_uses
  for each row execute function delete_unreferenced_file();

-- GitHub ------------------------------------------------------------------

-- One for each workspace that GitHub calls. The secret is kept as it is, because
-- each call is signed with it.
create table github_connections (
  workspace_id uuid primary key default current_workspace()
    constraint fk_github_connections_workspaces references workspaces on delete restrict,
  secret text not null,
  created_at timestamptz not null,
  last_call_at timestamptz
);
call enable_workspace_rls('github_connections');

-- What GitHub last said of a pull request that named an issue. The links with
-- its URL show the title and the state from here.
create table pull_requests (
  workspace_id uuid not null default current_workspace()
    constraint fk_pull_requests_workspaces references workspaces on delete restrict,
  -- GitHub's own, which stays when the repository gets another name.
  id bigint not null,
  url text not null constraint chk_pull_requests_url_length check (octet_length(url) <= 2000),
  title text constraint chk_pull_requests_title_length check (length(title) between 1 and 255),
  state text not null constraint chk_pull_requests_state
    check (state in ('draft', 'open', 'merged', 'closed')),
  -- GitHub's time of that event. Events can arrive out of order, and one that is
  -- older says nothing new.
  changed_at timestamptz not null,
  primary key (workspace_id, id),
  constraint uq_pull_requests_url unique (workspace_id, url)
);
call enable_workspace_rls('pull_requests');

-- The issues that a pull request named then. Somebody removed the link of one that
-- has none.
create table pull_request_issues (
  workspace_id uuid not null default current_workspace()
    constraint fk_pull_request_issues_workspaces references workspaces on delete restrict,
  pull_request_id bigint not null,
  issue_id uuid not null,
  primary key (workspace_id, pull_request_id, issue_id),
  constraint fk_pull_request_issues_pull_requests
    foreign key (workspace_id, pull_request_id) references pull_requests on delete cascade,
  constraint fk_pull_request_issues_issues
    foreign key (workspace_id, issue_id) references issues on delete cascade
);
create index idx_pull_request_issues_issue_id on pull_request_issues (workspace_id, issue_id);
call enable_workspace_rls('pull_request_issues');

-- The secret of one workspace, before GitHub's call is known to be GitHub's.
create function github_secret(slug text) returns table (workspace_id uuid, workspace_slug text, secret text)
language sql stable security definer set search_path = public, pg_temp
begin atomic
  select w.id, w.slug, g.secret from github_connections g join workspaces w on w.id = g.workspace_id
  where w.slug = lower(github_secret.slug);
end;

-- What runs as the owner ---------------------------------------------------

-- Postgres lets every role execute a new function. Only the server's login calls
-- these. crates/server/tests/catalog.rs has the list.
revoke execute on function
  authenticate_token, authenticate_session, list_user_workspaces, request_code, sign_in, sign_out,
  list_workspaces, search_issue_text, workspaces_needing_embeddings,
  invalidate_stale_model_embeddings, github_secret
  from public;
grant execute on function
  authenticate_token, authenticate_session, list_user_workspaces, request_code, sign_in, sign_out,
  list_workspaces, search_issue_text, workspaces_needing_embeddings,
  invalidate_stale_model_embeddings, github_secret
  to topos_app;
