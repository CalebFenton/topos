use topos_api::{
    CommentId, Issue, IssueId, IssueRow, MergeIssue, NotificationReason, Ref, RelationType,
    UnresolvedRef, UnresolvedRefs,
};

use super::relation::Edge;
use super::{load, load_one, resolve_all, rewrite, scope};
use crate::store::notification::News;
use crate::store::tx::WriteTx;
use crate::store::{
    Error, comment, description, favorite, file, link, names, notification, subscription,
};

/// Merges `issue` into `merge.into`; re-running resolves both keys to `into`
/// and is a no-op.
pub async fn merge(tx: &mut WriteTx, issue: &Ref, merge: MergeIssue) -> Result<Issue, Error> {
    let MergeIssue { into } = merge;
    let found = resolve_all(tx, [issue, &into]).await?;
    let from = found.id(issue).ok_or_else(|| UnresolvedRef::issue(issue));
    let from = from.map_err(UnresolvedRef::in_path)?;
    let mut unresolved = UnresolvedRefs::default();
    let to = found.id(&into).ok_or_else(|| UnresolvedRef::issue(&into));
    let Some(to) = unresolved.check("into", to) else {
        return Err(unresolved.into_problem().into());
    };
    found.refuse_trashed()?;
    let names = names::load(tx).await?;
    if from == to {
        return Ok(load_one(tx, &names, to).await?.1);
    }

    let (gone, shown) = load_one(tx, &names, from).await?;
    let (under, branch) = under(tx, from, to).await?;
    let related = gone.parts.relations.iter().map(|(_, other)| *other);
    let mut ids: Vec<_> = related.chain(under).filter(|id| *id != to).collect();
    ids.sort_unstable();
    ids.dedup();
    ids.push(to);
    let before = load(tx, &names, &ids).await?;
    let (kept, _) = &before[before.len() - 1];
    move_relations(tx, &gone, kept).await?;
    comment::move_all(tx, from, to).await?;
    description::move_all(tx, from, to).await?;
    file::move_all(tx, from, to).await?;
    link::move_all(tx, from, to).await?;
    favorite::move_all(tx, from, to).await?;
    notification::move_all(tx, from, to).await?;
    subscription::move_all(tx, from, to).await?;
    let author = &shown.created_by;
    let author = author.user.as_deref().unwrap_or(&author.client);
    let text = format!(
        "{} was merged into this issue. {author} wrote it on {}:\n\n# {}\n\n{}",
        shown.key,
        shown.created_at.strftime("%Y-%m-%d"),
        shown.title,
        shown.description.as_deref().unwrap_or_default(),
    );
    let said = CommentId::new();
    comment::add(tx, to, said, text.trim_end()).await?;
    let mut news = News::of(to).comment(said);
    let by_agent = gone.created_by_is_agent;
    news.maker(
        &tx.caller,
        gone.created_by_user_id,
        by_agent,
        NotificationReason::Commented,
    );
    notification::tell(tx, vec![news]).await?;
    let after = before.iter().map(|(row, _)| IssueRow {
        parent_id: match row.parent_id {
            // Promote the child branch containing `to` to `from`'s parent to avoid a cycle.
            Some(parent) if parent == from && branch == Some(row.id) => gone.parent_id,
            Some(parent) if parent == from => Some(to),
            parent => parent,
        },
        updated_at: tx.now,
        ..row.clone()
    });
    let after = after.collect();
    rewrite(tx, &names, before, after).await?;

    erase(tx, &gone, to).await?;
    let mut place = scope(&gone);
    place.issue = Some(to);
    tx.record(place, Some(&shown), None);
    Ok(load_one(tx, &names, to).await?.1)
}

/// Deletes `gone`. Its numbers and log rows are of `to` from now on, so erasing `to` later also
/// blanks the log rows.
async fn erase(tx: &mut WriteTx, gone: &IssueRow, to: IssueId) -> Result<(), Error> {
    sqlx::query!(
        "with numbers as (update issue_numbers
                          set merged_from = coalesce(merged_from, issue_id), issue_id = $2,
                              is_last_key = is_last_key or (team_id = $3 and number = $4)
                          where issue_id = $1),
              log as (update changes set issue_id = $2 where issue_id = $1)
         delete from issues where id = $1",
        gone.id.0,
        to.0,
        gone.team_id.0,
        gone.number,
    )
    .execute(&mut *tx.db)
    .await?;
    Ok(())
}

/// Returns direct children of `from` and whichever child is `to` or an ancestor of `to`.
async fn under(
    tx: &mut WriteTx,
    from: IssueId,
    to: IssueId,
) -> Result<(Vec<IssueId>, Option<IssueId>), Error> {
    let rows = sqlx::query!(
        r#"with recursive up(id, parent_id) as (
             select id, parent_id from issues where id = $2
             union all
             select i.id, i.parent_id from up join issues i on i.id = up.parent_id
           )
           select i.id as "id: IssueId", exists (select from up where up.id = i.id) as "holds!"
           from issues i where i.parent_id = $1 order by i.id"#,
        from.0,
        to.0,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let branch = rows.iter().find(|row| row.holds).map(|row| row.id);
    Ok((rows.into_iter().map(|row| row.id).collect(), branch))
}

/// Moves `gone`'s relations to `to`, dropping self-links, duplicates, and `DuplicateOf`.
async fn move_relations(tx: &mut WriteTx, gone: &IssueRow, to: &IssueRow) -> Result<(), Error> {
    sqlx::query!(
        "delete from relations where issue_id = $1 or other_id = $1",
        gone.id.0,
    )
    .execute(&mut *tx.db)
    .await?;
    for relation in &gone.parts.relations {
        let (how, other) = *relation;
        let has = to.parts.relations.contains(relation);
        if other != to.id && how != RelationType::DuplicateOf && !has {
            Edge::new(how, to.id, other).add(tx).await?;
        }
    }
    Ok(())
}
