use serde_json::Value;
use topos_api::{Category, Issue, Ref};

use crate::change::history;
use crate::failure::Exit;
use crate::output::{Text as _, at, by};
use crate::session::{ApiSession, CommandResult};

/// Of two agents that claim at once one wins, because the server decides inside the write.
pub async fn claim(session: &ApiSession, issue: &Ref) -> CommandResult {
    match session.answer(Issue::claim(issue)).await {
        Ok(answer) => {
            session.print(answer, claimed);
            Ok(())
        }
        Err(lost) if lost.is(Exit::Conflict) => Err(lost.with_hint(holder(session, issue).await)),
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
async fn holder(session: &ApiSession, issue: &Ref) -> Option<String> {
    let issue = session.send(&Issue::get(issue)).await.ok()?;
    let log = history(session, &issue.id.to_string().into()).await;
    let log = log.unwrap_or_default();
    let last = log.iter().rev().find(|change| {
        let to = change.changed.get("status").map(|status| &status["to"]);
        change.id == issue.id.0 && to.is_some_and(Value::is_string)
    });
    let last = last.filter(|_| issue.category == Category::Started);
    last.map(|last| {
        format!(
            "It is {} since {} by {}.",
            issue.status,
            at(last.at),
            by(&last.actor)
        )
    })
}
