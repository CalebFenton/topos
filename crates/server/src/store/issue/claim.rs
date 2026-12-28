use serde_json::json;
use topos_api::{Category, Issue, IssuePatch, Problem, ProblemType, Ref};

use super::{load_one, update, writable};
use crate::store::tx::WriteTx;
use crate::store::{Error, names};

/// Moves the issue to the first status for work, unless somebody has it. Of two that ask at once
/// one gets it, because a write holds the lock of the workspace.
pub async fn claim(tx: &mut WriteTx, issue: &Ref) -> Result<Issue, Error> {
    let id = writable(tx, issue).await?;
    let names = names::load(tx).await?;
    let (row, shown) = load_one(tx, &names, id).await?;
    let mine = row.assignee_id.is_none() || row.assignee_id == tx.caller.user;
    if let Some(why) = taken(&shown, mine) {
        let current = json!({
            "status": shown.status, "category": shown.category, "assignee": shown.assignee
        });
        return Err(Problem {
            existing: Some(shown.key),
            current: current.as_object().cloned(),
            ..Problem::new(
                ProblemType::AlreadyClaimed,
                format!("{why}. Nothing was changed."),
            )
        }
        .into());
    }
    let team = names.team_of(row.team_id);
    let status = team.and_then(topos_api::Team::working_status);
    let status = status.ok_or_else(|| {
        Error::Inconsistent(format!("the team of {} has no started status", shown.key))
    })?;
    let patch = IssuePatch {
        status: Some(status.id.to_string().into()).into(),
        ..IssuePatch::default()
    };
    update(tx, &id.to_string().into(), patch).await
}

fn taken(issue: &Issue, mine: bool) -> Option<String> {
    let Issue {
        key,
        status,
        category,
        assignee,
        ..
    } = issue;
    if !category.is_open() {
        return Some(format!("{key} is closed ({status})"));
    }
    let other = assignee.as_ref().filter(|_| !mine);
    match (other, *category == Category::Started) {
        (Some(user), true) => Some(format!("{key} is assigned to {user}, and is {status}")),
        (Some(user), false) => Some(format!("{key} is assigned to {user}")),
        (None, true) => Some(format!("{key} is {status} already")),
        (None, false) => None,
    }
}
