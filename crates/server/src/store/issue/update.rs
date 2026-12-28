use std::collections::HashSet;

use topos_api::{
    FieldCode, FieldViolation, Issue, IssueId, IssuePatch, IssueRow, Issues, IssuesPatch, Names,
    Problem, ProblemType, Ref, Status, TeamId, UnresolvedRef, UnresolvedRefs,
};

use super::chain::refuse_loop;
use super::{load, rank, resolve_all, rewrite, writable};
use crate::store::tx::WriteTx;
use crate::store::{Error, description, names};

pub async fn update(tx: &mut WriteTx, issue: &Ref, patch: IssuePatch) -> Result<Issue, Error> {
    let id = writable(tx, issue).await?;
    let mut issues = edit(tx, &[id], patch, |_, problem| problem).await?;
    Ok(issues.remove(0))
}

pub async fn update_batch(tx: &mut WriteTx, batch: IssuesPatch) -> Result<Issues, Error> {
    let IssuesPatch { issues, set } = batch;
    let found = resolve_all(tx, &issues).await?;
    let mut unresolved = UnresolvedRefs::default();
    let mut ids = Vec::with_capacity(issues.len());
    let mut twice = Vec::new();
    let mut seen = HashSet::new();
    for (place, issue) in issues.iter().enumerate() {
        let field = format!("issues[{place}]");
        let id = found.id(issue).ok_or_else(|| UnresolvedRef::issue(issue));
        let id = unresolved.check(&field, id);
        if id.is_some_and(|id| !seen.insert(id)) {
            let message = format!("The list has {issue} before.");
            twice.push(FieldViolation::new(field, FieldCode::InvalidValue, message));
        }
        ids.extend(id);
    }
    unresolved.done()?;
    if !twice.is_empty() {
        return Err(Problem::invalid(twice).into());
    }
    let blame = |issue: &Issue, problem: Problem| {
        let detail = format!("{}: {}", issue.key, problem.detail);
        Problem {
            detail,
            issue: Some(issue.key.clone()),
            ..problem
        }
    };
    match edit(tx, &ids, set, blame).await {
        Ok(items) => Ok(Issues { items }),
        Err(Error::Refused(problem)) => Err(problem.within("set").into()),
        Err(error) => Err(error),
    }
}

async fn edit(
    tx: &mut WriteTx,
    ids: &[IssueId],
    mut patch: IssuePatch,
    blame: impl Fn(&Issue, Problem) -> Problem,
) -> Result<Vec<Issue>, Error> {
    patch.description = description::whole(patch.description);
    let names = names::load(tx).await?;
    let before = load(tx, &names, ids).await?;
    for (row, shown) in &before {
        if row.trashed_at.is_some() {
            return Err(blame(shown, Problem::in_trash(&shown.key)).into());
        }
        let checked = patch.expect.check(shown);
        checked.map_err(|problem| blame(shown, problem))?;
    }
    let refs = [&patch.parent, &patch.rank_after, &patch.rank_before];
    let found = resolve_all(tx, refs.into_iter().flat_map(|r| r.0.iter().flatten())).await?;
    let place = patch.place()?.map(|place| rank::beside(place, &found));
    let place = match place.transpose() {
        Ok(place) => place,
        Err(unknown) => {
            // One answer names every wrong field, so look for the others too.
            let (row, _) = &before[0];
            let others = patch.apply(row, &names, |issue| found.id(issue), None, tx.now);
            let mut wrong = others.map_or_else(|problem| problem.violations, |_| Vec::new());
            wrong.push(unknown);
            return Err(Problem::invalid(wrong).into());
        }
    };
    let ranks = match place {
        Some(place) => {
            let rows: Vec<_> = before.iter().map(|(row, _)| row).collect();
            let ranks = rank::ranks(tx, &names, &rows, place).await?;
            ranks.into_iter().map(Some).collect()
        }
        None => vec![None; before.len()],
    };
    let mut after = Vec::with_capacity(before.len());
    for ((row, shown), rank) in before.iter().zip(ranks) {
        let issue = |issue: &Ref| found.id(issue);
        let edited = patch.clone().apply(row, &names, issue, rank, tx.now);
        let mut edited = edited.map_err(|problem| blame(shown, problem))?;
        description::drop_blank(&mut edited.description);
        after.push(edited);
    }
    found.refuse_trashed()?;
    let parent = after.first().and_then(|row| row.parent_id);
    let under = before.iter().zip(&after);
    let under = under.filter(|((old, _), new)| old.parent_id != new.parent_id);
    let under: Vec<_> = under.map(|(_, new)| new.id).collect();
    if let (Some(parent), false) = (parent, under.is_empty()) {
        refuse_loop(tx, "parent", &under, parent).await?;
    }
    rewrite(tx, &names, before, after).await
}

pub(in crate::store) async fn change_status(
    tx: &mut WriteTx,
    names: &Names,
    team: TeamId,
    from: &Status,
    to: Option<&Status>,
) -> Result<(), Error> {
    let found = sqlx::query!(
        r#"select id as "id: IssueId", trashed_at is not null as "trashed!" from issues
           where team_id = $1 and status_id = $2 order by id"#,
        team.0,
        from.id.0,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    if found.is_empty() {
        return Ok(());
    }
    let ids: Vec<_> = found.iter().map(|issue| issue.id).collect();
    let Some(to) = to else {
        let trashed = found.iter().filter(|issue| issue.trashed).count();
        let count = found.len() - trashed;
        let detail = format!(
            "{count} issues, and {trashed} in the trash, have the status \"{}\". Name the \
             status that takes them in `moveTo`.",
            from.name
        );
        return Err(Problem {
            count: Some(count),
            trashed_count: Some(trashed),
            ..Problem::new(ProblemType::StatusInUse, detail)
        }
        .into());
    };
    let now = tx.now;
    change_all(tx, names, &ids, |row| row.enter(names, to, now)).await
}

/// Updates and logs `ids` without bumping `updatedAt`; `names` must contain
/// all IDs referenced before and after the change.
pub(in crate::store) async fn change_all(
    tx: &mut WriteTx,
    names: &Names,
    ids: &[IssueId],
    change: impl Fn(&mut IssueRow),
) -> Result<(), Error> {
    if ids.is_empty() {
        return Ok(());
    }
    let before = load(tx, names, ids).await?;
    let mut after: Vec<_> = before.iter().map(|(row, _)| row.clone()).collect();
    after.iter_mut().for_each(change);
    rewrite(tx, names, before, after).await?;
    Ok(())
}
