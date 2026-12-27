use std::collections::HashMap;

use sqlx::types::Json;
use topos_api::{
    FieldCode, FieldError, ImportIssue, ImportRelation, Imported, IssueId, IssueRow, Names,
    Problem, Ref, TeamId,
};

use uuid::Uuid;

use super::create::write;
use super::{Named, add_parts, load, resolve_all};
use crate::Error;
use crate::import::Lines;
use crate::tx::{Tx, WriteTx};

type Number = (TeamId, i32, IssueId);

pub(crate) async fn import(
    tx: &mut WriteTx,
    names: &Names,
    issues: Vec<ImportIssue>,
    done: &mut Imported,
) -> Result<(), Error> {
    let parents = issues.iter().flat_map(|line| line.issue.parent.0.iter());
    let parents: Vec<_> = parents.flatten().collect();
    let known = resolve_all(tx, parents).await?;
    let rows = rows(names, &known, issues)?;
    let (mut new, mut numbers) = (Vec::new(), Vec::new());
    let here = already_here(tx, &rows).await?;
    for ((row, former), here) in rows.into_iter().zip(here) {
        let why = match here {
            Here::No => {
                // Deduplicate because a renamed team's old and new keys resolve
                // to the same `(team_id, number)`.
                let mut all: Vec<_> = former;
                all.push((row.team_id, row.number));
                all.sort_unstable();
                all.dedup();
                numbers.extend(all.into_iter().map(|(team, number)| (team, number, row.id)));
                new.push(row);
                continue;
            }
            Here::As(mut there) => {
                // Relations, links, and rank are imported separately or ignored when checking idempotency.
                there.parts.relations.clear();
                there.parts.links.clear();
                there.rank = row.rank;
                if *there == row {
                    done.count(0, 1);
                    continue;
                }
                "it is here and differs"
            }
            Here::Gone => "it was here and is erased",
        };
        let team = names.team_of(row.team_id).map_or("", |team| &team.key);
        done.left_out.push(format!("{team}-{}: {why}", row.number));
    }
    if new.is_empty() {
        return Ok(());
    }
    refuse_taken(tx, names, &numbers).await?;
    give(tx, &numbers).await?;
    write(tx, names, &new).await?;
    done.count(new.len(), 0);
    Ok(())
}

fn rows(names: &Names, known: &Named, issues: Vec<ImportIssue>) -> Result<Vec<Incoming>, Problem> {
    // Only prior entries in the list may be parents, preventing cycles by construction.
    let mut above = HashMap::new();
    let mut lines = Lines::of("issues");
    let mut rows = Vec::with_capacity(issues.len());
    for line in issues {
        let find = |issue: &Ref| {
            let (team, number) = issue.issue_key()?;
            let team = names.team(&team.into()).ok()?;
            above.get(&(team.id, number)).copied()
        };
        let find = |issue: &Ref| known.id(issue).or_else(|| find(issue));
        let team = names.team(&line.issue.team).map(|team| team.id);
        let (own, id) = (team.map(|team| (team, line.number)), line.issue.id.0);
        let id = id.unwrap_or(IssueId(Uuid::nil()));
        let former = line.former_numbers(names);
        let row = line.row(names, find);
        // Of a bad line too, so that its sub-issues are not errors as well.
        let mut twice = false;
        for number in own.iter().chain(former.iter().flatten()) {
            twice |= above.insert(*number, id).is_some_and(|other| other != id);
        }
        rows.extend(lines.next(if twice {
            Err(invalid("number", "Another issue of the list has it."))
        } else {
            former.and_then(|former| Ok((row?, former)))
        }));
    }
    lines.done()?;
    Ok(rows)
}

type Incoming = (IssueRow, Vec<(TeamId, i32)>);

enum Here {
    No,
    As(Box<IssueRow>),
    /// Number belonged to an erased issue.
    Gone,
}

async fn already_here(tx: &mut Tx, rows: &[Incoming]) -> Result<Vec<Here>, Error> {
    let found = sqlx::query!(
        r#"select asked.place as "place!", to_json(i) as "row: Json<IssueRow>"
           from unnest($1::uuid[], $2::uuid[], $3::int4[]) with ordinality
             as asked(id, team_id, number, place)
           left join lateral (
             select number, issue_id from issue_numbers
             where team_id = asked.team_id and number = asked.number offset 0) n on true
           left join issues mine on mine.id = asked.id
           left join issues i on i.id = case when mine.id is null then n.issue_id else mine.id end
           where n.number is not null or mine.id is not null"#,
        &rows.iter().map(|(row, _)| row.id.0).collect::<Vec<_>>(),
        &rows
            .iter()
            .map(|(row, _)| row.team_id.0)
            .collect::<Vec<_>>(),
        &rows.iter().map(|(row, _)| row.number).collect::<Vec<_>>(),
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let mut here: Vec<_> = rows.iter().map(|_| Here::No).collect();
    let (mut places, mut there) = (Vec::new(), Vec::new());
    for found in found {
        let place = usize::try_from(found.place - 1).expect("a place in the list");
        if let Some(Json(row)) = found.row {
            places.push(place);
            there.push(row);
        } else {
            here[place] = Here::Gone;
        }
    }
    add_parts(tx, &mut there).await?;
    for (place, row) in places.into_iter().zip(there) {
        here[place] = Here::As(Box::new(row));
    }
    Ok(here)
}

async fn refuse_taken(tx: &mut Tx, names: &Names, numbers: &[Number]) -> Result<(), Error> {
    let taken = sqlx::query!(
        r#"select n.team_id as "team_id: TeamId", n.number
           from unnest($1::uuid[], $2::int4[]) as asked(team_id, number)
           cross join lateral (
             select * from issue_numbers
             where team_id = asked.team_id and number = asked.number offset 0) n limit 1"#,
        &numbers.iter().map(|(team, ..)| team.0).collect::<Vec<_>>(),
        &numbers
            .iter()
            .map(|(_, number, _)| *number)
            .collect::<Vec<_>>(),
    )
    .fetch_optional(&mut *tx.db)
    .await?;
    match taken {
        Some(taken) => {
            let team = names.team_of(taken.team_id).map_or("", |team| &team.key);
            let key = format!("{team}-{}", taken.number);
            Err(Problem::name_taken("former issue key", key).into())
        }
        None => Ok(()),
    }
}

fn invalid(field: &str, message: &str) -> Problem {
    let error = FieldError::new(field, FieldCode::InvalidValue, message);
    Problem::invalid(vec![error])
}

async fn give(tx: &mut Tx, numbers: &[Number]) -> Result<(), Error> {
    sqlx::query!(
        "with given as (
           insert into issue_numbers (team_id, number, issue_id)
           select * from unnest($1::uuid[], $2::int4[], $3::uuid[])
           returning team_id, number
         )
         update teams t set last_issue_number = greatest(t.last_issue_number, g.highest)
         from (select team_id, max(number) as highest from given group by team_id) g
         where t.id = g.team_id",
        &numbers.iter().map(|(team, ..)| team.0).collect::<Vec<_>>(),
        &numbers
            .iter()
            .map(|(_, number, _)| *number)
            .collect::<Vec<_>>(),
        &numbers
            .iter()
            .map(|(.., issue)| issue.0)
            .collect::<Vec<_>>(),
    )
    .execute(&mut *tx.db)
    .await?;
    Ok(())
}

const PAGE: i64 = 500;

type Exported = (ImportIssue, Vec<ImportRelation>);

pub(crate) async fn export(
    tx: &mut Tx,
    names: &Names,
    after: Option<IssueId>,
) -> Result<(Vec<Exported>, Option<IssueId>), Error> {
    let page = sqlx::query!(
        r#"select i.id as "id: IssueId", array(
             select t.key || '-' || n.number from issue_numbers n join teams t on t.id = n.team_id
             where n.issue_id = i.id and (n.team_id, n.number) <> (i.team_id, i.number)
             order by 1) as "former_keys!"
           from issues i where $1::uuid is null or i.id > $1 order by i.id limit $2"#,
        after as _,
        PAGE,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let ids: Vec<_> = page.iter().map(|row| row.id).collect();
    let full = i64::try_from(ids.len()).is_ok_and(|read| read == PAGE);
    let next = ids.last().copied().filter(|_| full);
    let issues = load(tx, names, &ids).await?;
    let lines = page.into_iter().zip(issues).map(|(row, (_, issue))| {
        let former_keys = row.former_keys.into_iter().map(Ref::from).collect();
        ImportIssue::of(issue, former_keys, names)
    });
    Ok((lines.collect(), next))
}
