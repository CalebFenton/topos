use serde_json::json;
use topos_api::{Issue, MarkRead, Problem, ProblemType, ReadMark, Ref};

use super::{load_one, rewrite, writable};
use crate::store::caller::Person;
use crate::store::tx::WriteTx;
use crate::store::{Error, names};

/// Records a read mark without changing `updatedAt`.
pub async fn mark_read(
    tx: &mut WriteTx,
    by: &Person,
    issue: &Ref,
    mark: MarkRead,
) -> Result<Issue, Error> {
    set(tx, by, issue, Some(mark)).await
}

pub async fn unmark_read(tx: &mut WriteTx, by: &Person, issue: &Ref) -> Result<Issue, Error> {
    set(tx, by, issue, None).await
}

async fn set(
    tx: &mut WriteTx,
    by: &Person,
    issue: &Ref,
    mark: Option<MarkRead>,
) -> Result<Issue, Error> {
    if tx.caller.token.is_some() {
        let detail = "Only a person who is signed in says that they read an issue. Do it in the \
                      browser, on the page of the issue.";
        return Err(Problem::new(ProblemType::Forbidden, detail).into());
    }
    let id = writable(tx, issue).await?;
    let names = names::load(tx).await?;
    let (row, shown) = load_one(tx, &names, id).await?;
    let version = row.description_version;
    let mut after = row.clone();
    match mark {
        Some(read) if (read.version, &read.title) != (version, &row.title) => {
            let detail = "The title or the description changed since you read it. Read what \
                          `current` has first.";
            let current = json!({
                "title": row.title, "description": row.description, "descriptionVersion": version
            });
            return Err(Problem {
                current: current.as_object().cloned(),
                ..Problem::new(ProblemType::DescriptionChanged, detail)
            }
            .into());
        }
        Some(_) if row.read.read_by_user_id == Some(by.id) && row.is_read() => {}
        Some(_) => {
            after.read = ReadMark {
                read_version: Some(version),
                read_by_user_id: Some(by.id),
                read_at: Some(tx.now),
                read_current: true,
            };
        }
        None if row.read.read_by_user_id.is_some_and(|user| user != by.id) => {
            let detail = "Another person set this mark, and only they take it back.";
            return Err(Problem::new(ProblemType::Forbidden, detail).into());
        }
        None => after.read = ReadMark::default(),
    }
    let mut now = rewrite(tx, &names, vec![(row, shown)], vec![after]).await?;
    Ok(now.remove(0))
}
