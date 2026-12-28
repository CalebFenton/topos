use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff_sqlx::ToSqlx as _;
use sqlx::{Postgres, QueryBuilder};
use topos_api::filter::{Address, Clock, Scope, Span, Test};
use topos_api::{Filter, LabelId, Names, Problem};
use uuid::Uuid;

use super::resolve_all;
use crate::store::Error;
use crate::store::tx::Tx;

type Sql = QueryBuilder<Postgres>;

pub async fn parse(
    tx: &mut Tx,
    names: &Names,
    texts: &[&str],
    zone: &TimeZone,
) -> Result<Filter, Error> {
    let issues = texts.iter().flat_map(|text| Filter::issues_named(text));
    let issues: Vec<_> = issues.collect();
    let found = resolve_all(tx, &issues).await?;
    let scope = Scope {
        names,
        issue: &|issue| found.id(issue),
        clock: Clock {
            today: Timestamp::now().to_zoned(zone.clone()).date(),
            day_start: &|day| {
                let midnight = day.to_zoned(zone.clone());
                midnight.map_or(Timestamp::MAX, |midnight| midnight.timestamp())
            },
        },
    };
    Filter::parse_all(texts, &scope).map_err(|errors| Problem::invalid(errors).into())
}

/// Appends filter predicates to a `WHERE` over `issues i` and `statuses s`;
/// parity with `Filter::matches` is tested in `crates/server/tests/it/filter.rs`.
pub fn push(sql: &mut Sql, filter: &Filter) {
    for term in &filter.terms {
        sql.push(" and (");
        push_test(sql, &term.test);
        // Use `IS NOT TRUE` rather than `NOT` so NULL fields satisfy negated terms.
        sql.push(if term.negated { ") is not true" } else { ")" });
    }
}

fn push_test(sql: &mut Sql, test: &Test) {
    match test {
        Test::Key(ids) => any(sql, "i.id", ids.iter().map(|id| id.0)),
        Test::Team(teams) => any(sql, "i.team_id", teams.iter().map(|id| id.0)),
        Test::Status(statuses) => any(sql, "i.status_id", statuses.iter().map(|id| id.0)),
        Test::Category(categories) => {
            sql.push("s.category = any(").push_bind(categories.clone());
            sql.push(")");
        }
        Test::Priority(priorities) => {
            sql.push("i.priority = any(").push_bind(priorities.clone());
            sql.push(")");
        }
        Test::Assignee(users) => {
            any_or_none(
                sql,
                "i.assignee_id",
                users.iter().map(|user| user.map(|id| id.0)),
            );
        }
        Test::Creator(users) => any(sql, "i.created_by_user_id", users.iter().map(|id| id.0)),
        Test::Label(labels) => labeled(sql, labels),
        Test::Blocked(answers) => held(sql, answers, "other_id", "issue_id"),
        Test::Blocking(answers) => held(sql, answers, "issue_id", "other_id"),
        Test::Link(addresses) => linked(sql, addresses),
        Test::ByAgent(agent) => is(sql, "i.created_by_is_agent", agent),
        Test::Read(answers) => is(sql, "i.read_current", answers),
        Test::Parent(parents) => {
            let ids = parents.iter().map(|issue| issue.map(|id| id.0));
            any_or_none(sql, "i.parent_id", ids);
            // Children of a trashed parent count as top-level (`parent:none`).
            if parents.contains(&None) {
                sql.push(
                    " or exists (select from issues p where p.id = i.parent_id
                                 and p.trashed_at is not null)",
                );
            }
        }
        Test::Project(projects) => {
            let ids = projects.iter().map(|project| project.map(|id| id.0));
            any_or_none(sql, "i.project_id", ids);
        }
        Test::Milestone(milestones) => {
            let ids = milestones.iter().map(|milestone| milestone.map(|id| id.0));
            any_or_none(sql, "i.milestone_id", ids);
        }
        Test::Cycle(cycles) => {
            let ids = cycles.iter().map(|cycle| cycle.map(|id| id.0));
            any_or_none(sql, "i.cycle_id", ids);
        }
        Test::Created(spans) => within(sql, "i.created_at", spans, Timestamp::to_sqlx),
        Test::Updated(spans) => within(sql, "i.updated_at", spans, Timestamp::to_sqlx),
        Test::Completed(spans) => within(sql, "i.completed_at", spans, Timestamp::to_sqlx),
        Test::Closed(spans) => within(
            sql,
            "coalesce(i.completed_at, i.canceled_at)",
            spans,
            Timestamp::to_sqlx,
        ),
        Test::Due(days) => within_or_none(sql, "i.due_date", days, Date::to_sqlx),
        Test::Estimate(sizes) => within_or_none(sql, "i.estimate", sizes, |size| size),
        Test::Trashed(choices) => is(sql, "i.trashed_at is not null", choices),
        Test::Title(words) => {
            sql.push(r#"strpos(lower(i.title collate "pg_unicode_fast"), "#);
            sql.push_bind(words.clone()).push(") > 0");
        }
        Test::Any(filters) => {
            sql.push("false");
            for filter in filters {
                sql.push(" or (true");
                push(sql, filter);
                sql.push(")");
            }
        }
    }
}

fn is(sql: &mut Sql, condition: &'static str, answers: &[bool]) {
    sql.push("(").push(condition).push(") = any(");
    sql.push_bind(answers.to_vec()).push(")");
}

fn labeled(sql: &mut Sql, labels: &[Option<LabelId>]) {
    sql.push("exists (select from issue_labels l where l.issue_id = i.id and ");
    any(sql, "l.label_id", labels.iter().flatten().map(|id| id.0));
    sql.push(")");
    if labels.contains(&None) {
        sql.push(" or not exists (select from issue_labels l where l.issue_id = i.id)");
    }
}

fn linked(sql: &mut Sql, addresses: &[Option<Address>]) {
    let (mut urls, mut sites) = (Vec::new(), Vec::new());
    for address in addresses.iter().flatten() {
        match address {
            Address::Url(url) => urls.push(url.as_str().to_owned()),
            Address::Site(site) => sites.push(site.clone()),
        }
    }
    sql.push("exists (select from links l where l.issue_id = i.id and (l.url = any(");
    sql.push_bind(urls).push(") or exists (select from unnest(");
    sql.push_bind(sites);
    sql.push(
        "::text[]) site
         where l.site = site or right(l.site, length(site) + 1) = '.' || site)))",
    );
    if addresses.contains(&None) {
        sql.push(" or not exists (select from links l where l.issue_id = i.id)");
    }
}

/// Uses `i.id IN (SELECT ...)` so Postgres materializes the blocking set once
/// instead of running a correlated `EXISTS` probe per issue.
fn held(sql: &mut Sql, answers: &[bool], mine: &'static str, theirs: &'static str) {
    sql.push("(s.category not in ('completed', 'canceled') and i.id in (select r.");
    sql.push(mine)
        .push(" from relations r join issues o on o.id = r.");
    sql.push(theirs).push(
        " join statuses os on os.id = o.status_id
          where r.kind = 'blocks' and o.trashed_at is null
            and os.category not in ('completed', 'canceled'))) = any(",
    );
    sql.push_bind(answers.to_vec()).push(")");
}

fn any(sql: &mut Sql, column: &'static str, ids: impl Iterator<Item = Uuid>) {
    sql.push(column).push(" = any(");
    sql.push_bind(ids.collect::<Vec<_>>()).push(")");
}

fn any_or_none(sql: &mut Sql, column: &'static str, ids: impl Iterator<Item = Option<Uuid>>) {
    let ids: Vec<_> = ids.collect();
    any(sql, column, ids.iter().flatten().copied());
    if ids.contains(&None) {
        sql.push(" or ").push(column).push(" is null");
    }
}

fn within_or_none<'a, T: Copy, V: Value<'a>>(
    sql: &mut Sql,
    column: &'static str,
    spans: &[Option<Span<T>>],
    bound: fn(T) -> V,
) {
    let some: Vec<_> = spans.iter().flatten().copied().collect();
    within(sql, column, &some, bound);
    if spans.iter().any(Option::is_none) {
        sql.push(" or ").push(column).push(" is null");
    }
}

fn within<'a, T: Copy, V: Value<'a>>(
    sql: &mut Sql,
    column: &'static str,
    spans: &[Span<T>],
    bound: fn(T) -> V,
) {
    sql.push("false");
    for span in spans {
        sql.push(" or (").push(column).push(" is not null");
        if let Some(from) = span.from {
            sql.push(" and ").push(column).push(" >= ");
            sql.push_bind(bound(from));
        }
        if let Some(until) = span.until {
            sql.push(" and ").push(column).push(" < ");
            sql.push_bind(bound(until));
        }
        sql.push(")");
    }
}

trait Value<'a>: sqlx::Encode<'a, Postgres> + sqlx::Type<Postgres> + 'a {}
impl<'a, V: sqlx::Encode<'a, Postgres> + sqlx::Type<Postgres> + 'a> Value<'a> for V {}
