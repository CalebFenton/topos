use topos_api::{
    CommentQuery, IssueContext, IssueId, IssueRelationKind, Ref, RelatedIssue, RelationType,
    StatusId, TeamId, UnresolvedRef,
};

use super::{load_one, resolve};
use crate::store::tx::Tx;
use crate::store::{Error, comment, file, link, names, subscription};

pub async fn context(tx: &mut Tx, issue: &Ref) -> Result<IssueContext, Error> {
    let id = resolve(tx, issue).await?.map_err(UnresolvedRef::in_path)?;
    let names = names::load(tx).await?;
    let (row, issue) = load_one(tx, &names, id).await?;
    let relations = row.parts.relations.iter().map(|(_, other)| other.0);
    let others: Vec<_> = relations.chain(row.parent_id.map(|id| id.0)).collect();
    let near = sqlx::query!(
        r#"select i.id as "id: IssueId", i.team_id as "team_id: TeamId", i.number, i.title,
                  i.status_id as "status_id: StatusId", i.trashed_at is not null as "trashed!",
                  coalesce(i.parent_id = $2, false) as "is_child!"
           from issues i where i.id = any($1) or (i.parent_id = $2 and i.trashed_at is null) order by i.id"#,
        &others,
        id.0,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let shown =
        |how: IssueRelationKind, wanted: &dyn Fn(IssueId, bool) -> bool| -> Vec<RelatedIssue> {
            let found = near.iter().filter(|near| wanted(near.id, near.is_child));
            found
                .filter_map(|near| {
                    let status = names.status_of(near.status_id)?;
                    Some(RelatedIssue {
                        r#type: how,
                        key: format!("{}-{}", names.team_of(near.team_id)?.key, near.number),
                        title: near.title.clone(),
                        status: status.name.clone(),
                        category: status.category,
                        trashed: near.trashed,
                    })
                })
                .collect()
        };
    let mut issues = shown(IssueRelationKind::Parent, &|other, _| {
        row.parent_id == Some(other)
    });
    for how in RelationType::ALL {
        let has = |other, _| row.parts.relations.contains(&(how, other));
        issues.extend(shown(how.into(), &has));
    }
    issues.extend(shown(IssueRelationKind::SubIssue, &|_, is_child| is_child));
    let followers = subscription::of_issue(tx, id).await?;
    let links = link::of_issue(tx, id).await?;
    let files = file::of_issue(tx, id).await?;
    let first = CommentQuery {
        limit: Some(200),
        cursor: None,
    };
    let comments = comment::of_issue(tx, id, &first).await?;
    Ok(IssueContext {
        issue,
        followers,
        issues,
        links,
        files,
        comments: comments.items,
        next_cursor: comments.next_cursor,
    })
}
