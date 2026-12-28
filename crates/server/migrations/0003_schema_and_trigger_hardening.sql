-- Closes gaps in the triggers and the checks of 0001. No column and no answer
-- of the API changes.
--
-- No server runs meanwhile: `scripts/production deploy` stops it first. So the
-- lock below keeps nobody waiting, and no client misses what goes.
-- squawk-ignore-file ban-drop-function, ban-drop-constraint, constraint-missing-not-valid
lock table workspaces in access exclusive mode;

-- The log ------------------------------------------------------------------

-- Runs at commit. The newest log row of a changed object is from this
-- transaction, or the write is refused. A part that moves is one of the object
-- that it leaves, and the object that it goes to has a new log row too: of its
-- own, or of another part of it. A merge writes a comment there, and every log
-- row of an issue or a part has the client read that whole issue again. The
-- arguments are those of `require_change_log`: the column with the object's id,
-- then the unlogged columns.
create or replace function require_change_row() returns trigger
language plpgsql as $$
declare
  unlogged text[] := tg_argv[1:];
  old_row jsonb := to_jsonb(coalesce(old, new));
  new_row jsonb := case tg_op when 'UPDATE' then to_jsonb(new) else old_row end;
  workspace uuid := (new_row ->> 'workspace_id')::uuid;
  logged_id uuid := (old_row ->> tg_argv[0])::uuid;
  new_id uuid := (new_row ->> tg_argv[0])::uuid;
begin
  if tg_op = 'UPDATE' and new_row - unlogged = old_row - unlogged then
    return null;
  end if;
  if (select c.txid from changes c where c.workspace_id = workspace and c.object_id = logged_id
      order by c.seq desc limit 1) is not distinct from pg_current_xact_id() then
    if new_id is not distinct from logged_id
      or (select c.txid from changes c where c.workspace_id = workspace and c.object_id = new_id
          order by c.seq desc limit 1) is not distinct from pg_current_xact_id()
      or (select c.txid from changes c where c.workspace_id = workspace and c.issue_id = new_id
          order by c.seq desc limit 1) is not distinct from pg_current_xact_id() then
      return null;
    end if;
    logged_id := new_id;
  end if;
  raise exception '% of %.% has no row in changes', lower(tg_op), tg_table_name, logged_id
    using hint = 'Record every changed row: WriteTx::record.';
end
$$;

-- Descriptions -------------------------------------------------------------

-- White space alone is no text. The server leaves it out (`description::whole`),
-- and `\s` holds no character that Rust does not count as white space.
-- `require_change_row` wants a row in `changes` for each change, and this is
-- none: an empty page was shown before, and is shown now.
alter table issues disable trigger require_change_row;
alter table projects disable trigger require_change_row;
update issues set description = null where description !~ '\S';
update projects set description = null where description !~ '\S';
alter table issues enable trigger require_change_row;
alter table projects enable trigger require_change_row;

alter table issues drop constraint chk_issues_description;
alter table issues add constraint chk_issues_description check (description ~ '\S');
alter table projects drop constraint chk_projects_description;
alter table projects add constraint chk_projects_description check (description ~ '\S');
alter table description_versions drop constraint chk_description_versions_description;
alter table description_versions
  add constraint chk_description_versions_description check (description ~ '\S');

-- Files --------------------------------------------------------------------

-- Notes the files that a text names. The argument is the column of the text.
-- Every text of an issue or a project was its description once, so its own row
-- is where to look. `referenced_file_ids` reads a link in capitals too, so the
-- triggers do.
create function keep_files() returns trigger
language plpgsql as $$
begin
  insert into file_uses (workspace_id, file_id, issue_id, project_id, comment_id)
    select new.workspace_id, named,
           case tg_table_name when 'issues' then new.id end,
           case tg_table_name when 'projects' then new.id end,
           case tg_table_name when 'comments' then new.id end
    from referenced_file_ids(new.workspace_id, to_jsonb(new) ->> tg_argv[0]) named
    on conflict do nothing;
  return null;
end
$$;

drop trigger keep_files on issues;
create trigger keep_files_of_new after insert on issues for each row
  when (new.description ilike '%/files/%') execute function keep_files('description');
create trigger keep_files_of_changed after update on issues for each row
  when (old.description is distinct from new.description and new.description ilike '%/files/%')
  execute function keep_files('description');

drop trigger keep_files on projects;
create trigger keep_files_of_new after insert on projects for each row
  when (new.description ilike '%/files/%') execute function keep_files('description');
create trigger keep_files_of_changed after update on projects for each row
  when (old.description is distinct from new.description and new.description ilike '%/files/%')
  execute function keep_files('description');

drop trigger keep_files on comments;
create trigger keep_files_of_new after insert on comments for each row
  when (new.body ilike '%/files/%') execute function keep_files('body');
create trigger keep_files_of_changed after update on comments for each row
  when (old.body is distinct from new.body and new.body ilike '%/files/%')
  execute function keep_files('body');

drop function keep_issue_files();
drop function keep_project_files();
drop function keep_comment_files();

-- The search ---------------------------------------------------------------

-- An update that leaves a comment as it was makes no work for the search.
-- `issue_id` too: a merge moves comments to an issue with another title.
drop trigger keep_words on comments;
create trigger keep_words_of_new after insert on comments
  for each row execute function keep_comment_words();
create trigger keep_words_of_changed after update on comments for each row
  when ((old.body, old.issue_id) is distinct from (new.body, new.issue_id))
  execute function keep_comment_words();

drop trigger keep_passages on comments;
create trigger keep_passages_of_new after insert on comments
  for each row execute function keep_comment_passages();
create trigger keep_passages_of_changed after update on comments for each row
  when ((old.body, old.issue_id, old.trashed_at)
        is distinct from (new.body, new.issue_id, new.trashed_at))
  execute function keep_comment_passages();

-- Followers ----------------------------------------------------------------

-- The members who follow an issue. Who created it and who has it are read from
-- the issue, so an ordinary write of an issue writes no row in `subscriptions`.
-- It runs as the caller, and names the workspace for one whom no policy binds:
-- a person has the same id in each of theirs.
create or replace function followers_of(issue uuid) returns table (user_id uuid)
language sql stable
begin atomic
  select m.id
  from issues i
  cross join lateral (
    select i.created_by_user_id as id union select i.assignee_id
    union select s.user_id from subscriptions s
    where s.workspace_id = i.workspace_id and s.issue_id = i.id and s.follows) f
  join members m on m.workspace_id = i.workspace_id and m.id = f.id and m.removed_at is null
  where i.id = followers_of.issue and not exists (
    select from subscriptions s
    where s.workspace_id = i.workspace_id and s.issue_id = i.id and s.user_id = f.id
      and not s.follows);
end;

-- Mail ---------------------------------------------------------------------

-- Email digests are opt-in: only sign-in codes and workspace invitations go out
-- by default.
alter table members alter column email_notifications set default false;
