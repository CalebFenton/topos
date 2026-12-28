use jiff::tz::TimeZone;
use sqlx::{Postgres, QueryBuilder, Row as _};
use topos_api::{Issue, IssueId, IssueQuery, Page, Sort, UnresolvedRefs};

use super::{filter, load};
use crate::store::page::Paged;
use crate::store::tx::Tx;
use crate::store::{Error, names};

pub async fn list(tx: &mut Tx, query: &IssueQuery, zone: &TimeZone) -> Result<Page<Issue>, Error> {
    let text = query.filter.as_deref().unwrap_or_default();
    let names = names::load(tx).await?;
    let mut unresolved = UnresolvedRefs::default();
    let view = query.view.as_ref();
    let view = view.and_then(|view| unresolved.check("view", names.view(view)));
    unresolved.done()?;
    let sort = view.map_or(Sort::default(), |view| view.sort);
    let sort = query.sort.unwrap_or(sort);
    let saved = view.map_or("", |view| view.filter.as_str());
    let filter = filter::parse(tx, &names, &[text, saved], zone).await?;
    let zone_name = zone.iana_name().unwrap_or("UTC");
    let list = format!("issues {sort:?} {zone_name} {text}\0{saved}");
    let paged = Paged::new(tx, query.limit, query.cursor.as_deref(), &list)?;
    let order = Order::of(sort);

    // Safe: only `&'static str` SQL fragments are pushed here and in `filter`; all values are bound.
    let mut sql = QueryBuilder::<Postgres>::new("select i.id, (");
    sql.push(order.column)
        .push(")::text as place from issues i join statuses s on s.id = i.status_id where true");
    filter::push(&mut sql, &filter);
    if let Some((value, id)) = &paged.after {
        order.push_after(&mut sql, value.as_deref(), *id);
    }
    sql.push(" order by ").push(order.column);
    sql.push(order.direction()).push(", i.id");
    sql.push(if order.down { " desc" } else { "" });
    sql.push(" limit ").push_bind(paged.fetch());
    let places = sql
        .build()
        .try_map(|row: sqlx::postgres::PgRow| {
            Ok((
                row.try_get::<IssueId, _>(0)?,
                row.try_get::<Option<String>, _>(1)?,
            ))
        })
        .fetch_all(&mut *tx.db)
        .await?;
    let page = paged.page(places, |(id, value)| (value.clone(), id.0));
    let ids: Vec<_> = page.items.into_iter().map(|(id, _)| id).collect();
    let found = load(tx, &names, &ids).await?;
    Ok(Page {
        items: found.into_iter().map(|(_, issue)| issue).collect(),
        next_cursor: page.next_cursor,
        head: page.head,
    })
}

/// SQL sort definition. `NULL`s sort last in both directions, and ties break on
/// `id` in the same direction so Postgres can scan `(col, id)` indexes backward.
struct Order {
    column: &'static str,
    cast: &'static str,
    empty: bool,
    down: bool,
}

impl Order {
    const fn of(sort: Sort) -> Self {
        let (column, cast, empty) = match sort {
            Sort::Updated | Sort::UpdatedDown => ("i.updated_at", "timestamptz", false),
            Sort::Created | Sort::CreatedDown => ("i.created_at", "timestamptz", false),
            Sort::Completed | Sort::CompletedDown => ("i.completed_at", "timestamptz", true),
            Sort::Due | Sort::DueDown => ("i.due_date", "date", true),
            Sort::Priority | Sort::PriorityDown => (
                "array_position('{urgent,high,medium,low,none}'::text[], i.priority)",
                "integer",
                false,
            ),
            Sort::Estimate | Sort::EstimateDown => ("i.estimate", "integer", true),
            Sort::Rank | Sort::RankDown => ("i.rank", "bigint", false),
        };
        Self {
            column,
            cast,
            empty,
            down: sort.is_down(),
        }
    }

    /// Omits `nulls last` on non-nullable columns so Postgres can still use a
    /// backward index scan.
    const fn direction(&self) -> &'static str {
        match (self.down, self.empty) {
            (false, _) => "",
            (true, false) => " desc",
            (true, true) => " desc nulls last",
        }
    }

    fn push_after(&self, sql: &mut QueryBuilder<Postgres>, value: Option<&str>, id: uuid::Uuid) {
        let Self { column, cast, .. } = *self;
        let after = if self.down { " < " } else { " > " };
        let Some(value) = value.map(str::to_owned) else {
            sql.push(" and ").push(column);
            sql.push(" is null and i.id").push(after).push_bind(id);
            return;
        };
        // Row-value comparison lets Postgres use the composite `(column, id)` index.
        sql.push(" and ((").push(column).push(", i.id)").push(after);
        sql.push("(").push_bind(value).push("::").push(cast);
        sql.push(", ").push_bind(id).push(")");
        if self.empty {
            sql.push(" or ").push(column).push(" is null");
        }
        sql.push(")");
    }
}
