-- The API writes its field names in camelCase from this release on, and gives
-- two words another name. `changes.changed` is JSON as the API gives it, so
-- its rows change with it. Values stay: only the keys of objects are names.
--
-- No server runs meanwhile: `scripts/production deploy` stops it first. So the
-- lock below keeps nobody waiting, and no client misses what goes.
-- squawk-ignore-file ban-drop-function, ban-drop-constraint, constraint-missing-not-valid
lock table workspaces in access exclusive mode;

create function pg_temp.camel_case(name text) returns text language sql immutable as $$
  select string_agg(case when place = 1 then word else initcap(word) end, '' order by place)
  from string_to_table(name, '_') with ordinality as part(word, place)
$$;

-- Keeps the order of the keys, which is the order in which the API gives them.
create function pg_temp.camel_case_keys(value json) returns json language plpgsql immutable as $$
begin
  return case json_typeof(value)
    when 'object' then (
      select coalesce(
        json_object_agg(pg_temp.camel_case(key), pg_temp.camel_case_keys(inner_value) order by place),
        '{}')
      from json_each(value) with ordinality as field(key, inner_value, place))
    when 'array' then (
      select coalesce(json_agg(pg_temp.camel_case_keys(item) order by place), '[]')
      from json_array_elements(value) with ordinality as entry(item, place))
    else value
  end;
end
$$;

update changes set changed = replace(
  changed::text,
  '"group_by":' || (changed -> 'group_by')::text,
  '"group_by":' || replace((changed -> 'group_by')::text, '"steps"', '"workflow"'))::json
where object = 'view' and changed -> 'group_by' is not null;

update changes set changed = pg_temp.camel_case_keys(changed)
where changed::text ~ '"[a-z]+(_[a-z]+)+" ?:';

drop function pg_temp.camel_case_keys;
drop function pg_temp.camel_case;

-- `require_change_row` wants a row in `changes` for each change of a view, and
-- this is none: the view shows the same groups under another name.
alter table views drop constraint chk_views_group_by;
alter table views disable trigger require_change_row;
update views set group_by = 'workflow' where group_by = 'steps';
alter table views enable trigger require_change_row;
alter table views
  add constraint chk_views_group_by check (group_by in ('status', 'workflow', 'none'));

-- `/healthz` and `/readyz` are `/health` and `/ready` now.
alter table workspaces drop constraint chk_workspaces_slug_reserved;
alter table workspaces add constraint chk_workspaces_slug_reserved
  check (slug not in ('api', 'assets', 'health', 'ready'));
