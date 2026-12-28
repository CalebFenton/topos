//! Schema invariant tests enforcing RLS, cross-workspace FK isolation, and
//! change-log triggers.

use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, PgPool, Row as _};
use topos_api::{IssueRow, Parts};
use topos_server::store::workspace::{self, NewWorkspace};

/// Non-workspace tables (own RLS policy or no `topos_app` privileges).
const GLOBAL: [&str; 4] = ["sessions", "sign_in_codes", "users", "workspaces"];

/// Tables without the `require_change_row` trigger: per-user tables use `record_own`,
/// settings are admin-only, `files` logs its trash and erasure but no upload,
/// and `pull_requests` logs via its issue links.
const UNLOGGED: [&str; 19] = [
    "changes",
    "comment_words",
    "favorites",
    "file_uses",
    "files",
    "github_connections",
    "idempotency_keys",
    "invitations",
    "issue_numbers",
    "issue_words",
    "notifications",
    "passage_vectors",
    "passages",
    "pull_request_issues",
    "pull_requests",
    "subscriptions",
    "team_keys",
    "tokens",
    "usernames",
];

/// `*_id` columns without foreign keys, because rows outlive their targets.
const NOT_REFERENCES: [&str; 6] = [
    "changes.issue_id",
    "changes.object_id",
    "changes.previous_team_id",
    "changes.request_id",
    "changes.team_id",
    "idempotency_keys.credential_id",
];

/// Unique indexes not prefixed with `workspace_id` because tokens are looked up before workspace resolution.
const UNIQUE_EVERYWHERE: [&str; 1] = ["uq_tokens_secret_hash"];

async fn names(owner: &PgPool, query: &'static str) -> Vec<String> {
    sqlx::query_scalar(query).fetch_all(owner).await.unwrap()
}

/// A name in `expected` that is not found has to go from there, or it would hide the next fault.
#[track_caller]
fn assert_exactly(mut found: Vec<String>, expected: &[&str], what: &str) {
    found.sort_unstable();
    let mut expected = expected.to_vec();
    expected.sort_unstable();
    assert_eq!(found, expected, "{what}");
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn every_table_has_the_shape_that_keeps_workspaces_apart(owner: PgPool) {
    let without = names(
        &owner,
        "select relname::text from pg_class c
         where relnamespace = 'public'::regnamespace and relkind in ('r', 'p')
           and relname <> '_sqlx_migrations'
           and not exists (select from pg_attribute a
                           where a.attrelid = c.oid and a.attname = 'workspace_id')",
    );
    assert_exactly(without.await, &GLOBAL, "tables without workspace_id");

    let misshapen = names(
        &owner,
        "select c.relname || ' ' || fault from pg_class c
         join pg_attribute a on a.attrelid = c.oid and a.attname = 'workspace_id'
         cross join lateral (values
           ('may be null', not a.attnotnull),
           ('does not start the primary key', not exists (
             select from pg_constraint k
             where k.conrelid = c.oid and k.contype = 'p' and k.conkey[1] = a.attnum)),
           ('does not refer to workspaces', not exists (
             select from pg_constraint k
             where k.conrelid = c.oid and k.contype = 'f'
               and k.confrelid = 'workspaces'::regclass and k.conkey = array[a.attnum]))
         ) as rule(fault, is_broken)
         where c.relnamespace = 'public'::regnamespace and c.relkind in ('r', 'p') and is_broken",
    );
    assert_exactly(misshapen.await, &[], "tables whose workspace_id");

    let unprotected = names(
        &owner,
        "select relname::text from pg_class c
         where relnamespace = 'public'::regnamespace and relkind in ('r', 'p', 'v', 'm')
           and relname <> '_sqlx_migrations'
           and has_table_privilege('topos_app', c.oid, 'select, insert, update, delete')
           and not (relrowsecurity and exists (
             select from pg_policy p where p.polrelid = c.oid))",
    );
    assert_exactly(
        unprotected.await,
        &[],
        "tables without a policy: call enable_workspace_rls",
    );

    // Multiple permissive policies are OR'd in Postgres, so each table must have only this one.
    // The one of `users` has no condition on the workspace, because that of `members` holds in it.
    let other_policies = names(
        &owner,
        "select concat_ws(' ', tablename, permissive, cmd, roles,
                          regexp_replace(qual, '\\s+', ' ', 'g'), with_check)
         from pg_policies
         where permissive <> 'PERMISSIVE' or cmd <> 'ALL' or roles <> '{public}'
           or with_check is not null
           or qual <> '(workspace_id = ( SELECT current_workspace() AS current_workspace))'",
    );
    assert_exactly(
        other_policies.await,
        &[
            "users PERMISSIVE ALL {public} (EXISTS ( SELECT FROM members m WHERE (m.id = users.id)))",
            "workspaces PERMISSIVE ALL {public} (id = ( SELECT current_workspace() AS current_workspace))",
        ],
        "policies of another form",
    );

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
    assert_exactly(keys.await, &UNIQUE_EVERYWHERE, what);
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
    assert_exactly(plain.await, &[], "foreign keys without workspace_id");

    let loose = names(
        &owner,
        "select c.relname || '.' || a.attname from pg_attribute a
         join pg_class c on c.oid = a.attrelid
         where c.relnamespace = 'public'::regnamespace and c.relkind in ('r', 'p')
           and a.attname like '%\\_id'
           -- One that is generated is made from others that refer.
           and a.attgenerated = ''
           and not exists (select from pg_constraint k
                           where k.conrelid = c.oid and k.contype = 'f' and a.attnum = any(k.conkey))",
    );
    assert_exactly(loose.await, &NOT_REFERENCES, "ids without a foreign key");

    let unproven = names(
        &owner,
        "select conrelid::regclass || '.' || conname from pg_constraint
         where connamespace = 'public'::regnamespace and not (convalidated and conenforced)",
    );
    let what = "constraints that rows from before may break: `validate constraint`";
    assert_exactly(unproven.await, &[], what);
}

/// The log triggers that run for some rows only. Together they are for every deleted text, which
/// `chk_description_versions_owner` gives an issue or a project.
const CONDITIONAL: [&str; 3] = [
    "description_versions.require_change_row_of_issue",
    "description_versions.require_change_row_of_move",
    "description_versions.require_change_row_of_project",
];

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn every_table_that_a_client_holds_refuses_an_unlogged_change(owner: PgPool) {
    // Of `tgtype`: 1 is for each row, 4 insert, 8 delete, 16 update.
    let unlogged = names(
        &owner,
        "select c.relname::text from pg_class c
         join pg_attribute a on a.attrelid = c.oid and a.attname = 'workspace_id'
         where c.relnamespace = 'public'::regnamespace and c.relkind in ('r', 'p')
           and (select bit_or(t.tgtype) from pg_trigger t
                where t.tgrelid = c.oid and t.tgfoid = 'require_change_row()'::regprocedure
                  and t.tgtype & 1 = 1 and t.tgenabled = 'O' and t.tgdeferrable
                  and t.tginitdeferred) & 28 is distinct from 28",
    );
    let what = "tables without the log trigger: call require_change_log";
    assert_exactly(unlogged.await, &UNLOGGED, what);

    let conditional = names(
        &owner,
        "select tgrelid::regclass || '.' || tgname from pg_trigger
         where tgfoid = 'require_change_row()'::regprocedure
           and (tgqual is not null or tgattr::text <> '')",
    );
    let what = "log triggers with a condition";
    assert_exactly(conditional.await, &CONDITIONAL, what);

    let unknown = names(
        &owner,
        "select tgrelid::regclass || '.' || name from pg_trigger
         cross join unnest(string_to_array(encode(tgargs, 'escape'), '\\000')) name
         where tgfoid = 'require_change_row()'::regprocedure and name <> ''
           and not exists (select from pg_attribute where attrelid = tgrelid and attname = name)",
    );
    assert_exactly(unknown.await, &[], "arguments that name no column");
}

/// Foreign keys to members, users and teams, which nothing deletes: Postgres never looks for the
/// rows that refer to one.
const UNINDEXED_FOREIGN_KEYS: [&str; 16] = [
    "fk_changes_members",
    "fk_comment_versions_members",
    "fk_comments_members_created_by",
    "fk_comments_members_edited_by",
    "fk_description_versions_members",
    "fk_files_members",
    "fk_invitations_members",
    "fk_issues_members_created_by",
    "fk_issues_members_read_by",
    "fk_links_members",
    "fk_members_users",
    "fk_notifications_members_created_by",
    "fk_project_teams_teams",
    "fk_projects_members_created_by",
    "fk_projects_members_lead",
    "fk_subscriptions_members",
];

/// A delete looks for the rows that refer to it, once for each foreign key.
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn every_foreign_key_has_an_index_serving_its_lookup(owner: PgPool) {
    // An index serves when its first columns are those of the key, or when it is unique on some of
    // them. A partial one serves when all it leaves out are the rows without a reference.
    let unindexed = names(
        &owner,
        "with keys as (
           select k.conname::text as name, k.conrelid, k.conkey,
                  array(select a.attnum from pg_attribute a
                        where a.attrelid = k.conrelid and a.attnum = any(k.conkey)
                          and (a.attname <> 'workspace_id' or cardinality(k.conkey) = 1)) as own,
                  array(select format('(%I IS NOT NULL)', a.attname) from pg_attribute a
                        where a.attrelid = k.conrelid and a.attnum = any(k.conkey)) as present
           from pg_constraint k
           where k.contype = 'f' and k.connamespace = 'public'::regnamespace
         )
         select name from keys k where not exists (
           select from pg_index x
           join pg_class i on i.oid = x.indexrelid
           join pg_am m on m.oid = i.relam and m.amname = 'btree'
           cross join lateral (
             select array_agg(c.attnum order by c.place) as columns,
                    min(c.place) filter (where c.attnum <> all(k.conkey)) as first_other
             from unnest(x.indkey::int2[]) with ordinality as c(attnum, place)
             where c.place <= x.indnkeyatts) c
           where x.indrelid = k.conrelid and x.indisvalid
             and (x.indpred is null or pg_get_expr(x.indpred, x.indrelid) = any(k.present))
             and (k.own <@ c.columns[:coalesce(c.first_other - 1, x.indnkeyatts)]
                  or x.indisunique and c.columns <@ k.conkey))",
    );
    let what = "foreign keys without an index";
    assert_exactly(unindexed.await, &UNINDEXED_FOREIGN_KEYS, what);
}

/// Under a row-level policy, Postgres uses a comparison with an index only when its operator is
/// leakproof. One that is not would turn a lookup by key into a scan of the workspace.
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn every_rls_key_column_has_a_leakproof_equality(owner: PgPool) {
    let leaky = names(
        &owner,
        "select format('%s, column %s (%s)', i.indexrelid::regclass, k.place, p.proname)
         from pg_index i
         join pg_class t on t.oid = i.indrelid and t.relrowsecurity
         cross join lateral unnest(i.indclass::oid[]) with ordinality as k(opclass, place)
         join pg_opclass oc on oc.oid = k.opclass
         join pg_amop am on am.amopfamily = oc.opcfamily
           and am.amoplefttype = oc.opcintype and am.amoprighttype = oc.opcintype
           and am.amopstrategy = 3
           and am.amopmethod = (select oid from pg_am where amname = 'btree')
         join pg_operator o on o.oid = am.amopopr
         join pg_proc p on p.oid = o.oprcode
         where not p.proleakproof",
    );
    assert_exactly(leaky.await, &[], "key columns that leak");
}

/// What a request may do as the owner, which no policy binds.
const RUNS_AS_THE_OWNER: [&str; 11] = [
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
    "workspaces_needing_embeddings",
];

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn security_definer_functions_and_role_acls_are_locked_down(owner: PgPool) {
    let definers = "select proname::text from pg_proc
         where pronamespace = 'public'::regnamespace and prosecdef order by 1";
    assert_eq!(names(&owner, definers).await, RUNS_AS_THE_OWNER);

    // A caller's own `search_path` could put another table in the place of the one it reads.
    let loose = names(
        &owner,
        "select proname::text from pg_proc
         where pronamespace = 'public'::regnamespace and prosecdef and (
           proowner <> 'postgres'::regrole
           or proconfig is distinct from '{\"search_path=public, pg_temp\"}'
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

/// `issues` is read with `to_json` and written with `jsonb_populate_recordset`: a column that
/// `IssueRow` lacks would never be written, and a field without a column would be dropped.
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_issue_row_has_a_field_for_each_column(owner: PgPool) {
    let id = "00000000-0000-7000-8000-000000000001";
    let at = "2026-12-28T00:00:00Z";
    let row = json!({
        "id": id, "team_id": id, "number": 1, "title": "x", "description_version": 1,
        "status_id": id, "priority": "none", "rank": 1, "created_by_is_agent": false,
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
         call enable_workspace_rls('parts');
         call require_change_log('parts', id => 'issue_id')",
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
           insert into changes (seq, created_at, actor_is_agent, actor_client, object, object_id, op, changed)
           values (99, now(), false, 'test', 'issue', '{issue}', 'update', '{{}}'))
         {part}"
    );
    assert_eq!(in_workspace(&server, &one, &logged).await.unwrap(), 1);
}

#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn an_earlier_text_moves_only_with_log_rows_of_both_issues(owner: PgPool) {
    let (server, [one, _]) = two_workspaces(&owner).await;
    let [goes, stays] = [1, 2].map(|n| format!("00000000-0000-7000-8000-00000000000{n}"));
    // Without the triggers and the references: a team and its statuses do not matter here.
    let before = format!(
        "begin; set local session_replication_role = replica;
         insert into issues (workspace_id, id, team_id, number, title, status_id, priority,
                             created_by_is_agent, created_by_client, created_at, updated_at)
           select '{one}', id::uuid, uuidv7(), 1, 'x', uuidv7(), 'none', true, 'test', now(), now()
           from unnest(array['{goes}', '{stays}']) id;
         insert into description_versions (workspace_id, issue_id, version, description,
                                           created_by_is_agent, created_by_client, created_at)
           values ('{one}', '{goes}', 1, 'x', true, 'test', now());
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
    // Of an issue itself, or of a comment on it.
    let with_rows_of = |issues: &str, comments_on: &str| {
        format!(
            "with log as (
               insert into changes (seq, created_at, actor_is_agent, actor_client, object,
                                    object_id, issue_id, op, changed)
               select 98 + row_number() over (), now(), false, 'test', object, id, issue, 'update', '{{}}'
               from (select 'issue', id, id from unnest('{{{issues}}}'::uuid[]) id
                     union all select 'comment', uuidv7(), id
                     from unnest('{{{comments_on}}}'::uuid[]) id) as c(object, id, issue))
             {moves}"
        )
    };
    for unlogged in [
        moves.clone(),
        with_rows_of(&goes, ""),
        with_rows_of(&stays, &goes),
    ] {
        let error = in_workspace(&server, &one, &unlogged).await.unwrap_err();
        assert!(
            error.to_string().contains("has no row in changes"),
            "{error}"
        );
    }
    // A merge writes a comment on the issue that stays.
    let logged = with_rows_of(&goes, &stays);
    assert_eq!(in_workspace(&server, &one, &logged).await.unwrap(), 1);
}

/// A person is the same user in each of their workspaces, and no policy binds the owner.
#[sqlx::test(migrator = "topos_server::store::MIGRATOR")]
async fn the_followers_of_an_issue_are_members_of_its_workspace(owner: PgPool) {
    let (_, [one, two]) = two_workspaces(&owner).await;
    let in_both = format!(
        "begin; set local session_replication_role = replica;
         insert into members (workspace_id, id, username, name, role)
           select '{two}', id, 'guest', 'Guest', 'member' from members where workspace_id = '{one}';
         insert into issues (workspace_id, id, team_id, number, title, status_id, priority,
                             created_by_user_id, created_by_is_agent, created_by_client,
                             created_at, updated_at)
           select '{one}', uuidv7(), uuidv7(), 1, 'x', uuidv7(), 'none', id, false, 'test', now(), now()
           from members where workspace_id = '{one}';
         commit"
    );
    sqlx::raw_sql(AssertSqlSafe(in_both))
        .execute(&owner)
        .await
        .unwrap();
    let followers = "select f.user_id::text from issues i cross join lateral followers_of(i.id) f";
    assert_eq!(names(&owner, followers).await.len(), 1);
}
