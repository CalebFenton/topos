-- What an edit replaced and what somebody deleted can be read again and put
-- back: earlier texts of a comment, the trash for comments and files, and the
-- earlier descriptions of an issue that was merged into another one.

-- Every write locks its workspace first, so no write holds a table below, and an
-- index needs no `concurrently`, which a transaction cannot have.
lock table workspaces in access exclusive mode;

-- The texts that a comment had before. Who wrote one and when is in `changes`,
-- in the row that made the version, as for `description_versions`.
create table comment_versions (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  comment_id uuid not null,
  version integer not null,
  body text not null check (body <> ''),
  primary key (workspace_id, comment_id, version),
  foreign key (workspace_id, comment_id) references comments on delete cascade
);
call workspace_table('comment_versions');
call logged_table('comment_versions', id => 'comment_id');

-- Topos erases both 30 days after somebody deleted them, as it does an issue.
alter table comments add column trashed_at timestamptz;
-- squawk-ignore require-concurrent-index-creation
create index comments_trashed on comments (workspace_id, trashed_at) where trashed_at is not null;
alter table files add column trashed_at timestamptz;
-- squawk-ignore require-concurrent-index-creation
create index files_trashed on files (workspace_id, trashed_at) where trashed_at is not null;

-- As before, without the comments in the trash.
create or replace function issues_with(query tsquery)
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

-- A merge moves the texts of the issue that goes to the one that stays:
-- `issue_id` is the issue that holds a text now, and `merged_from` the one that
-- it was written for, whose log rows still say who wrote it. That issue is gone,
-- so this is not a reference.
alter table description_versions add column merged_from uuid;
alter table description_versions
  alter column object set expression as (coalesce(merged_from, issue_id, project_id));
-- Also for the end of an issue, which looks for its texts here.
-- squawk-ignore require-concurrent-index-creation
create index description_versions_issue on description_versions (workspace_id, issue_id)
  where issue_id is not null;

-- A merge moves the numbers of the issue that goes too, and `merged_from` is the
-- issue that had one: so a key of it leads to its own texts.
alter table issue_numbers add column merged_from uuid;
-- The log says whose a number was before an earlier merge. An issue could take a
-- number that way for itself, and then it is its own.
update issue_numbers n set merged_from = c.object_id
from changes c
where c.workspace_id = n.workspace_id and c.issue_id = n.issue_id
  and c.object = 'issue' and c.object_id <> c.issue_id
  and c.team_id = n.team_id and split_part(c.handle, '-', 2) = n.number::text
  and not exists (
    select from issues i
    where i.workspace_id = n.workspace_id and i.id = n.issue_id
      and i.team_id = n.team_id and i.number = n.number);

-- As before, but a part that moves is one of the object that it leaves.
create or replace function refuse_unlogged() returns trigger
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

-- A text is written with a log row of its `object`, moves with the merge that is
-- logged for the issue that goes, and ends with a log row of the issue or the
-- project that held it last.
drop trigger logged on description_versions;
create constraint trigger logged after insert or update on description_versions
  deferrable initially deferred for each row execute function refuse_unlogged('object', 'issue_id', 'merged_from');
create constraint trigger logged_move after update of issue_id, merged_from on description_versions
  deferrable initially deferred for each row
  when ((old.issue_id, old.merged_from) is distinct from (new.issue_id, new.merged_from))
  execute function refuse_unlogged('issue_id');
create constraint trigger logged_issue after delete on description_versions
  deferrable initially deferred for each row when (old.issue_id is not null)
  execute function refuse_unlogged('issue_id');
create constraint trigger logged_project after delete on description_versions
  deferrable initially deferred for each row when (old.project_id is not null)
  execute function refuse_unlogged('project_id');

-- Two more: an agent trashed the issue or the comment of a person, or a file of
-- theirs. The new constraint lets in all that the old one did, and it reads at
-- most 500 rows for each member.
-- squawk-ignore ban-drop-constraint
alter table notifications drop constraint notifications_reason_check;
-- squawk-ignore constraint-missing-not-valid
alter table notifications add constraint notifications_reason_check check (reason in (
  'mentioned', 'assigned', 'review', 'changed', 'commented', 'closed', 'trashed', 'file_trashed'));
