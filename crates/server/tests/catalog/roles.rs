//! What the server, the analyst, and the functions of the owner may do.

use sqlx::PgPool;

use crate::{assert_exactly, names};

/// What a request may do as the owner, which no policy binds.
const RUNS_AS_THE_OWNER: [&str; 12] = [
    "authenticate_session",
    "authenticate_token",
    "github_secret",
    "invalidate_stale_model_embeddings",
    "list_user_workspaces",
    "list_workspaces",
    "request_code",
    "search_issue_text",
    "sign_in",
    "sign_out",
    "telemetry.prune",
    "workspaces_needing_embeddings",
];

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn security_definer_functions_and_role_acls_are_locked_down(owner: PgPool) {
    let definers = names(
        &owner,
        "select oid::regproc::text from pg_proc
         where pronamespace in ('public'::regnamespace, 'telemetry'::regnamespace) and prosecdef",
    );
    let what = "functions that run as the owner";
    assert_exactly(definers.await, &RUNS_AS_THE_OWNER, what);

    // A caller's own `search_path` could put another table in the place of the one it reads.
    let loose = names(
        &owner,
        "select p.oid::regproc::text from pg_proc p join pg_namespace n on n.oid = pronamespace
         where nspname in ('public', 'telemetry') and prosecdef and (
           proowner <> 'postgres'::regrole
           or proconfig is distinct from array[format('search_path=%s, pg_temp', nspname)]
           or proacl is null
           or exists (select from aclexplode(proacl)
                      where grantee not in (proowner, 'topos_app'::regrole)))",
    );
    assert_exactly(loose.await, &[], "functions of the owner that are open");

    let powers = names(
        &owner,
        "select rolname::text from pg_roles where rolname = 'topos_app' and (
           rolsuper or rolbypassrls or rolcreaterole or rolcreatedb or rolreplication
           or exists (select from pg_auth_members where member = pg_roles.oid))
         union all
         select relname::text from pg_class
         where relnamespace = 'public'::regnamespace and relowner = 'topos_app'::regrole
         union all
         -- No policy binds a `truncate`.
         select c.relname || ': ' || privilege from pg_class c
         cross join unnest('{select,insert,update,delete,truncate}'::text[]) privilege
         where c.relnamespace = 'public'::regnamespace and c.relkind in ('r', 'p', 'v', 'm')
           and has_table_privilege('topos_app', c.oid, privilege)
           and (privilege = 'truncate' or case c.relname
             when 'sessions' then true
             when 'sign_in_codes' then true
             when 'users' then privilege <> 'select'
             when '_sqlx_migrations' then privilege <> 'select'
             when 'workspaces' then privilege in ('insert', 'delete')
             else false end)",
    );
    assert_exactly(powers.await, &[], "what `topos_app` has too much of");
}

/// Every right that a role has on a table, or on some of its columns: `TABLE: PRIVILEGE`.
async fn rights(owner: &PgPool, role: &str) -> Vec<String> {
    let rights = "select c.oid::regclass || ': ' || privilege from pg_class c
         cross join unnest('{select,insert,update,delete,truncate,references,trigger,maintain}'::text[])
           privilege
         where c.relnamespace in ('public'::regnamespace, 'telemetry'::regnamespace)
           and c.relkind in ('r', 'p', 'v', 'm', 'f')
           and (has_table_privilege($1, c.oid, privilege)
             or case when privilege in ('select', 'insert', 'update', 'references')
                  then has_any_column_privilege($1, c.oid, privilege) end)";
    let rights = sqlx::query_scalar(rights).bind(role).fetch_all(owner);
    rights.await.unwrap()
}

/// A server that could read telemetry could show one workspace the requests of another.
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_server_only_inserts_telemetry(owner: PgPool) {
    let mut rights = rights(&owner, "topos_app").await;
    rights.retain(|right| right.starts_with("telemetry."));
    let inserts = ["telemetry.events: insert", "telemetry.requests: insert"];
    assert_exactly(rights, &inserts, "what `topos_app` may do with telemetry");

    let references = names(
        &owner,
        "select conname::text from pg_constraint
         where contype = 'f' and connamespace = 'telemetry'::regnamespace",
    );
    let what = "foreign keys, which wait for the lock of a workspace";
    assert_exactly(references.await, &[], what);
}

/// What `topos_analyst` reads in `public`. Not `users`, which has the email addresses.
const ANALYST_READS: [&str; 15] = [
    "changes",
    "comments",
    "cycles",
    "files",
    "issues",
    "labels",
    "links",
    "members",
    "milestones",
    "projects",
    "relations",
    "statuses",
    "teams",
    "views",
    "workspaces",
];

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_analyst_reads_only_what_has_no_secret(owner: PgPool) {
    let telemetry = ["telemetry.events", "telemetry.requests"];
    let expected = ANALYST_READS.iter().chain(&telemetry);
    let expected: Vec<_> = expected.map(|table| format!("{table}: select")).collect();
    let expected: Vec<_> = expected.iter().map(String::as_str).collect();
    let rights = rights(&owner, "topos_analyst").await;
    for secret in ["tokens", "sessions", "sign_in_codes", "github_connections"] {
        let has = rights.iter().find(|right| right.starts_with(secret));
        assert_eq!(has, None);
    }
    assert_exactly(rights, &expected, "the rights of `topos_analyst`");

    let policies = names(
        &owner,
        "select tablename::text from pg_policies
         where policyname = 'analyst_reads' and permissive = 'PERMISSIVE' and cmd = 'SELECT'
           and roles = '{topos_analyst}' and qual = 'true' and with_check is null",
    );
    let what = "tables with `analyst_reads`";
    assert_exactly(policies.await, &ANALYST_READS, what);

    let powers = names(
        &owner,
        "select rolname::text from pg_roles where rolname = 'topos_analyst' and (
           rolsuper or rolbypassrls or rolcreaterole or rolcreatedb or rolreplication
           or exists (select from pg_auth_members where member = pg_roles.oid))
         union all
         select relname::text from pg_class where relowner = 'topos_analyst'::regrole
         union all
         select nspname::text from pg_namespace
         where nspname in ('public', 'telemetry')
           and has_schema_privilege('topos_analyst', oid, 'create')
         union all
         select oid::regproc::text from pg_proc
         where prosecdef and has_function_privilege('topos_analyst', oid, 'execute')",
    );
    assert_exactly(powers.await, &[], "what `topos_analyst` has too much of");
}
