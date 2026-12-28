-- The schema of Topos.
--
-- Every table of a workspace has one shape, and crates/store/tests/catalog.rs
-- fails for a table that breaks it:
--   * `workspace_id` defaults to the caller's workspace and starts the primary
--     key, and every reference to another such table includes it;
--   * `call workspace_table(…)` turns on tenancy;
--   * `call logged_table(…)` refuses a changed row without a row in `changes`,
--     for every table whose rows a client holds. A table of parts names the
--     column with the id of the object that its changes are logged under.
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

create procedure workspace_table(name regclass)
language plpgsql as $$
begin
  execute format('alter table %s enable row level security', name);
  execute format(
    'create policy workspace on %s using (workspace_id = (select current_workspace()))', name);
  execute format('grant select, insert, update, delete on %s to topos_app', name);
end
$$;

-- `unlogged` names the columns that no client holds, or that move together
-- with a change logged for another object. `id` names the column with the id
-- of the logged object: its own `id`, or for a part of an issue that has no
-- log rows of its own (a label on an issue), `issue_id`.
create procedure logged_table(name regclass, unlogged text[] default '{}', id text default 'id')
language plpgsql as $$
begin
  execute format(
    'create constraint trigger logged after insert or update or delete on %s
       deferrable initially deferred for each row execute function refuse_unlogged(%s)',
    name, (select string_agg(quote_literal(c), ', ') from unnest(id || unlogged) c));
end
$$;

-- Runs at commit. The newest log row of a changed object is from this
-- transaction, or the write is refused. Its arguments are those of
-- `logged_table`: the column with the object's id, then the unlogged columns.
create function refuse_unlogged() returns trigger
language plpgsql as $$
declare
  unlogged text[] := tg_argv[1:];
  now_row jsonb := to_jsonb(coalesce(new, old)) - unlogged;
  logged_id uuid := (now_row ->> tg_argv[0])::uuid;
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
  slug text not null unique check (slug ~ '^[a-z0-9-]{3,48}$')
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
create policy workspace on workspaces using (id = (select current_workspace()));
grant select, update on workspaces to topos_app;

create table users (
  id uuid primary key,
  email text not null unique check (email = lower(email)),
  created_at timestamptz not null default now()
);

-- `id` is the user's id: a person is the same row in no two workspaces.
create table members (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  id uuid not null references users,
  username text not null check (length(username) <= 32 and lower(username) not in ('me', 'none')),
  name text not null,
  role text not null check (role in ('admin', 'member')),
  created_at timestamptz not null default now(),
  removed_at timestamptz,
  -- The number of the newest change to what this member holds alone, such as
  -- favorites. Such a write takes a change number without a row in `changes`,
  -- and stamps it here (`WriteTx::record_own`). The stream of this member, and
  -- of nobody else, then sends the member's rows again.
  own_seq bigint not null default 0,
  -- Whether Topos mails the person what stays unread.
  mail boolean not null default true,
  primary key (workspace_id, id)
);
call workspace_table('members');
call logged_table('members', '{own_seq}');

alter table users enable row level security;
create policy workspace on users using (exists (select from members m where m.id = users.id));
grant select on users to topos_app;

-- Every username that a member has had. One never passes to another member.
create table usernames (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  username text not null
    check (username ~ '^[a-z0-9][a-z0-9._-]{0,31}$' and username not in ('me', 'none')),
  user_id uuid not null,
  primary key (workspace_id, username),
  unique (workspace_id, user_id, username),
  foreign key (workspace_id, user_id) references members
);
call workspace_table('usernames');

-- Checked at commit, because a member and the username need each other.
alter table members
  add foreign key (workspace_id, id, username) references usernames (workspace_id, user_id, username)
    deferrable initially deferred;

-- It holds no secret: the invited person proves the mailbox by signing in.
create table invitations (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  email text not null check (email = lower(email)),
  role text not null check (role in ('admin', 'member')),
  invited_by uuid not null,
  created_at timestamptz not null,
  expires_at timestamptz not null,
  primary key (workspace_id, email),
  foreign key (workspace_id, invited_by) references members
);
create index invitations_email on invitations (email);
call workspace_table('invitations');

create table tokens (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  id uuid not null,
  user_id uuid not null,
  name text not null,
  kind text not null check (kind in ('person', 'agent', 'read_only')),
  secret_hash bytea not null unique,
  created_at timestamptz not null default now(),
  expires_at timestamptz,
  last_used_at timestamptz,
  primary key (workspace_id, id),
  foreign key (workspace_id, user_id) references members
);
create unique index tokens_name_key on tokens (workspace_id, user_id, lower(name));
call workspace_table('tokens');

-- A browser that a person signed in with. It ends after 30 days without use.
-- The server's login has no right on this table and the next one.
create table sessions (
  id uuid primary key,
  user_id uuid not null references users,
  secret_hash bytea not null unique,
  created_at timestamptz not null default now(),
  last_used_at timestamptz not null default now()
);
create index sessions_user on sessions (user_id);
alter table sessions enable row level security;

-- An emailed code. It works for 10 minutes and for five tries.
create table sign_in_codes (
  id uuid primary key,
  email text not null,
  -- Empty for an address that nobody invited: no mail goes out, no code is right.
  code_hash bytea,
  attempts integer not null default 0 check (attempts <= 5),
  created_at timestamptz not null default now()
);
create index sign_in_codes_email on sign_in_codes (email);
alter table sign_in_codes enable row level security;

-- Who is calling, and signing in ------------------------------------------

-- The holder of a token's secret.
create function token_holder(secret_hash bytea) returns table (
  token_id uuid, token_name text, token_kind text, expires_at timestamptz,
  user_id uuid, role text, active boolean, workspace_id uuid, workspace_slug text)
language sql volatile security definer set search_path = public, pg_temp
begin atomic
  update tokens t set last_used_at = now()
  where t.secret_hash = token_holder.secret_hash
    and (t.last_used_at is null or t.last_used_at < now() - interval '1 minute');
  select t.id, t.name, t.kind, t.expires_at, t.user_id, m.role, m.removed_at is null, w.id, w.slug
  from tokens t
  join workspaces w on w.id = t.workspace_id
  join members m on m.workspace_id = t.workspace_id and m.id = t.user_id
  where t.secret_hash = token_holder.secret_hash;
end;

-- The holder of a session's secret, and the workspace with that slug if the
-- person is in it.
create function session_holder(secret_hash bytea, slug text) returns table (
  session_id uuid, user_id uuid, email text, workspace_id uuid, workspace_slug text, role text)
language sql volatile security definer set search_path = public, pg_temp
begin atomic
  update sessions s set last_used_at = now()
  where s.secret_hash = session_holder.secret_hash
    and s.last_used_at between now() - interval '30 days' and now() - interval '1 minute';
  select s.id, s.user_id, u.email, w.id, w.slug, m.role
  from sessions s
  join users u on u.id = s.user_id
  left join (members m join workspaces w on w.id = m.workspace_id)
    on m.id = s.user_id and m.removed_at is null and w.slug = lower(session_holder.slug)
  where s.secret_hash = session_holder.secret_hash
    and s.last_used_at > now() - interval '30 days';
end;

-- The workspaces that a person is in, and those that invite them: these have
-- `expires_at`.
create function workspaces_of(person uuid) returns table (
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
  join members b on b.workspace_id = i.workspace_id and b.id = i.invited_by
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

-- An import names people who never signed in. The id of the person with an
-- address, made when there is none. It runs as the owner: the server's login
-- sees only the people of its workspace, and an address is one person in all.
create function person_with(address text, new_id uuid) returns uuid
language sql volatile security definer set search_path = public, pg_temp
begin atomic
  insert into users (id, email) values (new_id, lower(address))
  on conflict (email) do update set email = excluded.email
  returning id;
end;

-- For scheduled work, which then reads and writes in one workspace at a time.
-- It returns no workspace's data.
create function every_workspace() returns table (id uuid, slug text)
language sql stable security definer set search_path = public, pg_temp
begin atomic
  select w.id, w.slug from workspaces w order by w.id;
end;

-- The write path ----------------------------------------------------------

-- Written once by the end of a write, then never changed.
create table changes (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  seq bigint not null,
  at timestamptz not null,
  -- Who made the write: copied, so a deleted token leaves history as it was.
  user_id uuid,
  agent boolean not null,
  client text not null,
  object text not null,
  -- These name objects that the log outlives, so they are not references.
  object_id uuid not null,
  team_id uuid,
  issue_id uuid,
  handle text,
  op text not null,
  changed json not null,
  txid xid8 not null default pg_current_xact_id(),
  primary key (workspace_id, seq),
  foreign key (workspace_id, user_id) references members
);
create index changes_object on changes (workspace_id, object_id, seq);
create index changes_issue on changes (workspace_id, issue_id, seq) where issue_id is not null;
call workspace_table('changes');

-- Answers kept for 24 hours, so a repeated request gets the first one again.
create table idempotency_keys (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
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
create index idempotency_keys_age on idempotency_keys (workspace_id, created_at);
call workspace_table('idempotency_keys');

-- Teams -------------------------------------------------------------------

create table teams (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  id uuid not null,
  key text not null,
  name text not null,
  default_status_id uuid not null,
  last_issue_number integer not null default 0,
  -- `CycleSchedule` of topos-api, or null for a team without cycles.
  cycles jsonb,
  primary key (workspace_id, id)
);
call workspace_table('teams');
call logged_table('teams', '{last_issue_number}');

-- Every key that a team has had. A key never passes to another team.
create table team_keys (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  key text not null check (key ~ '^[A-Z][A-Z0-9]{0,9}$'),
  team_id uuid not null,
  primary key (workspace_id, key),
  unique (workspace_id, team_id, key),
  foreign key (workspace_id, team_id) references teams
);
call workspace_table('team_keys');

create table statuses (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  id uuid not null,
  team_id uuid not null,
  name text not null check (lower(name) not in ('me', 'none')),
  category text not null
    check (category in ('backlog', 'unstarted', 'started', 'completed', 'canceled')),
  position integer not null,
  color text not null,
  -- Work in it waits for a person.
  review boolean not null default false,
  primary key (workspace_id, id),
  unique (workspace_id, team_id, id),
  foreign key (workspace_id, team_id) references teams
);
create unique index statuses_name_key on statuses (workspace_id, team_id, lower(name));
call workspace_table('statuses');
call logged_table('statuses');

-- A team's key is one of its own, and so is its default status. Checked at
-- commit, because the team is written before either.
alter table teams
  add foreign key (workspace_id, id, key) references team_keys (workspace_id, team_id, key)
    deferrable initially deferred,
  add foreign key (workspace_id, id, default_status_id) references statuses (workspace_id, team_id, id)
    deferrable initially deferred;

-- The server makes, starts and closes them by the team's schedule.
create table cycles (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  id uuid not null,
  team_id uuid not null,
  number integer not null check (number > 0),
  state text not null check (state in ('upcoming', 'active', 'completed')),
  starts_on date not null,
  ends_on date not null check (ends_on >= starts_on),
  -- `Progress` of topos-api, from when the cycle closed.
  progress jsonb check ((progress is null) = (state <> 'completed')),
  primary key (workspace_id, id),
  unique (workspace_id, team_id, id),
  unique (workspace_id, team_id, number),
  foreign key (workspace_id, team_id) references teams
);
create unique index cycles_one_active on cycles (workspace_id, team_id) where state = 'active';
call workspace_table('cycles');
call logged_table('cycles');

-- Labels, projects and milestones -----------------------------------------

create table labels (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  id uuid not null,
  name text not null check (lower(name) not in ('me', 'none')),
  color text not null,
  primary key (workspace_id, id)
);
create unique index labels_name_key on labels (workspace_id, lower(name));
call workspace_table('labels');
call logged_table('labels');

create table projects (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  id uuid not null,
  name text not null check (lower(name) not in ('me', 'none')),
  status text not null
    check (status in ('backlog', 'planned', 'started', 'paused', 'completed', 'canceled')),
  lead_id uuid,
  start_date date,
  target_date date check (target_date >= start_date),
  -- The version in `description_versions` that is the present text.
  description_version integer not null,
  -- Who created it.
  user_id uuid,
  agent boolean not null,
  client text not null,
  created_at timestamptz not null,
  updated_at timestamptz not null,
  primary key (workspace_id, id),
  foreign key (workspace_id, lead_id) references members,
  foreign key (workspace_id, user_id) references members
);
create unique index projects_name_key on projects (workspace_id, lower(name));
call workspace_table('projects');
call logged_table('projects', '{updated_at}');

create table project_teams (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  project_id uuid not null,
  team_id uuid not null,
  primary key (workspace_id, project_id, team_id),
  foreign key (workspace_id, project_id) references projects on delete cascade,
  foreign key (workspace_id, team_id) references teams
);
call workspace_table('project_teams');
call logged_table('project_teams', id => 'project_id');

create table milestones (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  id uuid not null,
  project_id uuid not null,
  name text not null check (lower(name) not in ('me', 'none')),
  target_date date,
  position integer not null,
  primary key (workspace_id, id),
  unique (workspace_id, project_id, id),
  foreign key (workspace_id, project_id) references projects on delete cascade
);
create unique index milestones_name_key on milestones (workspace_id, project_id, lower(name));
call workspace_table('milestones');
call logged_table('milestones');

-- Issues ------------------------------------------------------------------

-- In sort order, as the `Priority` enum of topos-api.
create type priority as enum ('urgent', 'high', 'medium', 'low', 'none');

-- The store reads and writes a row of this table whole, as `IssueRow` of
-- topos-api: its fields are these columns by name, but `workspace_id`.
create table issues (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  id uuid not null,
  team_id uuid not null,
  number integer not null,
  title text not null check (length(title) between 1 and 255),
  description text check (description <> ''),
  description_version integer not null default 1,
  status_id uuid not null,
  priority priority not null,
  assignee_id uuid,
  parent_id uuid check (parent_id <> id),
  due_date date,
  created_by uuid,
  created_by_agent boolean not null,
  created_by_client text not null,
  created_at timestamptz not null,
  updated_at timestamptz not null,
  started_at timestamptz,
  completed_at timestamptz,
  canceled_at timestamptz,
  estimate integer check (estimate between 0 and 1000),
  trashed_at timestamptz,
  -- The place in the one manual order of the workspace, lowest first. The
  -- numbers lie far apart, so that a moved issue fits between two others
  -- (`rank.rs` in topos-api gives them). The identity serves a script that
  -- writes issues straight into the table.
  rank bigint not null generated by default as identity (increment by 4294967296),
  project_id uuid,
  milestone_id uuid check (milestone_id is null or project_id is not null),
  cycle_id uuid,
  -- The last time that a person said "I read this": who, when, and which version
  -- of the description. Three columns of the row, as `ReadMark` of topos-api.
  read_version integer,
  read_by uuid,
  read_at timestamptz check (num_nonnulls(read_version, read_by, read_at) in (0, 3)),
  -- The mark counts for the title and the description as they were. A change of
  -- either ends that, and leaves who read what (`IssuePatch::apply`).
  read_current boolean not null default false check (not read_current or read_by is not null),
  primary key (workspace_id, id),
  unique (workspace_id, team_id, number),
  foreign key (workspace_id, team_id) references teams,
  -- A status of another team is impossible.
  foreign key (workspace_id, team_id, status_id) references statuses (workspace_id, team_id, id),
  -- The team of an issue is one of its project's.
  foreign key (workspace_id, project_id, team_id)
    references project_teams (workspace_id, project_id, team_id),
  -- The milestone is one of the issue's project, and the cycle one of its team.
  foreign key (workspace_id, project_id, milestone_id)
    references milestones (workspace_id, project_id, id),
  foreign key (workspace_id, team_id, cycle_id) references cycles (workspace_id, team_id, id),
  foreign key (workspace_id, assignee_id) references members,
  foreign key (workspace_id, created_by) references members,
  foreign key (workspace_id, read_by) references members,
  foreign key (workspace_id, parent_id) references issues
);
create index issues_status on issues (workspace_id, team_id, status_id);
create index issues_assignee on issues (workspace_id, assignee_id);
create index issues_parent on issues (workspace_id, parent_id) where parent_id is not null;
create index issues_updated on issues (workspace_id, updated_at, id);
create index issues_created on issues (workspace_id, created_at, id);
create index issues_rank on issues (workspace_id, rank, id);
create index issues_trashed on issues (workspace_id, trashed_at) where trashed_at is not null;
create index issues_project on issues (workspace_id, project_id, team_id)
  where project_id is not null;
create index issues_milestone on issues (workspace_id, milestone_id) where milestone_id is not null;
create index issues_cycle on issues (workspace_id, cycle_id) where cycle_id is not null;
call workspace_table('issues');
call logged_table('issues', '{updated_at}');

-- Every number that a team has given, with the issue it names now. A number
-- outlives its issue and is never given again.
create table issue_numbers (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  team_id uuid not null,
  number integer not null,
  issue_id uuid,
  primary key (workspace_id, team_id, number),
  foreign key (workspace_id, team_id) references teams,
  -- Checked at commit: an issue gets its number before it is written.
  foreign key (workspace_id, issue_id) references issues on delete set null (issue_id)
    deferrable initially deferred
);
create index issue_numbers_issue on issue_numbers (workspace_id, issue_id);
call workspace_table('issue_numbers');

-- The texts that a description had before, of an issue or of a project. A
-- project's present text is here too: a text can be long, and every write
-- reads the rows of `projects`, so it is not in them. Who wrote a text and
-- when is in `changes`, in the row that made the version.
create table description_versions (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  issue_id uuid,
  project_id uuid,
  object uuid not null generated always as (coalesce(issue_id, project_id)) stored,
  version integer not null,
  description text check (description <> ''),
  primary key (workspace_id, object, version),
  check (num_nonnulls(issue_id, project_id) = 1),
  foreign key (workspace_id, issue_id) references issues on delete cascade,
  foreign key (workspace_id, project_id) references projects on delete cascade
);
call workspace_table('description_versions');
call logged_table('description_versions', id => 'object');

-- The parts of an issue ---------------------------------------------------

-- A label on an issue and a relation are fields of the issue: a change to one
-- is logged as a change of the issue, and of both issues for a relation. A
-- link and a comment are objects with log rows of their own.

create table issue_labels (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  issue_id uuid not null,
  label_id uuid not null,
  primary key (workspace_id, issue_id, label_id),
  foreign key (workspace_id, issue_id) references issues on delete cascade,
  foreign key (workspace_id, label_id) references labels on delete cascade
);
create index issue_labels_label on issue_labels (workspace_id, label_id);
call workspace_table('issue_labels');
call logged_table('issue_labels', id => 'issue_id');

-- `issue_id` blocks, or is a duplicate of, `other_id`. Two related issues are
-- one row, with the smaller id first.
create table relations (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  kind text not null check (kind in ('blocks', 'duplicate_of', 'related')),
  issue_id uuid not null,
  other_id uuid not null,
  primary key (workspace_id, issue_id, kind, other_id),
  check (issue_id <> other_id),
  check (kind <> 'related' or issue_id < other_id),
  foreign key (workspace_id, issue_id) references issues on delete cascade,
  foreign key (workspace_id, other_id) references issues on delete cascade
);
create index relations_other on relations (workspace_id, other_id);
create unique index relations_one_original on relations (workspace_id, issue_id)
  where kind = 'duplicate_of';
call workspace_table('relations');
call logged_table('relations', id => 'issue_id');
-- The other issue shows the relation too, so it needs its log row as well.
create constraint trigger logged_other after insert or update or delete on relations
  deferrable initially deferred for each row execute function refuse_unlogged('other_id');

create table links (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  id uuid not null,
  issue_id uuid not null,
  -- As `LinkUrl` of topos-api normalizes it. An index entry has a size limit.
  url text not null check (octet_length(url) <= 2000),
  -- The host of `url`, for the filter `link:github.com`.
  site text not null,
  title text check (length(title) between 1 and 255),
  created_by uuid,
  created_by_agent boolean not null,
  created_by_client text not null,
  created_at timestamptz not null,
  primary key (workspace_id, id),
  unique (workspace_id, issue_id, url),
  foreign key (workspace_id, issue_id) references issues on delete cascade,
  foreign key (workspace_id, created_by) references members
);
create index links_url on links (workspace_id, url);
call workspace_table('links');
call logged_table('links');

create table comments (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  id uuid not null,
  issue_id uuid not null,
  body text not null check (body <> ''),
  -- From 1; one more with each edit of the text, which replaces it.
  version integer not null default 1,
  created_by uuid,
  created_by_agent boolean not null,
  created_by_client text not null,
  created_at timestamptz not null,
  updated_at timestamptz not null,
  -- The members whom the text names, as of its last edit: they were told.
  mentions uuid[] not null default '{}',
  primary key (workspace_id, id),
  foreign key (workspace_id, issue_id) references issues on delete cascade,
  foreign key (workspace_id, created_by) references members
);
create index comments_issue on comments (workspace_id, issue_id, created_at, id);
call workspace_table('comments');
call logged_table('comments');

-- Who is told -------------------------------------------------------------

-- Who follows an issue beside its creator and its assignee: a person who was
-- mentioned, whose agent started it, or who asked for it; or with `follows`
-- false one who left.
create table subscriptions (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  issue_id uuid not null,
  user_id uuid not null,
  follows boolean not null,
  primary key (workspace_id, issue_id, user_id),
  foreign key (workspace_id, issue_id) references issues on delete cascade,
  foreign key (workspace_id, user_id) references members
);
call workspace_table('subscriptions');

-- The members who follow an issue. Who created it and who has it are read from
-- the issue, so an ordinary write of an issue writes no row in `subscriptions`.
-- It runs as the caller, whom the policies bind.
create function followers_of(issue uuid) returns table (user_id uuid)
language sql stable
begin atomic
  select m.id
  from issues i
  cross join lateral (
    select i.created_by as id union select i.assignee_id
    union select s.user_id from subscriptions s where s.issue_id = i.id and s.follows) f
  join members m on m.id = f.id and m.removed_at is null
  where i.id = followers_of.issue and not exists (
    select from subscriptions s
    where s.issue_id = i.id and s.user_id = f.id and not s.follows);
end;

-- What one person was told, for that person alone: `NotificationRow` of
-- topos-api. Not logged: the feed of its reader brings it (`WriteTx::record_own`).
create table notifications (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  id uuid not null,
  user_id uuid not null,
  issue_id uuid not null,
  comment_id uuid,
  reason text not null
    check (reason in ('mentioned', 'assigned', 'review', 'changed', 'commented', 'closed')),
  -- Who did it.
  created_by uuid,
  created_by_agent boolean not null,
  created_by_client text not null,
  created_at timestamptz not null,
  read_at timestamptz,
  -- No mail is due any more: it went out, or the person read this first.
  mail_done boolean not null default false,
  -- When a server last took it to mail it. Another one waits before it tries.
  mail_tried_at timestamptz,
  primary key (workspace_id, id),
  foreign key (workspace_id, user_id) references members,
  foreign key (workspace_id, issue_id) references issues on delete cascade,
  foreign key (workspace_id, comment_id) references comments on delete cascade,
  foreign key (workspace_id, created_by) references members
);
create index notifications_user on notifications (workspace_id, user_id, created_at);
create index notifications_issue on notifications (workspace_id, issue_id);
create index notifications_comment on notifications (workspace_id, comment_id)
  where comment_id is not null;
create index notifications_mail on notifications (workspace_id, created_at) where not mail_done;
call workspace_table('notifications');

-- Views and favorites -----------------------------------------------------

-- Everyone shares them.
create table views (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  id uuid not null,
  name text not null check (lower(name) not in ('me', 'none')),
  -- As it was written. The server reads it before it stores it.
  filter text not null,
  -- The names that the API gives them.
  sort text not null,
  group_by text not null check (group_by in ('status', 'steps', 'none')),
  layout text not null check (layout in ('list', 'board')),
  primary key (workspace_id, id)
);
create unique index views_name_key on views (workspace_id, lower(name));
call workspace_table('views');
call logged_table('views');

-- Not logged: only its owner reads a favorite, with a request of its own, and an
-- export. It goes when what it names goes.
create table favorites (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  user_id uuid not null,
  view_id uuid,
  project_id uuid,
  issue_id uuid,
  object uuid not null generated always as (coalesce(view_id, project_id, issue_id)) stored,
  created_at timestamptz not null default clock_timestamp(),
  primary key (workspace_id, user_id, object),
  check (num_nonnulls(view_id, project_id, issue_id) = 1),
  foreign key (workspace_id, user_id) references members,
  foreign key (workspace_id, view_id) references views on delete cascade,
  foreign key (workspace_id, project_id) references projects on delete cascade,
  foreign key (workspace_id, issue_id) references issues on delete cascade
);
create index favorites_view on favorites (workspace_id, view_id) where view_id is not null;
create index favorites_project on favorites (workspace_id, project_id)
  where project_id is not null;
create index favorites_issue on favorites (workspace_id, issue_id) where issue_id is not null;
call workspace_table('favorites');

-- Search ------------------------------------------------------------------

-- The words of each issue and comment, and the meaning of each issue as a
-- vector. These are made from the texts and no client holds them, so they have
-- no log rows. The words are written with the text, so a search finds it at
-- once. The vector takes a model, which no write may wait for: the server makes
-- it a moment later (crates/server/src/search.rs).

create table issue_words (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  issue_id uuid not null,
  -- The title has weight A and the description B.
  words tsvector not null,
  primary key (workspace_id, issue_id),
  foreign key (workspace_id, issue_id) references issues on delete cascade
);
create index issue_words_words on issue_words using gin (words);
call workspace_table('issue_words');

create table comment_words (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  comment_id uuid not null,
  -- The title of its issue has weight A, so a search for a word of each finds
  -- it. The comment has C.
  words tsvector not null,
  primary key (workspace_id, comment_id),
  foreign key (workspace_id, comment_id) references comments on delete cascade
);
create index comment_words_words on comment_words using gin (words);
call workspace_table('comment_words');

create table issue_vectors (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  issue_id uuid not null,
  -- One more with each change of the text.
  version integer not null default 1,
  -- The version that `vector` is made from, and the model that made it.
  -- `null` when there is none yet, or when the model is not today's.
  made_from integer,
  model text,
  vector halfvec(384),
  -- A column of its own, for its statistics: Postgres guesses that the
  -- comparison holds for nearly every row, and then reads every vector of the
  -- workspace to find one unread text.
  unread boolean not null generated always as (made_from is distinct from version) stored,
  primary key (workspace_id, issue_id),
  foreign key (workspace_id, issue_id) references issues on delete cascade,
  check (made_from is null or (model is not null and vector is not null))
);
create index issue_vectors_unread on issue_vectors (workspace_id) where unread;
call workspace_table('issue_vectors');

-- Postgres reads `crates/store/src/tx.rs` as one word. Without its ASCII
-- punctuation it is five, and a search for `tx.rs` finds it. One character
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
  insert into issue_vectors (workspace_id, issue_id) values (new.workspace_id, new.id)
    on conflict (workspace_id, issue_id) do update set version = issue_vectors.version + 1;
  if tg_op = 'UPDATE' and new.title <> old.title then
    update comment_words w set words = words_of(new.title, c.body, 'C') from comments c
      where c.workspace_id = new.workspace_id and c.issue_id = new.id
        and w.workspace_id = c.workspace_id and w.comment_id = c.id;
  end if;
  return null;
end
$$;
create trigger words_new after insert on issues
  for each row execute function keep_issue_words();
create trigger words_changed after update on issues for each row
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
create trigger words_kept after insert or update of body, issue_id on comments
  for each row execute function keep_comment_words();

-- The issues that hold every word in the title and one text: the description,
-- or the comment that holds them best. Postgres does not use an index on words
-- under a row-level policy, because it cannot know that the match itself leaks
-- nothing. So this runs as the owner, and names the workspace.
create function issues_with(query tsquery)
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
      -- What the title holds alone, it holds without the comment.
      and not ts_filter(w.words, '{a}') @@ query
  ) found
  order by found.issue_id, found.rank desc, found.comment_id nulls first;
end;

-- The work of the model. It is Topos's own and spans workspaces, which the
-- server's login cannot see, so these run as the owner. They show ids only.
create function workspaces_with_unread_text() returns table (id uuid, slug text)
language sql stable security definer set search_path = public, pg_temp
begin atomic
  select w.id, w.slug from workspaces w
  where exists (select from issue_vectors v where v.workspace_id = w.id and v.unread);
end;

create function forget_other_models(today text) returns void
language sql security definer set search_path = public, pg_temp
begin atomic
  update issue_vectors set made_from = null where model <> today and made_from is not null;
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
-- (`file::forget_unused`), and the server erases bytes that have no row.

-- A client reads the files of an issue with the issue, whose text is what
-- changed. One that somebody deletes is logged for each issue that named it
-- (`file::delete`); one that goes with its last text is not.
create table files (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  id uuid not null,
  name text not null check (length(name) between 1 and 255),
  -- What the server found the bytes to be, whatever the name says.
  content_type text not null,
  size bigint not null,
  created_by uuid,
  created_by_agent boolean not null,
  created_by_client text not null,
  created_at timestamptz not null,
  primary key (workspace_id, id),
  foreign key (workspace_id, created_by) references members
);
call workspace_table('files');

create table file_uses (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  file_id uuid not null,
  issue_id uuid,
  comment_id uuid,
  project_id uuid,
  object uuid not null generated always as (coalesce(issue_id, comment_id, project_id)) stored,
  primary key (workspace_id, file_id, object),
  check (num_nonnulls(issue_id, comment_id, project_id) = 1),
  foreign key (workspace_id, file_id) references files on delete cascade,
  foreign key (workspace_id, issue_id) references issues on delete cascade,
  foreign key (workspace_id, comment_id) references comments on delete cascade,
  foreign key (workspace_id, project_id) references projects on delete cascade
);
create index file_uses_issue on file_uses (workspace_id, issue_id) where issue_id is not null;
create index file_uses_comment on file_uses (workspace_id, comment_id) where comment_id is not null;
create index file_uses_project on file_uses (workspace_id, project_id) where project_id is not null;
call workspace_table('file_uses');

-- The files of the workspace that a text names.
create function files_in(workspace uuid, body text) returns setof uuid
language sql stable
begin atomic
  select f.id from files f
  where f.workspace_id = workspace and f.id in (
    select named[1]::uuid from regexp_matches(
      body, '/files/([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})', 'gi') named);
end;

create function keep_issue_files() returns trigger
language plpgsql as $$
begin
  insert into file_uses (workspace_id, file_id, issue_id)
    select new.workspace_id, named, new.id from files_in(new.workspace_id, new.description) named
    on conflict do nothing;
  return null;
end
$$;
create trigger files_kept after insert or update of description on issues for each row
  when (new.description like '%/files/%') execute function keep_issue_files();

create function keep_comment_files() returns trigger
language plpgsql as $$
begin
  insert into file_uses (workspace_id, file_id, comment_id)
    select new.workspace_id, named, new.id from files_in(new.workspace_id, new.body) named
    on conflict do nothing;
  return null;
end
$$;
create trigger files_kept after insert or update of body on comments for each row
  when (new.body like '%/files/%') execute function keep_comment_files();

-- Every text of a project is here, the present one too. Those of an issue were
-- its description before.
create function keep_project_files() returns trigger
language plpgsql as $$
begin
  insert into file_uses (workspace_id, file_id, project_id)
    select new.workspace_id, named, new.project_id
    from files_in(new.workspace_id, new.description) named
    on conflict do nothing;
  return null;
end
$$;
create trigger files_kept after insert or update of description on description_versions for each row
  when (new.project_id is not null and new.description like '%/files/%')
  execute function keep_project_files();

create function forget_unnamed_file() returns trigger
language plpgsql as $$
begin
  delete from files f where f.workspace_id = old.workspace_id and f.id = old.file_id
    and not exists (select from file_uses u
                    where u.workspace_id = f.workspace_id and u.file_id = f.id);
  return null;
end
$$;
create trigger file_forgotten after delete on file_uses
  for each row execute function forget_unnamed_file();

-- GitHub ------------------------------------------------------------------

-- One for each workspace that GitHub calls. The secret is kept as it is, because
-- each call is signed with it.
create table github (
  workspace_id uuid primary key default current_workspace() references workspaces on delete cascade,
  secret text not null,
  created_at timestamptz not null,
  last_call_at timestamptz
);
call workspace_table('github');

-- What GitHub last said of a pull request that named an issue. The links with
-- its URL show the title and the state from here.
create table pull_requests (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  -- GitHub's own, which stays when the repository gets another name.
  id bigint not null,
  url text not null check (octet_length(url) <= 2000),
  title text check (length(title) between 1 and 255),
  state text not null check (state in ('draft', 'open', 'merged', 'closed')),
  -- GitHub's time of that event. Events can arrive out of order, and one that is
  -- older says nothing new.
  changed_at timestamptz not null,
  -- The issues that it named then. Somebody removed the link of one that has none.
  named uuid[] not null,
  primary key (workspace_id, id),
  unique (workspace_id, url)
);
call workspace_table('pull_requests');

-- The secret of one workspace, before GitHub's call is known to be GitHub's.
create function github_secret(slug text) returns table (workspace_id uuid, workspace_slug text, secret text)
language sql stable security definer set search_path = public, pg_temp
begin atomic
  select w.id, w.slug, g.secret from github g join workspaces w on w.id = g.workspace_id
  where w.slug = lower(github_secret.slug);
end;

-- Webhooks: addresses that Topos calls with what changed ------------------

create table webhooks (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  id uuid not null,
  url text not null check (octet_length(url) <= 2000),
  -- Kept as it is, because each call is signed with it.
  secret text not null,
  created_at timestamptz not null,
  -- The number of the newest change that the address has taken.
  delivered_seq bigint not null,
  -- When the next call may start. A server that calls moves it ahead first, so
  -- a second one does not make the same call.
  next_call_at timestamptz not null,
  failing_since timestamptz,
  last_error text,
  primary key (workspace_id, id),
  unique (workspace_id, url)
);
call workspace_table('webhooks');

-- The webhooks of every workspace that have something to hear, for one server.
-- A call takes much less than the minute after which another may try.
create function claim_webhooks() returns table (
  workspace_id uuid, workspace_slug text, id uuid, url text, secret text, delivered_seq bigint)
language sql volatile security definer set search_path = public, pg_temp
begin atomic
  update webhooks h set next_call_at = now() + interval '1 minute'
  from workspaces w
  where w.id = h.workspace_id and h.next_call_at <= now() and h.delivered_seq < w.seq
  returning h.workspace_id, w.slug, h.id, h.url, h.secret, h.delivered_seq;
end;

-- What came of a call: the number that the address has now, or what was wrong.
-- While it fails, the wait is as long as it has failed for, from 5 seconds to an
-- hour.
-- The client chooses the id of a webhook, so only both columns name one.
create function webhook_called(workspace uuid, webhook uuid, delivered bigint, error text) returns void
language sql volatile security definer set search_path = public, pg_temp
begin atomic
  update webhooks h set
    delivered_seq = coalesce(delivered, h.delivered_seq),
    last_error = error,
    failing_since = case when error is not null then coalesce(h.failing_since, now()) end,
    next_call_at = now() + case when error is null then interval '0'
      else least(greatest(now() - h.failing_since, interval '5 seconds'), interval '1 hour') end
  where h.workspace_id = workspace and h.id = webhook;
end;
