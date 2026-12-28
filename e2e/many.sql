-- Seed 100,000 issues across four teams (76% Done). Disables triggers via
-- replica mode so seeded rows bypass the change-log trigger.
begin;
select set_config('topos.workspace_id', (select id::text from workspaces), true);
set local session_replication_role = replica;

insert into users (id, email)
  select uuidv7(), 'person' || n || '@example.com' from generate_series(1, 7) n;
insert into members (id, username, name, role)
  select u.id, name, initcap(name) || ' Example', 'member'
  from users u
  join unnest('{ben,dana,eli,farah,gus,hana,ivo}'::text[]) with ordinality p(name, n)
    on u.email = 'person' || n || '@example.com';

with new as (
  insert into teams (id, key, name, default_status_id)
    select uuidv7(), key, name, uuidv7()
    from (values ('OPS', 'Operations'), ('WEB', 'Web'), ('DATA', 'Data')) t(key, name)
  returning id, key, default_status_id
), keys as (
  insert into team_keys (key, team_id) select key, id from new
)
insert into statuses (id, team_id, name, category, position, color, review)
  select case s.position when 0 then new.default_status_id else uuidv7() end,
         new.id, s.name, s.category, s.position, s.color, s.review
  from new, statuses s join teams t on t.id = s.team_id where t.key = 'ENG';

insert into issues (id, team_id, number, title, status_id, priority, assignee_id, created_by_user_id,
                    created_by_is_agent, created_by_client, created_at, updated_at)
  select uuidv7(at - now()), t.id, 1000 + n,
         w.what || ' ' || d.does || ' ' || o.moment,
         s.id,
         ('{urgent,high,high,medium,medium,medium,low,low,none,none}'::text[])[1 + i.h / 17 % 10],
         a.id, c.id, true, 'seed', at, at + interval '3 hours'
  from (select n, now() - (100000 - n) * interval '10 minutes' as at,
               abs(hashint4(n)) as h from generate_series(1, 100000) n) i
  join lateral (select id from teams order by key offset i.h % 4 limit 1) t on true
  join lateral (select id from statuses where team_id = t.id and position = case
      when i.h / 4 % 100 < 7 then 0 when i.h / 4 % 100 < 12 then 1 when i.h / 4 % 100 < 14 then 2
      when i.h / 4 % 100 < 15 then 3 when i.h / 4 % 100 < 91 then 4 else 5 end) s on true
  join lateral (select id from members order by username offset i.h / 400 % 8 limit 1) c on true
  left join lateral (select id from members where i.h / 3200 % 3 > 0
                     order by username offset i.h / 9600 % 8 limit 1) a on true
  cross join lateral (select ('{Login,The change log,A retry,The issue list,Search,The CLI,An import,A webhook}'
      ::text[])[1 + i.h / 7 % 8] as what) w
  cross join lateral (select ('{fails,is slow,drops a row,shows the old value,returns a 500,needs a test}'
      ::text[])[1 + i.h / 11 % 6] as does) d
  cross join lateral (select ('{after a deploy,on Safari,in the trash,on a slow network,during a restore}'
      ::text[])[1 + i.h / 13 % 5] as moment) o;

insert into issue_numbers (team_id, number, issue_id)
  select team_id, number, id from issues on conflict do nothing;
update teams t set last_issue_number = greatest(last_issue_number,
  (select max(number) from issues i where i.team_id = t.id));
-- Bump names_seq so a running server reloads cached teams and members.
update workspaces set seq = seq + 1, names_seq = seq + 1;
commit;
analyze;
