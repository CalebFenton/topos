-- Copies a workspace database of the schema before 0001_initial_schema.sql from
-- the schema `legacy` into the tables of the present one, and drops `legacy`.
-- `scripts/migrate-legacy-dump` runs it. The release after the one that moved
-- production to this schema deletes both.
--
-- Every ID, sequence number, time and text stays as it was. The triggers of the
-- schema are off, because what they make of a row is copied too. The foreign keys
-- are on.
\set ON_ERROR_STOP on
set client_min_messages = warning;
begin;

do $$
declare name regclass;
begin
  if exists (select from public.workspaces) then
    raise exception 'the target database has a workspace already';
  end if;
  for name in select oid from pg_class where relnamespace = 'public'::regnamespace and relkind = 'r'
  loop
    execute format('alter table %s disable trigger user', name);
  end loop;
end
$$;

-- Workspaces and people ---------------------------------------------------

insert into workspaces (id, slug, name, seq, names_seq, created_at)
select id, slug, name, seq, names_seq, created_at from legacy.workspaces;

insert into users (id, email, created_at)
select id, email, created_at from legacy.users;

insert into members (workspace_id, id, username, name, role, created_at, removed_at, private_seq,
                     email_notifications)
select workspace_id, id, username, name, role, created_at, removed_at, own_seq, mail
from legacy.members;

insert into usernames (workspace_id, username, user_id)
select workspace_id, username, user_id from legacy.usernames;

insert into invitations (workspace_id, email, role, invited_by_user_id, created_at, expires_at)
select workspace_id, email, role, invited_by, created_at, expires_at from legacy.invitations;

insert into tokens (workspace_id, id, user_id, name, kind, secret_hash, created_at, expires_at,
                    last_used_at)
select workspace_id, id, user_id, name, kind, secret_hash, created_at, expires_at, last_used_at
from legacy.tokens;

insert into sessions (id, user_id, secret_hash, created_at, last_used_at)
select id, user_id, secret_hash, created_at, last_used_at from legacy.sessions;

insert into sign_in_codes (id, email, code_hash, attempts, created_at)
select id, email, code_hash, attempts, created_at from legacy.sign_in_codes;

-- The log -----------------------------------------------------------------

-- `txid` is of this transaction: an ID of another server could be that of a later
-- transaction here.
insert into changes (workspace_id, seq, created_at, actor_user_id, actor_is_agent, actor_client,
                     object, object_id, team_id, previous_team_id, issue_id, handle, op, changed)
select c.workspace_id, c.seq, c.at, c.user_id, c.agent, c.client, c.object, c.object_id, c.team_id,
       k.team_id, c.issue_id, c.handle, c.op, c.changed
from legacy.changes c
left join legacy.team_keys k
  on c.object = 'issue' and c.op = 'update' and k.workspace_id = c.workspace_id
  and k.key = c.changed #>> '{team,from}' and k.team_id <> c.team_id;

insert into idempotency_keys (workspace_id, credential_id, key, request_hash, status, body, seq,
                              created_at)
select workspace_id, credential_id, key, request_hash, status, body, seq, created_at
from legacy.idempotency_keys;

-- Teams, labels, projects and views ---------------------------------------

insert into teams (workspace_id, id, key, name, default_status_id, last_issue_number, cycles)
select workspace_id, id, key, name, default_status_id, last_issue_number, cycles from legacy.teams;

insert into team_keys (workspace_id, key, team_id)
select workspace_id, key, team_id from legacy.team_keys;

insert into statuses (workspace_id, id, team_id, name, category, position, color, review)
select workspace_id, id, team_id, name, category, position, color, review from legacy.statuses;

insert into cycles (workspace_id, id, team_id, number, state, starts_on, ends_on, progress)
select workspace_id, id, team_id, number, state, starts_on, ends_on, progress from legacy.cycles;

insert into labels (workspace_id, id, name, color)
select workspace_id, id, name, color from legacy.labels;

insert into projects (workspace_id, id, name, description, description_version, status, lead_id,
                      start_date, target_date, created_by_user_id, created_by_is_agent,
                      created_by_client, created_at, updated_at)
select p.workspace_id, p.id, p.name, v.description, p.description_version, p.status, p.lead_id,
       p.start_date, p.target_date, p.user_id, p.agent, p.client, p.created_at, p.updated_at
from legacy.projects p
left join legacy.description_versions v
  on v.workspace_id = p.workspace_id and v.project_id = p.id and v.version = p.description_version;

insert into project_teams (workspace_id, project_id, team_id)
select workspace_id, project_id, team_id from legacy.project_teams;

insert into milestones (workspace_id, id, project_id, name, target_date, position)
select workspace_id, id, project_id, name, target_date, position from legacy.milestones;

insert into views (workspace_id, id, name, filter, sort, group_by, layout)
select workspace_id, id, name, filter, sort, group_by, layout from legacy.views;

-- Issues ------------------------------------------------------------------

insert into issues (workspace_id, id, team_id, number, title, description, description_version,
                    status_id, priority, assignee_id, parent_id, due_date, created_by_user_id,
                    created_by_is_agent, created_by_client, created_at, updated_at, started_at,
                    completed_at, canceled_at, estimate, trashed_at, rank, project_id, milestone_id,
                    cycle_id, read_version, read_by_user_id, read_at, read_current)
select workspace_id, id, team_id, number, title, description, description_version, status_id,
       priority::text, assignee_id, parent_id, due_date, created_by, created_by_agent,
       created_by_client, created_at, updated_at, started_at, completed_at, canceled_at, estimate,
       trashed_at, rank, project_id, milestone_id, cycle_id, read_version, read_by, read_at,
       read_current
from legacy.issues;
select setval('issues_rank_seq', last_value, is_called) from legacy.issues_rank_seq;

-- The log row that ended a merged issue has its last key, with the key that its
-- team had then.
insert into issue_numbers (workspace_id, team_id, number, issue_id, merged_from, is_last_key)
select n.workspace_id, n.team_id, n.number, n.issue_id, n.merged_from,
       coalesce((n.team_id, n.number) = (k.team_id, split_part(last.handle, '-', 2)::integer), false)
from legacy.issue_numbers n
left join lateral (
  select c.handle from legacy.changes c
  where c.workspace_id = n.workspace_id and c.object_id = n.merged_from
  order by c.seq desc limit 1) last on true
left join legacy.team_keys k
  on k.workspace_id = n.workspace_id and k.key = split_part(last.handle, '-', 1);

insert into issue_labels (workspace_id, issue_id, label_id)
select workspace_id, issue_id, label_id from legacy.issue_labels;

insert into relations (workspace_id, kind, issue_id, other_id)
select workspace_id, kind, issue_id, other_id from legacy.relations;

-- What GitHub made was by nobody.
insert into links (workspace_id, id, issue_id, url, site, title, from_github, created_by_user_id,
                   created_by_is_agent, created_by_client, created_at)
select workspace_id, id, issue_id, url, site, title, created_by is null, created_by,
       created_by_agent, created_by_client, created_at
from legacy.links;

insert into subscriptions (workspace_id, issue_id, user_id, follows)
select workspace_id, issue_id, user_id, follows from legacy.subscriptions;

-- Who wrote each text of a description: the log row that made its version. One
-- from another tracker has its own author and time, in the fields of the row that
-- brought it, with the username of that day.
create temporary table written on commit drop as
select distinct on (c.workspace_id, c.object_id, version)
       c.workspace_id, c.object_id, (c.changed #>> '{description_version,to}')::integer as version,
       case when c.op = 'create' then n.user_id else c.user_id end as user_id,
       case when c.op = 'create' then (c.changed #>> '{created_by,to,agent}')::boolean
         else c.agent end as is_agent,
       case when c.op = 'create' then c.changed #>> '{created_by,to,client}'
         else c.client end as client,
       case when c.op = 'create' then (c.changed #>> '{created_at,to}')::timestamptz
         else c.at end as at
from legacy.changes c
left join legacy.usernames n
  on n.workspace_id = c.workspace_id and n.username = c.changed #>> '{created_by,to,user}'
where c.changed #>> '{description_version,to}' is not null
order by c.workspace_id, c.object_id, version, c.seq;

-- The present text of an issue was in its row only, and a blank text is not kept.
-- The log of an issue that was in the trash can lack a text: then it is by who made
-- the issue.
insert into description_versions (workspace_id, issue_id, project_id, merged_from, version,
                                  description, created_by_user_id, created_by_is_agent,
                                  created_by_client, created_at)
select t.workspace_id, t.issue_id, t.project_id, t.merged_from, t.version, t.description,
       case when w.client is null then o.user_id else w.user_id end,
       coalesce(w.is_agent, o.is_agent), coalesce(w.client, o.client), coalesce(w.at, o.at)
from (
  select workspace_id, issue_id, project_id, merged_from, version, description
  from legacy.description_versions
  union all
  select workspace_id, id, null, null, description_version, description from legacy.issues
) t
join (
  select workspace_id, id, created_by as user_id, created_by_agent as is_agent,
         created_by_client as client, created_at as at from legacy.issues
  union all
  select workspace_id, id, user_id, agent, client, created_at from legacy.projects
) o on o.workspace_id = t.workspace_id and o.id = coalesce(t.issue_id, t.project_id)
left join written w
  on w.workspace_id = t.workspace_id and w.version = t.version
  and w.object_id = coalesce(t.merged_from, t.issue_id, t.project_id)
where t.description ~ '\S';

-- Comments ----------------------------------------------------------------

create temporary table edited on commit drop as
select distinct on (workspace_id, object_id, version)
       workspace_id, object_id as comment_id, (changed #>> '{version,to}')::integer as version,
       user_id, agent as is_agent, client, at
from legacy.changes
where object = 'comment' and op = 'update' and changed #>> '{version,to}' is not null
order by workspace_id, object_id, version, seq desc;

insert into comments (workspace_id, id, issue_id, body, version, created_by_user_id,
                      created_by_is_agent, created_by_client, created_at, edited_by_user_id,
                      edited_by_is_agent, edited_by_client, updated_at, trashed_at)
select c.workspace_id, c.id, c.issue_id, c.body, c.version, c.created_by, c.created_by_agent,
       c.created_by_client, c.created_at, e.user_id, e.is_agent, e.client, c.updated_at, c.trashed_at
from legacy.comments c
left join edited e
  on e.workspace_id = c.workspace_id and e.comment_id = c.id and e.version = c.version;

insert into comment_mentions (workspace_id, comment_id, user_id)
select distinct workspace_id, id, unnest(mentions) from legacy.comments;

insert into comment_versions (workspace_id, comment_id, version, body, created_by_user_id,
                              created_by_is_agent, created_by_client, created_at)
select v.workspace_id, v.comment_id, v.version, v.body,
       case when e.client is null then c.created_by else e.user_id end,
       coalesce(e.is_agent, c.created_by_agent), coalesce(e.client, c.created_by_client),
       coalesce(e.at, c.created_at)
from legacy.comment_versions v
join legacy.comments c on c.workspace_id = v.workspace_id and c.id = v.comment_id
left join edited e
  on e.workspace_id = v.workspace_id and e.comment_id = v.comment_id and e.version = v.version;

insert into notifications (workspace_id, id, user_id, issue_id, comment_id, reason,
                           created_by_user_id, created_by_is_agent, created_by_client, created_at,
                           read_at, mail_done, mail_tried_at)
select workspace_id, id, user_id, issue_id, comment_id, reason, created_by, created_by_agent,
       created_by_client, created_at, read_at, mail_done, mail_tried_at
from legacy.notifications;

insert into favorites (workspace_id, user_id, view_id, project_id, issue_id, created_at)
select workspace_id, user_id, view_id, project_id, issue_id, created_at from legacy.favorites;

-- Search ------------------------------------------------------------------

insert into issue_words (workspace_id, issue_id, words)
select workspace_id, issue_id, words from legacy.issue_words;

insert into comment_words (workspace_id, comment_id, words)
select workspace_id, comment_id, words from legacy.comment_words;

insert into passages (workspace_id, issue_id, comment_id, part, start_offset, version,
                      embedded_version, model, bits)
select workspace_id, issue_id, comment_id, part, at, version, made_from, model, bits
from legacy.passages;

insert into passage_vectors (workspace_id, source_id, part, vector)
select workspace_id, source_id, part, vector from legacy.passage_vectors;

-- Files and GitHub --------------------------------------------------------

insert into files (workspace_id, id, name, content_type, size, created_by_user_id,
                   created_by_is_agent, created_by_client, created_at, trashed_at)
select workspace_id, id, name, content_type, size, created_by, created_by_agent, created_by_client,
       created_at, trashed_at
from legacy.files;

insert into file_uses (workspace_id, file_id, issue_id, comment_id, project_id)
select workspace_id, file_id, issue_id, comment_id, project_id from legacy.file_uses;

insert into github_connections (workspace_id, secret, created_at, last_call_at)
select workspace_id, secret, created_at, last_call_at from legacy.github;

insert into pull_requests (workspace_id, id, url, title, state, changed_at)
select workspace_id, id, url, title, state, changed_at from legacy.pull_requests;

-- Nothing took an erased issue out of `named`.
insert into pull_request_issues (workspace_id, pull_request_id, issue_id)
select distinct p.workspace_id, p.id, i.id
from legacy.pull_requests p
join legacy.issues i on i.workspace_id = p.workspace_id and i.id = any(p.named);

set constraints all immediate;
do $$
declare name regclass;
begin
  for name in select oid from pg_class where relnamespace = 'public'::regnamespace and relkind = 'r'
  loop
    execute format('alter table %s enable trigger user', name);
  end loop;
end
$$;
drop schema legacy cascade;
commit;
analyze;
