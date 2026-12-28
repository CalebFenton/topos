//! What a migration does to the rows that are there already.

use std::borrow::Cow;

use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::migrate::Migrator;
use topos_server::store::MIGRATOR;

/// As the release before `0002` wrote them.
const ROWS: &str = r#"
insert into workspaces (id, slug, name, seq)
values ('0193a7c2-0000-7000-8000-000000000001', 'acme', 'Acme', 4);
select set_config('topos.workspace_id', '0193a7c2-0000-7000-8000-000000000001', true);
insert into views (id, name, filter, sort, group_by, layout) values
  ('0193a7c2-0000-7000-8000-000000000002', 'By steps', 'due_date', '-updated', 'steps', 'board'),
  ('0193a7c2-0000-7000-8000-000000000003', 'By status', '', '-updated', 'status', 'list');
insert into changes (seq, created_at, actor_is_agent, actor_client, object, object_id, op, changed)
values
  (1, now(), true, 'old', 'view', '0193a7c2-0000-7000-8000-000000000002', 'create',
   '{"name":{"from":null,"to":"steps"},"group_by":{"from":null,"to":"steps"}}'),
  (2, now(), true, 'old', 'view', '0193a7c2-0000-7000-8000-000000000003', 'create',
   '{"name":{"from":null,"to":"group_by"},"group_by":{"from":"steps","to":"status"}}'),
  (3, now(), true, 'old', 'team', '0193a7c2-0000-7000-8000-000000000004', 'update',
   '{"cycles":{"from":null,"to":{"length_weeks":2,"starts_on":"2026-12-21","ahead":[{"ends_on":null}]}},"default_status":{"from":"in_review","to":"Todo"}}'),
  (4, now(), true, 'old', 'issue', '0193a7c2-0000-7000-8000-000000000005', 'update',
   '{"title":{"from":"due_date","to":"{\"due_date\":1}"},"blocked_by":{"from":[],"to":["ENG-2"]}}');
"#;

/// Runs the first `count` migrations, writes `rows`, and runs the others.
async fn migrate_with(owner: &PgPool, count: usize, rows: &'static str) {
    let first = Migrator {
        migrations: Cow::Borrowed(&MIGRATOR.migrations[..count]),
        ..Migrator::DEFAULT
    };
    first.run(owner).await.unwrap();
    let mut tx = owner.begin().await.unwrap();
    sqlx::raw_sql(rows).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    MIGRATOR.run(owner).await.unwrap();
}

#[sqlx::test(migrations = false)]
async fn a_description_of_white_space_alone_becomes_none(owner: PgPool) {
    let rows = r"
        set local session_replication_role = replica;
        insert into workspaces (id, slug, name)
        values ('0193a7c2-0000-7000-8000-000000000001', 'acme', 'Acme');
        select set_config('topos.workspace_id', '0193a7c2-0000-7000-8000-000000000001', true);
        insert into issues (id, team_id, number, title, description, status_id, priority,
                            created_by_is_agent, created_by_client, created_at, updated_at)
          select uuidv7(), uuidv7(), number, 'x', text, uuidv7(), 'none', true, 'test', now(), now()
          from (values (1, E' \n\t'), (2, ' x '), (3, null)) as given(number, text);
        insert into projects (id, name, description, description_version, status,
                              created_by_is_agent, created_by_client, created_at, updated_at)
        values (uuidv7(), 'Login', E'\u2003', 1, 'started', true, 'test', now(), now());
    ";
    migrate_with(&owner, 2, rows).await;
    let texts = "select description from issues union all select description from projects
                 order by 1 nulls last";
    let texts = sqlx::query_scalar::<_, Option<String>>(texts).fetch_all(&owner);
    assert_eq!(
        texts.await.unwrap(),
        [Some(" x ".to_owned()), None, None, None]
    );
}

#[sqlx::test(migrations = false)]
async fn the_log_and_the_views_get_the_names_in_camel_case(owner: PgPool) {
    migrate_with(&owner, 1, ROWS).await;

    let log = sqlx::query_scalar::<_, Value>("select changed from changes order by seq");
    let log = log.fetch_all(&owner).await.unwrap();
    // The names of fields change, and no value does, not even one that looks like a name.
    assert_eq!(
        log,
        [
            json!({ "name": { "from": null, "to": "steps" },
                    "groupBy": { "from": null, "to": "workflow" } }),
            json!({ "name": { "from": null, "to": "group_by" },
                    "groupBy": { "from": "workflow", "to": "status" } }),
            json!({ "cycles": { "from": null, "to": {
                        "lengthWeeks": 2, "startsOn": "2026-12-21", "ahead": [{ "endsOn": null }] } },
                    "defaultStatus": { "from": "in_review", "to": "Todo" } }),
            json!({ "title": { "from": "due_date", "to": "{\"due_date\":1}" },
                    "blockedBy": { "from": [], "to": ["ENG-2"] } }),
        ]
    );
    let views =
        sqlx::query_as::<_, (String, String)>("select filter, group_by from views order by id");
    let views = views.fetch_all(&owner).await.unwrap();
    let kept = |filter: &str, group: &str| (filter.to_owned(), group.to_owned());
    assert_eq!(views, [kept("due_date", "workflow"), kept("", "status")]);
}
