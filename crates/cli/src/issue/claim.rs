use serde_json::{Value, json};
use topos_api::{Category, Expect, Issue, IssuePatch, Me, Ref, Team};

use super::update::status_of;
use crate::change::history;
use crate::failure::{Failure, Kind};
use crate::output::{Text as _, at, by};
use crate::topos::{Done, Topos};

/// Moves the issue to the team's first started status, unless somebody has it. Of two agents that
/// claim at once one wins, because the server compares `expect` inside the write.
pub async fn claim(topos: &Topos, issue: &Ref) -> Done {
    let me = topos.send(&Me::get()).await?.user;
    let seen = topos.send(&Issue::get(issue)).await?;
    if let Some(why) = taken(&seen, &me) {
        return Err(refusal(topos, &seen, &why).await);
    }
    let team = topos.send(&Team::get(&seen.team.as_str().into())).await?;
    let started = status_of(&team, Category::Started)?;
    let expect = json!({ "status": seen.status, "assignee": seen.assignee });
    let patch = IssuePatch {
        status: Some(started.name.as_str().into()).into(),
        expect: Expect(expect.as_object().cloned().unwrap_or_default()),
        ..IssuePatch::default()
    };
    let mut lost = match topos.answer(Issue::update(issue, &patch)).await {
        Ok(answer) => {
            topos.print(answer, claimed);
            return Ok(());
        }
        Err(lost) => lost,
    };
    if lost.is(Kind::Conflict) {
        let now = topos.send(&Issue::get(issue)).await?;
        if let Some(why) = taken(&now, &me) {
            return Err(refusal(topos, &now, &why).await);
        }
    }
    // The key repeats a write, and a claim reads before it writes.
    lost.retry_key = None;
    Err(lost)
}

/// Without the second line agents set the assignee too, because the issue shows none.
fn claimed(issue: &Issue) -> String {
    format!(
        "{}\nClaimed. The status shows that you work on it. Leave the assignee: that is the person \
         whom the issue waits for.",
        issue.text()
    )
}

fn taken(issue: &Issue, me: &str) -> Option<String> {
    let Issue {
        key,
        status,
        category,
        assignee,
        ..
    } = issue;
    let other = assignee.as_ref().filter(|user| *user != me);
    if issue.trashed_at.is_some() {
        return Some(format!("{key} is in the trash"));
    }
    if !category.is_open() {
        return Some(format!("{key} is closed ({status})"));
    }
    match (other, *category == Category::Started) {
        (Some(user), true) => Some(format!("{key} is assigned to {user}, and is {status}")),
        (Some(user), false) => Some(format!("{key} is assigned to {user}")),
        (None, true) => Some(format!("{key} is {status} already")),
        (None, false) => None,
    }
}

async fn refusal(topos: &Topos, issue: &Issue, why: &str) -> Failure {
    // Who moved it, so that an agent knows its own claim when it asks twice.
    let log = history(topos, &issue.id.to_string().into()).await;
    let log = log.unwrap_or_default();
    let last = log.iter().rev().find(|change| {
        let to = change.changed.get("status").map(|status| &status["to"]);
        change.id == issue.id.0 && to.is_some_and(Value::is_string)
    });
    let last = last.filter(|_| issue.category == Category::Started);
    let who = last.map_or_else(String::new, |last| {
        format!(", since {} by {}", at(last.at), by(&last.actor))
    });
    Failure::conflict(format!("{why}{who}. Nothing was changed."))
}
