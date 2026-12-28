//! Schema invariant tests enforcing RLS, cross-workspace FK isolation, and
//! change-log triggers.

use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, PgPool, Row as _};
use topos_api::{IssueRow, Parts};
use topos_server::store::workspace::{self, NewWorkspace};

/// Non-workspace tables (own RLS policy or no `topos_app` privileges).
const GLOBAL: [&str; 4] = ["sessions", "sign_in_codes", "users", "workspaces"];

/// Tables without the `logged` trigger: per-user tables use `record_own`,
/// settings are admin-only, `files` logs its trash and erasure but no upload,
/// and `pull_requests` logs via its issue links.
const UNLOGGED: [&str; 20] = [
    "changes",
    "comment_words",
    "favorites",
    "file_uses",
    "files",
    "github",
    "idempotency_keys",
    "invitations",
    "issue_numbers",
    "issue_vectors",
    "issue_words",
    "notifications",
    "passage_vectors",
    "passages",
    "pull_requests",
    "subscriptions",
    "team_keys",
    "tokens",
    "usernames",
    "webhooks",
];

/// UUID `*_id` columns intentionally without foreign keys because rows outlive their targets, or
/// because the column is generated from others that have them (`passages.source_id`).
const NOT_REFERENCES: [&str; 5] = [
    "changes.issue_id",
    "changes.object_id",
    "changes.team_id",
    "idempotency_keys.credential_id",
    "passages.source_id",
];

/// Unique indexes not prefixed with `workspace_id` because tokens are looked up before workspace resolution.
const UNIQUE_EVERYWHERE: [&str; 1] = ["tokens_secret_hash_key"];

async fn names(owner: &PgPool, query: &'static str) -> Vec<String> {
    sqlx::query_scalar(query).fetch_all(owner).await.unwrap()
}

#[track_caller]
fn assert_only(found: &[String], allowed: &[&str], what: &str) {
    let unexpected: Vec<_> = found
        .iter()
        .filter(|name| !allowed.contains(&name.as_str()))
        .collect();
    assert!(unexpected.is_empty(), "{what}: {unexpected:?}");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn every_table_has_the_shape_that_keeps_workspaces_apart(owner: PgPool) {
    let without = names(
        &owner,
        "select relname::text from pg_class c
         where relnamespace = 'public'::regnamespace and relkind = 'r'
           and relname <> '_sqlx_migrations'
           and not exists (select from pg_attribute a
                           where a.attrelid = c.oid and a.attname = 'workspace_id')",
    );
    assert_only(&without.await, &GLOBAL, "tables without workspace_id");

    let unprotected = names(
        &owner,
        "select relname::text from pg_class c
         where relnamespace = 'public'::regnamespace and relkind in ('r', 'p', 'v', 'm')
           and relname <> '_sqlx_migrations'
           and has_table_privilege('topos_app', c.oid, 'select, insert, update, delete')
           and not (relrowsecurity and exists (
             select from pg_policy p where p.polrelid = c.oid))",
    );
    assert_only(
        &unprotected.await,
        &[],
        "tables without a policy: call workspace_table",
    );

    // Multiple permissive policies are OR'd in Postgres, so each table must have only this one.
    let other_policies = names(
        &owner,
        "select tablename || ': ' || qual from pg_policies
         where tablename not in ('users', 'workspaces') and (
           cmd <> 'ALL' or with_check is not null
           or qual <> '(workspace_id = ( SELECT current_workspace() AS current_workspace))')",
    );
    assert_only(&other_policies.await, &[], "policies of another form");

    let keys = names(
        &owner,
        "select i.relname::text from pg_index x
         join pg_class i on i.oid = x.indexrelid
         join pg_class t on t.oid = x.indrelid
         join pg_attribute a on a.attrelid = t.oid and a.attname = 'workspace_id'
         where t.relnamespace = 'public'::regnamespace and x.indisunique
           and x.indkey[0] <> a.attnum",
    );
    let what = "unique indexes that do not start with workspace_id";
    assert_only(&keys.await, &UNIQUE_EVERYWHERE, what);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn every_reference_stays_in_its_workspace(owner: PgPool) {
    // Postgres evaluates foreign keys without RLS, so the FK itself must include `workspace_id`.
    let plain = names(
        &owner,
        "select conrelid::regclass || '.' || conname from pg_constraint k
         where contype = 'f'
           and exists (select from pg_attribute where attrelid = confrelid and attname = 'workspace_id')
           and not exists (
             select from unnest(conkey, confkey) as pair(mine, theirs)
             join pg_attribute a on a.attrelid = conrelid and a.attnum = mine
             join pg_attribute b on b.attrelid = confrelid and b.attnum = theirs
             where a.attname = 'workspace_id' and b.attname = 'workspace_id')",
    );
    assert_only(&plain.await, &[], "foreign keys without workspace_id");

    let loose = names(
        &owner,
        "select c.relname || '.' || a.attname from pg_attribute a
         join pg_class c on c.oid = a.attrelid
         where c.relnamespace = 'public'::regnamespace and c.relkind = 'r'
           and a.attname like '%\\_id' and a.atttypid = 'uuid'::regtype
           and not exists (select from pg_constraint k
                           where k.conrelid = c.oid and k.contype = 'f' and a.attnum = any(k.conkey))",
    );
    assert_only(&loose.await, &NOT_REFERENCES, "ids without a foreign key");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn every_table_that_a_client_holds_refuses_an_unlogged_change(owner: PgPool) {
    let unlogged = names(
        &owner,
        "select relname::text from pg_class c
         where relnamespace = 'public'::regnamespace and relkind = 'r'
           and relname not in ('_sqlx_migrations', 'sessions', 'sign_in_codes', 'users', 'workspaces')
           and not exists (select from pg_trigger t
                           where t.tgrelid = c.oid and t.tgname = 'logged' and t.tgenabled = 'O'
                             and t.tgdeferrable and t.tginitdeferred)",
    );
    let what = "tables without the log trigger: call logged_table";
    assert_only(&unlogged.await, &UNLOGGED, what);
}

/// `issues` is read with `to_json` and written with `jsonb_populate_recordset`: a column that
/// `IssueRow` lacks would never be written, and a field without a column would be dropped.
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_row_has_a_field_for_each_column(owner: PgPool) {
    let id = "00000000-0000-7000-8000-000000000001";
    let at = "2026-12-28T00:00:00Z";
    let row = json!({
        "id": id, "team_id": id, "number": 1, "title": "x", "description_version": 1,
        "status_id": id, "priority": "none", "rank": 1, "created_by_agent": false,
        "created_by_client": "test", "created_at": at, "updated_at": at, "read_current": false
    });
    let row = IssueRow {
        // From other tables, and left out when they are empty.
        parts: Parts::default(),
        ..serde_json::from_value(row).unwrap()
    };
    let Value::Object(row) = json!(row) else {
        panic!("a row is an object");
    };
    let mut fields: Vec<_> = row.keys().cloned().collect();
    fields.sort_unstable();
    let mut columns = names(
        &owner,
        "select column_name::text from information_schema.columns
         where table_schema = 'public' and table_name = 'issues'
           and column_name <> 'workspace_id'",
    )
    .await;
    columns.sort_unstable();
    assert_eq!(fields, columns);
}

async fn two_workspaces(owner: &PgPool) -> (PgPool, [String; 2]) {
    for slug in ["one", "two"] {
        let new = NewWorkspace {
            slug: slug.to_owned(),
            name: slug.to_owned(),
            email: format!("{slug}@topos.test"),
            username: slug.to_owned(),
            person: slug.to_owned(),
            token: "test".to_owned(),
            agent: false,
        };
        workspace::create(owner, new).await.unwrap();
    }
    let ids = names(owner, "select id::text from workspaces order by slug").await;
    let login = owner.connect_options();
    let login = login
        .as_ref()
        .clone()
        .username("topos_app")
        .password("topos");
    let server = PgPool::connect_with(login).await.unwrap();
    (server, ids.try_into().unwrap())
}

async fn in_workspace(server: &PgPool, workspace: &str, sql: &str) -> Result<i64, sqlx::Error> {
    let begin = format!("begin; set local topos.workspace_id = '{workspace}'");
    let mut tx = server.begin_with(AssertSqlSafe(begin)).await?;
    let row = sqlx::query(AssertSqlSafe(sql.to_owned()))
        .fetch_optional(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(row.map_or(0, |row| row.get(0)))
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_query_without_a_where_sees_one_workspace(owner: PgPool) {
    let (server, [one, two]) = two_workspaces(&owner).await;

    for table in ["members", "tokens", "changes", "users", "workspaces"] {
        let count = format!("select count(*) from {table}");
        let all: i64 = sqlx::query_scalar(AssertSqlSafe(count.clone()))
            .fetch_one(&owner)
            .await
            .unwrap();
        let mine = in_workspace(&server, &one, &count).await.unwrap();
        assert_eq!(mine * 2, all, "{table}");
    }

    // Unset `topos.workspace_id` must fail both on a fresh connection and after reuse.
    for _ in 0..2 {
        let unset = sqlx::query("select count(*) from members")
            .fetch_one(&server)
            .await;
        assert!(unset.is_err());
        in_workspace(&server, &one, "select count(*) from members")
            .await
            .unwrap();
    }

    let foreign = format!(
        "insert into labels (workspace_id, id, name, color)
         values ('{two}', gen_random_uuid(), 'x', '#000000') returning 1::bigint"
    );
    let error = in_workspace(&server, &one, &foreign)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("row-level security"), "{error}");

    let escape = in_workspace(
        &server,
        &one,
        "alter table members disable row level security",
    )
    .await;
    assert!(escape.is_err());
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_write_without_a_log_row_does_not_commit(owner: PgPool) {
    let (server, [one, _]) = two_workspaces(&owner).await;
    let label = "insert into labels (id, name, color) values (gen_random_uuid(), 'x', '#000000')";
    for sql in [
        label,
        "update members set name = 'someone else'",
        "delete from members",
    ] {
        let sql = format!("{sql} returning 1::bigint");
        // `delete from members` hits the `tokens` FK first; without tokens it hits the log trigger.
        let error = in_workspace(&server, &one, &sql)
            .await
            .unwrap_err()
            .to_string();
        let refused = error.contains("has no row in changes") || error.contains("foreign key");
        assert!(refused, "{sql}: {error}");
    }
    let same = "update members set name = name returning 1::bigint";
    assert_eq!(in_workspace(&server, &one, same).await.unwrap(), 1);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn a_part_does_not_commit_without_a_log_row_of_its_object(owner: PgPool) {
    let (server, [one, _]) = two_workspaces(&owner).await;
    sqlx::raw_sql(
        "create table parts (
           workspace_id uuid not null default current_workspace() references workspaces,
           issue_id uuid not null,
           primary key (workspace_id, issue_id));
         call workspace_table('parts');
         call logged_table('parts', id => 'issue_id')",
    )
    .execute(&owner)
    .await
    .unwrap();
    let issue = "00000000-0000-7000-8000-000000000001";
    let part = format!("insert into parts (issue_id) values ('{issue}') returning 1::bigint");
    let error = in_workspace(&server, &one, &part).await.unwrap_err();
    assert!(error.to_string().contains("has no row in changes"));
    let logged = format!(
        "with log as (
           insert into changes (seq, at, agent, client, object, object_id, op, changed)
           values (99, now(), false, 'test', 'issue', '{issue}', 'update', '{{}}'))
         {part}"
    );
    assert_eq!(in_workspace(&server, &one, &logged).await.unwrap(), 1);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_earlier_text_moves_only_with_a_log_row_of_the_issue_it_leaves(owner: PgPool) {
    let (server, [one, _]) = two_workspaces(&owner).await;
    let [goes, stays] = [1, 2].map(|n| format!("00000000-0000-7000-8000-00000000000{n}"));
    // Without the triggers and the references: a team and its statuses do not matter here.
    let before = format!(
        "begin; set local session_replication_role = replica;
         insert into issues (workspace_id, id, team_id, number, title, status_id, priority,
                             created_by_agent, created_by_client, created_at, updated_at)
           select '{one}', id::uuid, uuidv7(), 1, 'x', uuidv7(), 'none', true, 'test', now(), now()
           from unnest(array['{goes}', '{stays}']) id;
         insert into description_versions (workspace_id, issue_id, version, description)
           values ('{one}', '{goes}', 1, 'x');
         commit"
    );
    sqlx::raw_sql(AssertSqlSafe(before))
        .execute(&owner)
        .await
        .unwrap();
    let moves = format!(
        "update description_versions set issue_id = '{stays}', merged_from = '{goes}'
         returning 1::bigint"
    );
    let with_a_row_of = |issue: &str, seq: i32| {
        format!(
            "with log as (
               insert into changes (seq, at, agent, client, object, object_id, op, changed)
               values ({seq}, now(), false, 'test', 'issue', '{issue}', 'delete', '{{}}'))
             {moves}"
        )
    };
    for unlogged in [moves.clone(), with_a_row_of(&stays, 98)] {
        let error = in_workspace(&server, &one, &unlogged).await.unwrap_err();
        assert!(
            error.to_string().contains("has no row in changes"),
            "{error}"
        );
    }
    let logged = with_a_row_of(&goes, 99);
    assert_eq!(in_workspace(&server, &one, &logged).await.unwrap(), 1);
}
