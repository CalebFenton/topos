-- Search by meaning reads whole texts, comments too, in passages of about 1,200
-- characters. Before, an issue had one vector, of its title and the start of
-- its description, and a comment had none.
--
-- `issue_vectors`, its triggers, `workspaces_with_unread_text` and
-- `forget_other_models` stay as they are, for the release that runs before this
-- one and after a rollback. It would never sleep if `workspaces_with_unread_text`
-- named a workspace for a passage, which it does not know how to read.

-- Every write locks its workspace first, so no write holds a table below.
lock table workspaces in access exclusive mode;

-- One row for each passage of a description or a comment, without its vector: a
-- search compares the bits of every passage of the workspace, and reads the
-- vectors of the nearest ones only.
create table passages (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  issue_id uuid not null,
  -- `null` for a passage of the description.
  comment_id uuid,
  -- The text that it is of.
  source_id uuid not null generated always as (coalesce(comment_id, issue_id)) stored,
  -- 0 is the head. Every text has one from the start, and the others come when
  -- the server has read the text.
  part integer not null default 0 check (part >= 0),
  -- Where it starts in the text, in characters from 0.
  at integer not null default 0,
  -- Of the head: one more with each change of the text. Of another part: the
  -- version that it was cut from.
  version integer not null default 1,
  -- The version that the vectors of the whole text are made from. `null` when
  -- there is none yet, or when the model is not today's.
  made_from integer,
  model text,
  -- The signs of the vector.
  bits bit(384),
  -- The head speaks for the whole text. A column of its own, for its statistics:
  -- see `issue_vectors`.
  unread boolean not null
    generated always as (part = 0 and made_from is distinct from version) stored,
  primary key (workspace_id, source_id, part),
  foreign key (workspace_id, issue_id) references issues on delete cascade,
  foreign key (workspace_id, comment_id) references comments on delete cascade,
  check ((model is null) = (bits is null)),
  check (made_from is null or model is not null)
);
create index passages_unread on passages (workspace_id) where unread;
create index passages_issue on passages (workspace_id, issue_id);
create index passages_comment on passages (workspace_id, comment_id) where comment_id is not null;
call workspace_table('passages');

create table passage_vectors (
  workspace_id uuid not null default current_workspace() references workspaces on delete cascade,
  source_id uuid not null,
  part integer not null,
  vector halfvec(384) not null,
  primary key (workspace_id, source_id, part),
  foreign key (workspace_id, source_id, part) references passages on delete cascade
);
call workspace_table('passage_vectors');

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
create trigger passages_new after insert on issues
  for each row execute function keep_issue_passages();
create trigger passages_changed after update on issues for each row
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
create trigger passages_kept after insert or update of body, issue_id, trashed_at on comments
  for each row execute function keep_comment_passages();

insert into passages (workspace_id, issue_id) select workspace_id, id from issues;
insert into passages (workspace_id, issue_id, comment_id)
  select workspace_id, issue_id, id from comments where trashed_at is null;

-- The work of the model spans workspaces: see `workspaces_with_unread_text`.
create function workspaces_with_unread_passages() returns table (id uuid, slug text)
language sql stable security definer set search_path = public, pg_temp
begin atomic
  select w.id, w.slug from workspaces w
  where exists (select from passages p where p.workspace_id = w.id and p.unread);
end;

create function forget_passages_of_other_models(today text) returns void
language sql security definer set search_path = public, pg_temp
begin atomic
  update passages set made_from = null where part = 0 and model <> today and made_from is not null;
end;
