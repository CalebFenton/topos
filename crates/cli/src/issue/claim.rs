use serde_json::Value;
use topos_api::{Category, Issue, Ref};

use crate::change::history;
use crate::failure::Kind;
use crate::output::{Text as _, at, by};
use crate::topos::{Done, Topos};

/// Of two agents that claim at once one wins, because the server decides inside the write.
pub async fn claim(topos: &Topos, issue: &Ref) -> Done {
    match topos.answer(Issue::claim(issue)).await {
        Ok(answer) => {
            topos.print(answer, claimed);
            Ok(())
        }
        Err(lost) if lost.is(Kind::Conflict) => Err(lost.also(&holder(topos, issue).await)),
        Err(lost) => Err(lost),
    }
}

/// Without the second line agents set the assignee too, because the issue shows none.
fn claimed(issue: &Issue) -> String {
    format!(
        "{}\nClaimed. The status shows that you work on it. Leave the assignee: that is the person \
         whom the issue waits for.",
        issue.text()
    )
}

/// Who started it, so that an agent knows its own claim when it asks twice.
async fn holder(topos: &Topos, issue: &Ref) -> String {
    let Ok(issue) = topos.send(&Issue::get(issue)).await else {
        return String::new();
    };
    let log = history(topos, &issue.id.to_string().into()).await;
    let log = log.unwrap_or_default();
    let last = log.iter().rev().find(|change| {
        let to = change.changed.get("status").map(|status| &status["to"]);
        change.id == issue.id.0 && to.is_some_and(Value::is_string)
    });
    let last = last.filter(|_| issue.category == Category::Started);
    last.map_or_else(String::new, |last| {
        format!(
            "It is {} since {} by {}.",
            issue.status,
            at(last.at),
            by(&last.actor)
        )
    })
}
