use jiff::Timestamp;
use serde::Serialize;
use serde_json::{Map, Value, json};
use topos_api::{Actor, Change, Changes, ChangesQuery, ObjectKind, Op, Problem};
use uuid::Uuid;

use crate::store::page::limit;
use crate::store::tx::{Scope, Tx};
use crate::store::{Error, issue, names};

/// API type whose diffs are computed by comparing serialized JSON before and after.
pub(super) trait Logged: Serialize {
    const OBJECT: ObjectKind;
    /// Serialized fields excluded from diffs (large text or derived values).
    const LEFT_OUT: &'static [&'static str] = &[];

    fn id(&self) -> Uuid;
    fn handle(&self) -> Option<String>;

    fn update(&self, _after: &Self) -> Op {
        Op::Update
    }
}

/// `Logged::update` of an object with a trash, from its `trashed_at` before and after.
pub(super) const fn trash_op(before: Option<Timestamp>, after: Option<Timestamp>) -> Op {
    match (before, after) {
        (None, Some(_)) => Op::Trash,
        (Some(_), None) => Op::Restore,
        _ => Op::Update,
    }
}

/// Case-insensitive duplicate check run before insert so the error names the conflicting object.
pub(super) fn refuse_taken<'a, T: Logged + 'a>(
    others: impl IntoIterator<Item = &'a T>,
    new: &T,
) -> Result<(), Problem> {
    let name = new.handle().unwrap_or_default().to_lowercase();
    let mut others = others.into_iter().filter(|other| other.id() != new.id());
    let taken = |other: &T| other.handle().filter(|taken| taken.to_lowercase() == name);
    match others.find_map(taken) {
        Some(taken) => {
            let what = format!("{:?}", T::OBJECT).to_lowercase();
            Err(Problem::name_taken(&what, taken))
        }
        None => Ok(()),
    }
}

pub(super) struct Recorded {
    pub scope: Scope,
    pub object: ObjectKind,
    pub id: Uuid,
    pub handle: Option<String>,
    pub op: Op,
    pub changed: Value,
}

impl Recorded {
    pub fn new<T: Logged>(scope: Scope, before: Option<&T>, after: Option<&T>) -> Option<Self> {
        let op = match (before, after) {
            (None, _) => Op::Create,
            (Some(before), Some(after)) => before.update(after),
            (Some(_), None) => Op::Delete,
        };
        let changed = difference(&fields(before), &fields(after));
        if changed.is_empty() {
            return None;
        }
        let object = after.or(before)?;
        Some(Self {
            scope,
            object: T::OBJECT,
            id: object.id(),
            handle: object.handle(),
            op,
            changed: Value::Object(changed),
        })
    }

    pub fn erased<T: Logged>(scope: Scope, object: &T) -> Self {
        Self {
            scope,
            object: T::OBJECT,
            id: object.id(),
            handle: object.handle(),
            op: Op::Delete,
            changed: json!({}),
        }
    }
}

fn fields<T: Logged>(object: Option<&T>) -> Map<String, Value> {
    let Some(object) = object else {
        return Map::new();
    };
    match serde_json::to_value(object) {
        Ok(Value::Object(mut fields)) => {
            fields.retain(|name, _| !T::LEFT_OUT.contains(&name.as_str()));
            fields
        }
        other => unreachable!("an API object serializes to a JSON object: {other:?}"),
    }
}

fn difference(before: &Map<String, Value>, after: &Map<String, Value>) -> Map<String, Value> {
    let names = before
        .keys()
        .chain(after.keys().filter(|name| !before.contains_key(*name)));
    names
        .filter_map(|name| {
            let from = before.get(name).unwrap_or(&Value::Null);
            let to = after.get(name).unwrap_or(&Value::Null);
            (from != to).then(|| (name.clone(), json!({ "from": from, "to": to })))
        })
        .collect()
}

pub async fn list(tx: &mut Tx, query: &ChangesQuery) -> Result<Changes, Error> {
    let head = tx.seq;
    if query.after > head {
        return Err(not_yet(head).into());
    }
    let mut misses = topos_api::Misses::default();
    let issue_id = match &query.issue {
        Some(issue) => {
            let found = issue::resolve(tx, issue).await?;
            misses.check("issue", found).map(Some)
        }
        None => Some(None),
    };
    let team_id = match &query.team {
        Some(team) => {
            let names = names::load(tx).await?;
            let found = names.team(team).map(|team| team.id);
            misses.check("team", found).map(Some)
        }
        None => Some(None),
    };
    let (Some(issue_id), Some(team_id)) = (issue_id, team_id) else {
        return Err(misses.into_problem().into());
    };
    let limit = limit(query.limit);
    let rows = sqlx::query!(
        r#"select c.seq, c.at, m.username as "username?", c.agent, c.client,
                  c.op as "op: Op", c.object as "object: ObjectKind", c.object_id, c.handle,
                  o.key as "team?", t.key || '-' || i.number as issue, c.changed
           from changes c
           left join members m on m.id = c.user_id
           left join teams o on o.id = c.team_id
           left join issues i on i.id = c.issue_id
           left join teams t on t.id = i.team_id
           where c.seq > $1
             and ($2::uuid is null or c.issue_id = $2 or c.op = 'reset')
             -- An issue that left the team is a change of both teams.
             and ($3::uuid is null or c.team_id = $3 or c.op = 'reset' or exists (
               select from team_keys k
               where k.team_id = $3 and k.key = c.changed #>> '{team,from}'))
           order by c.seq limit $4"#,
        query.after,
        issue_id as _,
        team_id as _,
        limit,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    let items: Vec<_> = rows
        .into_iter()
        .map(|row| Change {
            seq: row.seq,
            at: row.at.to_jiff(),
            actor: Actor {
                user: row.username,
                agent: row.agent,
                client: row.client,
            },
            op: row.op,
            object: row.object,
            id: row.object_id,
            handle: row.handle,
            team: row.team,
            issue: row.issue,
            changed: match row.changed {
                Value::Object(changed) => changed,
                other => unreachable!("the log holds objects: {other}"),
            },
        })
        .collect();
    let full = i64::try_from(items.len()).is_ok_and(|n| n == limit);
    let next_after = items.last().filter(|_| full).map_or(head, |last| last.seq);
    Ok(Changes {
        items,
        next_after,
        head,
    })
}

fn not_yet(head: i64) -> Problem {
    let message =
        format!("The newest change is {head}. After a restored backup, read everything again.");
    let code = topos_api::FieldCode::InvalidValue;
    Problem::invalid(vec![topos_api::FieldError::new("after", code, message)])
}
