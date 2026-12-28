//! Rules for the schema and the queries that need no database: they read
//! `schema.generated.sql` and `.sqlx/`, which `mise run sqlx-prepare` writes.

use std::fs;
use std::path::Path;

use serde_json::Value;

/// Without the comments, which name objects too.
fn without_comments(sql: &str) -> String {
    let lines = sql.lines();
    let lines = lines.filter(|line| !line.trim_start().starts_with("--"));
    lines.collect::<Vec<_>>().join("\n")
}

/// Whether the text ends inside a function body in `$$`, or in `$tag$` as `pg_dump` writes one
/// that has a `$$` of its own.
fn ends_in_a_body(text: &str) -> bool {
    let Some((_, quoted)) = text.split_once(" AS $") else {
        return false;
    };
    let (tag, body) = quoted.split_once('$').unwrap_or_default();
    !body.contains(&format!("${tag}$"))
}

/// The statements of a dump, where an empty line follows each one.
fn statements(dump: &str) -> Vec<String> {
    let mut statements = Vec::<String>::new();
    for part in without_comments(dump).split(";\n\n") {
        match statements.last_mut().filter(|last| ends_in_a_body(last)) {
            Some(last) => last.extend([";\n\n", part]),
            None => statements.push(part.trim().to_owned()),
        }
    }
    statements.retain(|statement| !statement.is_empty());
    statements
}

/// The text after `keyword`, for each time that a statement has it.
fn after<'a>(statements: &'a [String], keyword: &'a str) -> impl Iterator<Item = &'a str> {
    let statements = statements.iter();
    statements.flat_map(move |statement| statement.split(keyword).skip(1).map(str::trim_start))
}

/// What names an object that belongs in a schema.
const CREATES: [&str; 10] = [
    "CREATE TABLE ",
    "CREATE UNLOGGED TABLE ",
    "CREATE VIEW ",
    "CREATE MATERIALIZED VIEW ",
    "CREATE TYPE ",
    "CREATE DOMAIN ",
    "CREATE SEQUENCE ",
    "SEQUENCE NAME ",
    "CREATE FUNCTION ",
    "CREATE PROCEDURE ",
];

const CONSTRAINTS: [(&str, &str); 3] = [
    ("chk_", "CHECK "),
    ("fk_", "FOREIGN KEY "),
    ("uq_", "UNIQUE "),
];

/// `telemetry` has what is the operator's and of no workspace.
const SCHEMAS: [&str; 2] = ["public", "telemetry"];

/// The rules that a schema breaks.
fn faults(statements: &[String]) -> Vec<String> {
    let mut wrong = Vec::new();
    for keyword in CREATES {
        let elsewhere = after(statements, keyword).filter(|rest| {
            let schema = rest.split_once('.').map(|(schema, _)| schema);
            !schema.is_some_and(|schema| SCHEMAS.contains(&schema))
        });
        wrong.extend(elsewhere.map(|rest| {
            let name = rest.split_whitespace().next().unwrap_or_default();
            format!("{name} is in none of {SCHEMAS:?}")
        }));
    }
    for statement in statements {
        let start = statement.lines().next().unwrap_or_default();
        let sets_path = SCHEMAS.iter().any(|schema| {
            start.starts_with(&format!("CREATE FUNCTION {schema}."))
                && statement.contains(&format!("SET search_path TO '{schema}', 'pg_temp'"))
        });
        if statement.contains("SECURITY DEFINER") && !sets_path {
            wrong.push(format!("{start}: `security definer` without `search_path`"));
        }
        // A deleted workspace must fail, and not take its rows with it.
        if statement.contains("REFERENCES public.workspaces(")
            && !statement.ends_with("ON DELETE RESTRICT")
        {
            wrong.push(format!("{statement}: must be `on delete restrict`"));
        }
    }
    for (keyword, prefix) in [("CREATE INDEX ", "idx_"), ("CREATE UNIQUE INDEX ", "uq_")] {
        let others = after(statements, keyword).filter(|rest| !rest.starts_with(prefix));
        wrong.extend(others.map(|rest| format!("{rest} does not start with {prefix}")));
    }
    for rest in after(statements, "CONSTRAINT ") {
        let (name, what) = rest.split_once(' ').unwrap_or((rest, ""));
        let is_named_for_what_it_is = if what.starts_with("PRIMARY KEY ") {
            name.ends_with("_pkey")
        } else {
            let mut kinds = CONSTRAINTS.iter();
            kinds.any(|(prefix, kind)| name.starts_with(prefix) && what.starts_with(kind))
        };
        // `create constraint trigger` names a trigger.
        if name != "TRIGGER" && !is_named_for_what_it_is {
            wrong.push(format!("the name of {name} is not one for `{what}`"));
        }
    }
    wrong
}

#[test]
fn schema_snapshot_static_invariants() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("schema.generated.sql");
    let statements = statements(&fs::read_to_string(file).unwrap());
    assert!(statements.len() > 50, "{} statements", statements.len());
    let wrong = faults(&statements);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_body_with_empty_lines_is_of_one_statement() {
    let body = "CREATE FUNCTION public.f() RETURNS void\n    AS $_$\nbegin\n  perform '$$';\n\n  \
                -- CREATE TABLE x\n  perform 1;\n\nend\n$_$;\n\n\n--\n-- Name: t\n--\n\n\
                CREATE TABLE public.t (\n    a int\n);\n\n";
    let statements = statements(body);
    assert_eq!(statements.len(), 2, "{statements:#?}");
    assert!(!statements[0].contains("CREATE TABLE x"));
    assert!(statements[1].starts_with("CREATE TABLE public.t"));
    assert_eq!(faults(&statements), [""; 0]);
}

#[test]
fn a_fault_in_the_schema_is_found() {
    for (sql, fault) in [
        ("CREATE UNLOGGED TABLE private.t (", "private.t is in none"),
        (
            "CREATE MATERIALIZED VIEW private.v AS",
            "private.v is in none",
        ),
        ("CREATE DOMAIN private.d AS text", "private.d is in none"),
        (
            "CREATE FUNCTION telemetry.f() SECURITY DEFINER SET search_path TO 'public', 'pg_temp'",
            "CREATE FUNCTION telemetry.f()",
        ),
        ("ADD CONSTRAINT chk_t FOREIGN KEY (a)", "the name of chk_t"),
        ("ADD CONSTRAINT fk_t CHECK ((a > 0))", "the name of fk_t"),
        ("ADD CONSTRAINT t_a_key UNIQUE (a)", "the name of t_a_key"),
        ("CREATE INDEX t_a ON public.t", "t_a ON public.t does not"),
    ] {
        let found = faults(&[sql.to_owned()]);
        assert!(
            matches!(&found[..], [one] if one.starts_with(fault)),
            "{found:?}"
        );
    }
}

/// From the start of a condition to its end: the parenthesis that closes around it, or the next
/// clause of the same query.
fn condition(from: &str) -> &str {
    let clauses = [
        " where ",
        " order by ",
        " group by ",
        " join ",
        " left ",
        " cross ",
        " union ",
        " limit ",
        " returning ",
        " on ",
    ];
    let mut depth = 0;
    let end = from.char_indices().find(|(at, character)| {
        depth += match character {
            '(' => 1,
            ')' => -1,
            _ => 0,
        };
        depth < 0 || depth == 0 && clauses.iter().any(|clause| from[*at..].starts_with(clause))
    });
    &from[..end.map_or(from.len(), |(at, _)| at)]
}

/// Whether a condition compares with `coalesce(…)` where an index could have served the column
/// inside. `is distinct from` never uses one.
fn hides_a_key(condition: &str) -> bool {
    let mut calls = condition.match_indices("coalesce(");
    calls.any(|(at, call)| {
        let before = condition[..at].trim_end_matches(['(', ' ']);
        let inside = self::condition(&condition[at + call.len()..]);
        let after = condition[at + call.len() + inside.len()..].trim_start_matches([')', ' ']);
        let compares = ["=", "<", ">", "in ", "between "];
        before.ends_with(['=', '<', '>'])
            || before.ends_with(" any")
            || compares.iter().any(|operator| after.starts_with(operator))
    })
}

/// Of a query in lower case, on one line.
fn hides_a_key_from_an_index(query: &str) -> bool {
    let conditions = |word: &'static str| query.split(word).skip(1).map(condition);
    // `on conflict (…)` is no condition.
    let mut joins = conditions(" on ").filter(|on| !on.starts_with("conflict"));
    joins.any(|on| on.contains("coalesce(")) || conditions(" where ").any(hides_a_key)
}

/// Postgres does not trust `coalesce` under a row-level policy, and an index does not know it:
/// the query then reads every row of the workspace. `case` does the same work.
#[test]
fn sqlx_offline_queries_avoid_rls_antipatterns() {
    let queries = Path::new(env!("CARGO_MANIFEST_DIR")).join(".sqlx");
    let files = fs::read_dir(queries).unwrap().map(|entry| entry.unwrap());
    let queries: Vec<_> = files
        .map(|file| {
            let query = fs::read(file.path()).unwrap();
            let query: Value = serde_json::from_slice(&query).unwrap();
            let query = without_comments(query["query"].as_str().unwrap()).to_lowercase();
            query.split_whitespace().collect::<Vec<_>>().join(" ")
        })
        .collect();
    assert!(queries.len() > 100, "{} queries", queries.len());
    let hidden = queries.iter().filter(|q| hides_a_key_from_an_index(q));
    let hidden: Vec<_> = hidden.collect();
    assert!(hidden.is_empty(), "`coalesce` over a key: {hidden:#?}");
}

#[test]
fn a_key_under_coalesce_is_found_wherever_it_is() {
    for hidden in [
        "select 1 from a join b on b.id = coalesce(a.x, a.y) where a.z",
        "select 1 from a where coalesce(a.x, a.y) = $1 order by 1",
        "select 1 from a where a.z and $1 = coalesce(a.x, a.y)",
        "select 1 from a where a.id = any(coalesce($1, $2))",
        "select 1 from a cross join lateral (select from b where (coalesce(b.x, b.y)) = a.id) c",
        "select 1 from a where a.z and (a.id in (select 1 from b where coalesce(b.x, 1) > 0))",
    ] {
        assert!(hides_a_key_from_an_index(hidden), "{hidden}");
    }
    for plain in [
        "select coalesce(a.x, a.y) = 1 from a join b on b.id = a.id where a.z",
        "select 1 from a where a.id = $1 and coalesce(a.x, a.y) is distinct from $2",
        "insert into a values (1) on conflict (id) do update set x = coalesce(a.x, a.y)",
        "select 1 from a where a.id = (select max(id) from b) order by coalesce(a.x, a.y) = 1",
    ] {
        assert!(!hides_a_key_from_an_index(plain), "{plain}");
    }
}
