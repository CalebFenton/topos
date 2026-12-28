//! Issue relations; both endpoints display the relation, so both are updated and logged.

use topos_api::{Category, Issue, IssueId, Problem, ProblemType, Ref, RelationType};

use super::chain::refuse_loop;
use super::{load, rewrite, writable};
use crate::store::tx::{Tx, WriteTx};
use crate::store::{Error, names};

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
            return Err(Problem {
                existing: Some(original.clone()),
                ..Problem::new(ProblemType::AlreadyDuplicate, detail)
            }
            .into());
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
