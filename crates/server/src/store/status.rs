use topos_api::{
    Color, Names, NewStatus, ObjectKind, Page, Problem, ProblemType, Ref, Status, StatusDelete,
    StatusId, StatusPatch, Team, UnresolvedRef, UnresolvedRefs,
};
use uuid::Uuid;

use crate::store::change::{Logged, refuse_taken};
use crate::store::page::whole;
use crate::store::position::{index, place, take};
use crate::store::team::scope;
use crate::store::tx::{Tx, WriteTx};
use crate::store::{Error, issue, names};

impl Logged for Status {
    const OBJECT: ObjectKind = ObjectKind::Status;

    fn id(&self) -> Uuid {
        self.id.0
    }

    fn handle(&self) -> Option<String> {
        Some(self.name.clone())
    }
}

pub async fn list(tx: &mut Tx, team: &Ref) -> Result<Page<Status>, Error> {
    let names = names::load(tx).await?;
    let team = names.team(team).map_err(UnresolvedRef::in_path)?;
    Ok(whole(tx, team.statuses.clone()))
}

pub async fn get(tx: &mut Tx, team: &Ref, status: &Ref) -> Result<Status, Error> {
    let names = names::load(tx).await?;
    Ok(named(&names, team, status)?.1.clone())
}

pub async fn create(tx: &mut WriteTx, team: &Ref, new: NewStatus) -> Result<Status, Error> {
    let NewStatus {
        id,
        name,
        category,
        position,
        color,
        review,
    } = new;
    let names = names::load(tx).await?;
    let team = names.team(team).map_err(UnresolvedRef::in_path)?;
    let status = Status {
        id: id.0.unwrap_or_else(StatusId::new),
        name: name.into_inner(),
        category,
        position: 0,
        color: color.or(Color::default()),
        review: review.or(false),
    };
    refuse_taken(&team.statuses, &status)?;
    let id = status.id;
    let mut after = team.statuses.clone();
    let place = position.0.map_or(after.len(), |p| place(p, after.len()));
    after.insert(place, status);
    save(tx, team, after, id).await
}

pub async fn update(
    tx: &mut WriteTx,
    team: &Ref,
    status: &Ref,
    patch: StatusPatch,
) -> Result<Status, Error> {
    let StatusPatch {
        name,
        position,
        color,
        review,
        expect,
    } = patch;
    let names = names::load(tx).await?;
    let (team, status) = named(&names, team, status)?;
    expect.check(status)?;
    let mut after = team.statuses.clone();
    let (now, mut status) = take(&mut after, status.id.0);
    if let Some(name) = name.0 {
        status.name = name.into_inner();
    }
    status.color = color.or(status.color);
    status.review = review.or(status.review);
    refuse_taken(&after, &status)?;
    let id = status.id;
    let place = position.0.map_or(now, |p| place(p, after.len()));
    after.insert(place, status);
    save(tx, team, after, id).await
}

pub async fn delete(
    tx: &mut WriteTx,
    team: &Ref,
    status: &Ref,
    query: &StatusDelete,
) -> Result<(), Error> {
    let names = names::load(tx).await?;
    let (team, status) = named(&names, team, status)?;
    let mut after = team.statuses.clone();
    take(&mut after, status.id.0);
    if team.default_status == status.name {
        let detail = format!(
            "New issues of the team get \"{}\". Give the team another `defaultStatus` first.",
            status.name
        );
        return Err(Problem::new(ProblemType::DefaultStatus, detail).into());
    }
    if !after.iter().any(|other| other.category == status.category) {
        let detail = format!(
            "\"{}\" is the team's last status of its category. Create another one first.",
            status.name
        );
        return Err(Problem::new(ProblemType::LastInCategory, detail).into());
    }
    let move_to = match &query.move_to {
        None => None,
        Some(name) => {
            let mut unresolved = UnresolvedRefs::default();
            let found = names.status(team, name).map(|to| to.id);
            let Some(to) = unresolved.check("moveTo", found) else {
                return Err(unresolved.into_problem().into());
            };
            after.iter().find(|status| status.id == to)
        }
    };
    issue::change_status(tx, &names, team.id, status, move_to).await?;
    save(tx, team, after, status.id).await?;
    Ok(())
}

async fn save(
    tx: &mut WriteTx,
    team: &Team,
    mut after: Vec<Status>,
    id: StatusId,
) -> Result<Status, Error> {
    let before = &team.statuses;
    for (place, status) in after.iter_mut().enumerate() {
        status.position = index(place);
    }
    for gone in before
        .iter()
        .filter(|old| after.iter().all(|new| new.id != old.id))
    {
        sqlx::query!("delete from statuses where id = $1", gone.id.0)
            .execute(&mut *tx.db)
            .await?;
        tx.record(scope(team.id), Some(gone), None);
    }
    for status in &after {
        let old = before.iter().find(|old| old.id == status.id);
        if old == Some(status) {
            continue;
        }
        if old.is_some() {
            sqlx::query!(
                "update statuses set name = $2, position = $3, color = $4, review = $5 where id = $1",
                status.id.0,
                status.name,
                status.position,
                status.color.0,
                status.review,
            )
            .execute(&mut *tx.db)
            .await?;
        } else {
            sqlx::query!(
                "insert into statuses (id, team_id, name, category, position, color, review)
                 values ($1, $2, $3, $4, $5, $6, $7)",
                status.id.0,
                team.id.0,
                status.name,
                status.category as _,
                status.position,
                status.color.0,
                status.review,
            )
            .execute(&mut *tx.db)
            .await?;
        }
        tx.record(scope(team.id), old, Some(status));
    }
    let now = after.into_iter().chain(before.iter().cloned());
    Ok(now
        .into_iter()
        .find(|status| status.id == id)
        .expect("the status is in the team, before or after"))
}

fn named<'a>(
    names: &'a Names,
    team: &Ref,
    status: &Ref,
) -> Result<(&'a Team, &'a Status), Problem> {
    let team = names.team(team).map_err(UnresolvedRef::in_path)?;
    let status = names.status(team, status).map_err(UnresolvedRef::in_path)?;
    Ok((team, status))
}
