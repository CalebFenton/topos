//! Issue relations; both endpoints display the relation, so both are updated and logged.

use std::collections::HashSet;

use topos_api::{
    Category, ImportRelation, Imported, Issue, IssueId, Miss, Misses, Names, Problem, Reason, Ref,
    RelationType,
};

use super::chain::refuse_loop;
use super::{load, log, resolve_all, rewrite, writable};
use crate::import::Lines;
use crate::tx::{Tx, WriteTx};
use crate::{Error, names};

/// Canonical relation row stored once under `Blocks`, `DuplicateOf`, or
/// `Related` (with `issue <= other`).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Edge {
    pub how: RelationType,
    pub issue: IssueId,
    pub other: IssueId,
}

impl Edge {
    pub fn new(how: RelationType, issue: IssueId, other: IssueId) -> Self {
        let (how, issue, other) = match how {
            RelationType::Blocks | RelationType::DuplicateOf => (how, issue, other),
            RelationType::BlockedBy => (RelationType::Blocks, other, issue),
            RelationType::DuplicatedBy => (RelationType::DuplicateOf, other, issue),
            RelationType::Related => (how, issue.min(other), issue.max(other)),
        };
        Self { how, issue, other }
    }

    const fn kind(&self) -> &'static str {
        match self.how {
            RelationType::Blocks | RelationType::BlockedBy => "blocks",
            RelationType::DuplicateOf | RelationType::DuplicatedBy => "duplicate_of",
            RelationType::Related => "related",
        }
    }

    pub async fn add(&self, tx: &mut Tx) -> Result<(), Error> {
        // `Related` permits cycles among distinct issues, only forbidding self-links.
        if self.how != RelationType::Related || self.issue == self.other {
            refuse_loop(tx, self.kind(), &[self.issue], self.other).await?;
        }
        sqlx::query!(
            "insert into relations (kind, issue_id, other_id) values ($1, $2, $3)",
            self.kind(),
            self.issue.0,
            self.other.0,
        )
        .execute(&mut *tx.db)
        .await?;
        Ok(())
    }

    async fn remove(&self, tx: &mut Tx) -> Result<(), Error> {
        sqlx::query!(
            "delete from relations where kind = $1 and issue_id = $2 and other_id = $3",
            self.kind(),
            self.issue.0,
            self.other.0,
        )
        .execute(&mut *tx.db)
        .await?;
        Ok(())
    }
}

pub async fn relate(
    tx: &mut WriteTx,
    issue: &Ref,
    how: RelationType,
    other: &Ref,
    exist: bool,
) -> Result<Issue, Error> {
    let issue = writable(tx, issue).await?;
    let other = writable(tx, other).await?;
    let edge = Edge::new(how, issue, other);
    let names = names::load(tx).await?;
    let mut before = load(tx, &names, &[edge.issue, edge.other]).await?;
    let asked = usize::from(edge.issue != issue);
    let (row, shown) = &before[0];
    if row.parts.relations.contains(&(edge.how, edge.other)) == exist {
        return Ok(before.swap_remove(asked).1);
    }
    let mut after: Vec<_> = before.iter().map(|(row, _)| row.clone()).collect();
    for row in &mut after {
        row.updated_at = tx.now;
    }
    if !exist {
        edge.remove(tx).await?;
    } else if edge.how == RelationType::DuplicateOf {
        if let Some(original) = &shown.duplicate_of {
            let key = &shown.key;
            let detail = format!("{key} is a duplicate of {original}. Remove that first.");
            return Err(Error::Refused(Problem {
                existing: Some(original.clone()),
                ..Problem::conflict(Reason::AlreadyDuplicate, detail)
            }));
        }
        edge.add(tx).await?;
        let team = names.team_of(row.team_id);
        let canceled = team.and_then(|team| team.first(Category::Canceled));
        if let Some(canceled) = canceled.filter(|_| shown.category.is_open()) {
            after[0].enter(&names, canceled, tx.now);
        }
    } else {
        edge.add(tx).await?;
    }
    let mut now = rewrite(tx, &names, before, after).await?;
    Ok(now.swap_remove(asked))
}

/// Imports relations without side effects (unlike `relate`, does not close open duplicates).
pub(crate) async fn import(
    tx: &mut WriteTx,
    names: &Names,
    relations: Vec<ImportRelation>,
    done: &mut Imported,
) -> Result<(), Error> {
    let ends = relations.iter().flat_map(|line| [&line.issue, &line.other]);
    let ends: Vec<_> = ends.collect();
    let found = resolve_all(tx, ends).await?;
    let mut lines = Lines::of("relations");
    let mut edges = Vec::with_capacity(relations.len());
    for line in relations {
        let mut misses = Misses::default();
        let mut end =
            |field, issue| misses.check(field, found.id(issue).ok_or_else(|| Miss::issue(issue)));
        let ends = end("issue", &line.issue).zip(end("other", &line.other));
        let ends = lines.next(misses.done().map(|()| ends)).flatten();
        edges.extend(ends.map(|(issue, other)| (Edge::new(line.r#type, issue, other), line)));
    }
    lines.done()?;
    let ids = edges.iter().flat_map(|(edge, _)| [edge.issue, edge.other]);
    let ids: Vec<_> = ids.collect::<HashSet<_>>().into_iter().collect();
    let before = load(tx, names, &ids).await?;
    let relations = before.iter().flat_map(|(row, _)| {
        let relations = row.parts.relations.iter();
        relations.map(|(how, other)| (*how, row.id, *other))
    });
    let mut here: HashSet<_> = relations.collect();
    let duplicate = |(how, issue, _): &_| (*how == RelationType::DuplicateOf).then_some(*issue);
    let mut duplicates: HashSet<_> = here.iter().filter_map(duplicate).collect();
    for (edge, line) in edges {
        let relation = (edge.how, edge.issue, edge.other);
        if here.contains(&relation) {
            done.count(0, 1);
            continue;
        }
        let refused = if duplicate(&relation).is_some_and(|issue| !duplicates.insert(issue)) {
            "It is a duplicate of another issue.".to_owned()
        } else {
            match edge.add(tx).await {
                Ok(()) => {
                    here.insert(relation);
                    done.count(1, 0);
                    continue;
                }
                Err(Error::Refused(problem)) => problem.detail,
                Err(error) => return Err(error),
            }
        };
        let left = format!("{} {} {}: {refused}", line.issue, edge.kind(), line.other);
        done.left_out.push(left);
    }
    log(tx, names, &before).await?;
    Ok(())
}
