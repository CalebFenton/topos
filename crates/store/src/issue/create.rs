use std::collections::{BTreeSet, HashMap, HashSet};

use sqlx::AssertSqlSafe;
use sqlx::types::Json;
use topos_api::{
    Field, FieldCode, FieldError, Issue, IssueId, IssueRow, Issues, Names, NewIssue, NewIssues,
    Problem, Ref, RelationType, ranks_between,
};

use super::relation::Edge;
use super::tell::tell;
use super::{Named, columns, give_numbers, load, resolve_all, rewrite, scope, set_labels};
use crate::tx::WriteTx;
use crate::{Error, names, project};

const ENTRY: &str = "ref:";

pub async fn create(tx: &mut WriteTx, mut new: NewIssue) -> Result<Issue, Error> {
    if new.r#ref.0.is_some() {
        let message = "It names an entry of a batch: `POST /issues/batch`. Leave it out here.";
        return Err(invalid("ref", message).into());
    }
    let names = names::load(tx).await?;
    let found = resolve_all(tx, others(&new)).await?;
    new.project = project_of(&new, &[], &HashMap::new(), &found);
    let row = row(tx, &names, &found, |issue| found.id(issue), new)?;
    let mut created = insert(tx, &names, vec![row]).await?;
    Ok(created.remove(0))
}

pub async fn create_batch(tx: &mut WriteTx, new: NewIssues) -> Result<Issues, Error> {
    let NewIssues { mut issues } = new;
    // Pre-assign IDs so batch entries can reference each other in any order.
    let mut entries = HashMap::new();
    let mut ids = Vec::with_capacity(issues.len());
    let mut problems = Vec::new();
    for (place, new) in issues.iter_mut().enumerate() {
        ids.push(*new.id.0.get_or_insert_with(IssueId::new));
        if let Some(name) = &new.r#ref.0
            && entries.insert(name.clone(), place).is_some()
        {
            let message = format!("Another entry has the name \"{name}\".");
            problems.push(invalid("ref", message).within(&entry(place)));
        }
    }
    let names = names::load(tx).await?;
    let outside = issues.iter().flat_map(others);
    let outside = outside.filter(|issue| !issue.as_str().starts_with(ENTRY));
    let found = resolve_all(tx, outside).await?;
    let issue = |issue: &Ref| match issue.as_str().strip_prefix(ENTRY) {
        Some(name) => entries.get(name).map(|place| ids[*place]),
        None => found.id(issue),
    };
    let project = |new| project_of(new, &issues, &entries, &found);
    let projects: Vec<_> = issues.iter().map(project).collect();
    let mut rows = Vec::with_capacity(issues.len());
    for (place, (mut new, project)) in issues.into_iter().zip(projects).enumerate() {
        new.project = project;
        match row(tx, &names, &found, issue, new) {
            Ok(row) => rows.push(row),
            Err(problem) if problem.errors.is_empty() => return Err(problem.into()),
            Err(problem) => problems.push(problem.within(&entry(place))),
        }
    }
    if problems.is_empty() {
        problems.extend(loops(&rows));
    }
    if !problems.is_empty() {
        let errors = problems.into_iter().flat_map(|problem| problem.errors);
        return Err(Problem::invalid(errors.collect()).into());
    }
    let items = insert(tx, &names, rows).await?;
    Ok(Issues { items })
}

fn row(
    tx: &WriteTx,
    names: &Names,
    found: &Named,
    issue: impl Fn(&Ref) -> Option<IssueId>,
    new: NewIssue,
) -> Result<IssueRow, Problem> {
    let row = new.row(names, issue, tx.caller.agent(), &tx.caller.client, tx.now)?;
    found.refuse_trashed()?;
    Ok(row)
}

/// Inherits `project` from `parent` (including other batch entries) when omitted.
fn project_of(
    new: &NewIssue,
    batch: &[NewIssue],
    entries: &HashMap<String, usize>,
    found: &Named,
) -> Field<Option<Ref>> {
    let mut at = new;
    // Bound hops to `batch.len()` because batch-internal cycles are checked later in `loops`.
    for _ in 0..=batch.len() {
        let Some(Some(parent)) = at.parent.0.as_ref().filter(|_| at.project.is_absent()) else {
            return at.project.clone();
        };
        let Some(name) = parent.as_str().strip_prefix(ENTRY) else {
            let project = found.0.get(parent).and_then(|parent| parent.project);
            return Field(project.map(|id| Some(id.to_string().into())));
        };
        let Some(place) = entries.get(name) else {
            break;
        };
        at = &batch[*place];
    }
    Field(None)
}

fn others(new: &NewIssue) -> impl Iterator<Item = &Ref> {
    let relations = new.blocks.0.iter().chain(&new.blocked_by.0).flatten();
    new.parent.0.iter().flatten().chain(relations)
}

/// Finds batch-internal parent and blocking cycles; cycles through pre-existing
/// issues are caught when `relate` writes the edges.
fn loops(rows: &[IssueRow]) -> Vec<Problem> {
    let mut parents = HashMap::<_, Vec<_>>::new();
    let mut blocks = HashMap::<_, Vec<_>>::new();
    for row in rows {
        parents.entry(row.id).or_default().extend(row.parent_id);
    }
    for edge in edges(rows) {
        blocks.entry(edge.issue).or_default().push(edge.other);
    }
    let mut problems = Vec::new();
    for (place, row) in rows.iter().enumerate() {
        let waits = row.parts.related(RelationType::BlockedBy).next().is_some();
        let relation = if waits { "blocked_by" } else { "blocks" };
        for (field, steps) in [("parent", &parents), (relation, &blocks)] {
            if leads_back(row.id, steps) {
                let message = "The entries that it leads to lead back to it.";
                problems.push(invalid(field, message).within(&entry(place)));
            }
        }
    }
    problems
}

fn leads_back(start: IssueId, steps: &HashMap<IssueId, Vec<IssueId>>) -> bool {
    let next = |id| steps.get(&id).into_iter().flatten().copied();
    let mut seen = HashSet::new();
    let mut left: Vec<_> = next(start).collect();
    while let Some(at) = left.pop() {
        if at == start {
            return true;
        }
        if seen.insert(at) {
            left.extend(next(at));
        }
    }
    false
}

fn edges(rows: &[IssueRow]) -> BTreeSet<Edge> {
    let of = |row: &IssueRow| {
        let id = row.id;
        let relations = row.parts.relations.clone().into_iter();
        relations.map(move |(how, other)| Edge::new(how, id, other))
    };
    rows.iter().flat_map(of).collect()
}

fn entry(place: usize) -> String {
    format!("issues[{place}]")
}

fn invalid(field: &str, message: impl Into<String>) -> Problem {
    let error = FieldError::new(field, FieldCode::InvalidValue, message);
    Problem::invalid(vec![error])
}

async fn insert(
    tx: &mut WriteTx,
    names: &Names,
    mut rows: Vec<IssueRow>,
) -> Result<Vec<Issue>, Error> {
    let last = sqlx::query_scalar!("select max(rank) from issues")
        .fetch_one(&mut *tx.db)
        .await?;
    let ranks = ranks_between(rows.len(), last, None).expect("the end has room");
    for (row, rank) in rows.iter_mut().zip(ranks) {
        row.rank = rank;
    }
    give_numbers(tx, &mut rows.iter_mut().collect::<Vec<_>>()).await?;
    let created = write(tx, names, &rows).await?;
    let written: Vec<_> = rows.iter().map(|row| (None, row)).collect();
    tell(tx, names, &written).await?;
    Ok(created)
}

/// Inserts `rows` (non-empty); column names come from `IssueRow` fields and all values are bound.
pub(super) async fn write(
    tx: &mut WriteTx,
    names: &Names,
    rows: &[IssueRow],
) -> Result<Vec<Issue>, Error> {
    project::admit(tx, names, rows.iter()).await?;
    let columns = columns(&rows[0]);
    let sql = format!(
        "insert into issues ({columns})
         select {columns} from jsonb_populate_recordset(null::issues, $1)"
    );
    let insert = sqlx::query(AssertSqlSafe(sql)).bind(Json(rows));
    insert.execute(&mut *tx.db).await?;
    set_labels(tx, rows.iter()).await?;
    relate(tx, names, rows).await?;
    let ids: Vec<_> = rows.iter().map(|row| row.id).collect();
    let created = load(tx, names, &ids).await?;
    for (row, issue) in &created {
        tx.record(scope(row), None, Some(issue));
    }
    Ok(created.into_iter().map(|(_, issue)| issue).collect())
}

async fn relate(tx: &mut WriteTx, names: &Names, new: &[IssueRow]) -> Result<(), Error> {
    let edges = edges(new);
    if edges.is_empty() {
        return Ok(());
    }
    let ends = edges.iter().flat_map(|edge| [edge.issue, edge.other]);
    let known: BTreeSet<_> = ends
        .filter(|id| new.iter().all(|row| row.id != *id))
        .collect();
    let before = load(tx, names, &known.into_iter().collect::<Vec<_>>()).await?;
    for edge in edges {
        edge.add(tx).await?;
    }
    let after = before.iter().map(|(row, _)| IssueRow {
        updated_at: tx.now,
        ..row.clone()
    });
    let after = after.collect();
    rewrite(tx, names, before, after).await?;
    Ok(())
}
