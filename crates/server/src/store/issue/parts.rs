use std::collections::HashMap;

use topos_api::{IssueId, IssueRow, LabelId, Parts, RelationType};
use uuid::Uuid;

use crate::store::Error;
use crate::store::tx::Tx;

/// Populates `Parts` for all `rows` in one `UNION ALL` query; per-issue
/// subqueries were slower than loading the issue rows themselves at 5,000-row
/// sync pages.
pub(in crate::store) async fn add_parts(tx: &mut Tx, rows: &mut [IssueRow]) -> Result<(), Error> {
    let ids: Vec<Uuid> = rows.iter().map(|row| row.id.0).collect();
    let found = sqlx::query!(
        r#"select issue_id as "issue!: IssueId", label_id as "label?: LabelId",
                  null::text as "url?", null::text as "how?: RelationType",
                  null::uuid as "other?: IssueId"
           from issue_labels where issue_id = any($1)
           union all
           select issue_id, null, url, null, null from links where issue_id = any($1)
           union all
           select issue_id, null, null, kind, other_id from relations where issue_id = any($1)
           union all
           select other_id, null, null,
                  case kind when 'blocks' then 'blocked_by'
                            when 'duplicate_of' then 'duplicated_by' else kind end, issue_id
           from relations where other_id = any($1)"#,
        &ids,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let places: HashMap<_, _> = ids.into_iter().zip(0..).collect();
    for part in found {
        // Destructure exhaustively so adding a field to `Parts` fails to compile until populated here.
        let Parts {
            label_ids,
            links,
            relations,
        } = &mut rows[places[&part.issue.0]].parts;
        label_ids.extend(part.label);
        links.extend(part.url);
        relations.extend(part.how.zip(part.other));
    }
    // Keep canonical sort order so `IssueRow` equality is independent of SQL plan order.
    for row in rows {
        row.parts.label_ids.sort_unstable();
        row.parts.links.sort_unstable();
        row.parts.relations.sort_unstable();
    }
    Ok(())
}
