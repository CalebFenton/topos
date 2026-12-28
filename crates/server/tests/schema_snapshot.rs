//! Rules for the schema and the queries that need no database: they read
//! `schema.generated.sql` and `.sqlx/`, which `mise run sqlx-prepare` writes.

use std::fs;
use std::path::Path;

use serde_json::Value;

/// Without the comments of `pg_dump`, which name objects too.
fn statements() -> Vec<String> {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("schema.generated.sql");
    let schema = fs::read_to_string(file).unwrap();
    let lines = schema.lines().filter(|line| !line.starts_with("--"));
    let schema = lines.collect::<Vec<_>>().join("\n");
    // A body in `$$` has semicolons of its own, but none before an empty line.
    let statements = schema.split(";\n\n").map(str::trim);
    let statements = statements.filter(|statement| !statement.is_empty());
    statements.map(str::to_owned).collect()
}

/// The word after `keyword`, for each time that a statement has it.
fn named<'a>(statements: &'a [String], keyword: &'a str) -> impl Iterator<Item = &'a str> {
    statements.iter().flat_map(move |statement| {
        let after = statement.split(keyword).skip(1);
        after.filter_map(|rest| rest.split_whitespace().next())
    })
}

#[test]
fn schema_snapshot_static_invariants() {
    let statements = statements();
    assert!(statements.len() > 50, "{} statements", statements.len());
    let mut wrong = Vec::new();

    for keyword in ["CREATE TABLE ", "CREATE FUNCTION ", "CREATE PROCEDURE "] {
        let elsewhere = named(&statements, keyword).filter(|name| !name.starts_with("public."));
        wrong.extend(elsewhere.map(|name| format!("{name} is not in `public`")));
    }
    for statement in &statements {
        let start = statement.lines().next().unwrap_or_default();
        let sets_path = statement.contains("SET search_path TO 'public', 'pg_temp'");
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
    let prefixes = [
        ("CREATE INDEX ", &["idx_"][..]),
        ("CREATE UNIQUE INDEX ", &["uq_"]),
        ("CONSTRAINT ", &["chk_", "fk_", "uq_"]),
    ];
    for (keyword, prefixes) in prefixes {
        let names = named(&statements, keyword).filter(|name| {
            // `create constraint trigger` names a trigger.
            *name != "TRIGGER"
                && !name.ends_with("_pkey")
                && !prefixes.iter().any(|prefix| name.starts_with(prefix))
        });
        wrong.extend(names.map(|name| format!("{name} starts with none of {prefixes:?}")));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The condition of a join, from the text after the word `join`.
fn condition(join: &str) -> &str {
    let on = join.split_once(" on ").map_or("", |(_, on)| on);
    let mut depth = 0;
    let closes = on.find(|character| {
        depth += match character {
            '(' => 1,
            ')' => -1,
            _ => 0,
        };
        depth < 0
    });
    let on = &on[..closes.unwrap_or(on.len())];
    let ends = [" where ", " order by ", " group by ", " left ", " cross "];
    let end = ends.iter().filter_map(|word| on.find(word)).min();
    &on[..end.unwrap_or(on.len())]
}

/// `coalesce` over the column of a join hides it from every index. Under a row-level policy, the
/// join then reads every row of the workspace.
#[test]
fn sqlx_offline_queries_avoid_rls_antipatterns() {
    let queries = Path::new(env!("CARGO_MANIFEST_DIR")).join(".sqlx");
    let files = fs::read_dir(queries).unwrap().map(|entry| entry.unwrap());
    let queries: Vec<_> = files
        .map(|file| {
            let query = fs::read(file.path()).unwrap();
            let query: Value = serde_json::from_slice(&query).unwrap();
            let query = query["query"].as_str().unwrap().to_lowercase();
            query.split_whitespace().collect::<Vec<_>>().join(" ")
        })
        .collect();
    assert!(queries.len() > 100, "{} queries", queries.len());
    let hidden: Vec<_> = queries
        .iter()
        .filter(|query| {
            let mut joins = query.split(" join ").skip(1);
            joins.any(|join| condition(join).contains("coalesce("))
        })
        .collect();
    assert!(hidden.is_empty(), "`coalesce` in a join: {hidden:#?}");
}
