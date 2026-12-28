use std::collections::HashMap;

use topos_api::{IssueId, Problem, ProblemType};

use crate::store::Error;
use crate::store::tx::Tx;

/// Rejects edges from `issues` to `next` that would create a cycle. Includes
/// trashed issues so restoring one cannot close a loop.
pub(super) async fn refuse_loop(
    tx: &mut Tx,
    kind: &str,
    issues: &[IssueId],
    next: IssueId,
) -> Result<(), Error> {
    // `UNION` deduplicates visited nodes so diamond paths do not multiply the walk.
    let steps = sqlx::query!(
        r#"with recursive walk(at, from_id) as (
             select $2::uuid, null::uuid
             union
             select step.id, walk.at
             from walk cross join lateral (
               select r.other_id as id from relations r
               where r.issue_id = walk.at and r.kind = $3
               union all
               select i.parent_id from issues i
               where i.id = walk.at and i.parent_id is not null and $3 = 'parent'
             ) step
             where walk.at <> all($1)
           )
           select at as "at!: IssueId", from_id as "from: IssueId" from walk"#,
        &issues.iter().map(|id| id.0).collect::<Vec<_>>(),
        next.0,
        kind,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    // The first path returned by the recursive `UNION` is shortest (BFS order).
    let mut came_from = HashMap::new();
    for step in steps {
        came_from.entry(step.at).or_insert(step.from);
    }
    let mut reached = issues.iter().filter(|issue| came_from.contains_key(issue));
    let Some(&issue) = reached.next() else {
        return Ok(());
    };
    let mut path = vec![issue.0];
    let mut at = issue;
    while let Some(from) = came_from[&at] {
        path.push(from.0);
        at = from;
    }
    path.push(issue.0);
    path.reverse();
    let keys = sqlx::query_scalar!(
        r#"select t.key || '-' || i.number as "key!"
           from unnest($1::uuid[]) with ordinality as p(id, place)
           join issues i on i.id = p.id join teams t on t.id = i.team_id
           order by p.place"#,
        &path,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let word = match kind {
        "parent" => "is under",
        "blocks" => "blocks",
        "duplicate_of" => "is a duplicate of",
        _ => "is related to",
    };
    let chain = keys.join(&format!(" {word} "));
    let detail = format!("That would lead back to its start: {chain}.");
    Err(Problem {
        path: keys,
        ..Problem::new(ProblemType::Cycle, detail)
    }
    .into())
}
