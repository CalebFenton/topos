use jiff_sqlx::ToSqlx;
use topos_api::{
    IssueId, Milestone, MilestoneId, MilestonePatch, Name, Names, NewMilestone, ObjectKind, Page,
    Problem, Project, ProjectId, Ref, UnresolvedRef,
};
use uuid::Uuid;

use crate::store::change::{Logged, refuse_taken};
use crate::store::page::whole;
use crate::store::position::{index, place, take};
use crate::store::tx::{Scope, Tx, WriteTx};
use crate::store::{Error, issue, names};

impl Logged for Milestone {
    const OBJECT: ObjectKind = ObjectKind::Milestone;

    fn id(&self) -> Uuid {
        self.id.0
    }

    fn handle(&self) -> Option<String> {
        Some(self.name.clone())
    }
}

pub async fn list(tx: &mut Tx, project: &Ref) -> Result<Page<Milestone>, Error> {
    let names = names::load(tx).await?;
    let project = names.project(project).map_err(UnresolvedRef::in_path)?;
    Ok(whole(tx, project.milestones.clone()))
}

pub async fn get(tx: &mut Tx, project: &Ref, milestone: &Ref) -> Result<Milestone, Error> {
    let names = names::load(tx).await?;
    Ok(named(&names, project, milestone)?.1.clone())
}

pub async fn create(
    tx: &mut WriteTx,
    project: &Ref,
    new: NewMilestone,
) -> Result<Milestone, Error> {
    let NewMilestone {
        id,
        name,
        target_date,
        position,
    } = new;
    let names = names::load(tx).await?;
    let project = names.project(project).map_err(UnresolvedRef::in_path)?;
    let mut others = project.milestones.clone();
    let place = position.0.map_or(others.len(), |p| place(p, others.len()));
    let milestone = Milestone {
        id: id.0.unwrap_or_else(MilestoneId::new),
        project: project.name.clone(),
        name: name.into_inner(),
        target_date: target_date.or(None),
        position: index(place),
    };
    refuse_taken(&others, &milestone)?;
    insert(tx, project.id, &milestone).await?;
    others.insert(place, milestone.clone());
    save(tx, project, others).await?;
    Ok(milestone)
}

async fn insert(tx: &mut WriteTx, project: ProjectId, new: &Milestone) -> Result<(), Error> {
    sqlx::query!(
        "insert into milestones (id, project_id, name, target_date, position)
         values ($1, $2, $3, $4, $5)",
        new.id.0,
        project.0,
        new.name,
        new.target_date.map(ToSqlx::to_sqlx) as _,
        new.position,
    )
    .execute(&mut *tx.db)
    .await?;
    tx.record(Scope::default(), None, Some(new));
    Ok(())
}

pub async fn update(
    tx: &mut WriteTx,
    project: &Ref,
    milestone: &Ref,
    patch: MilestonePatch,
) -> Result<Milestone, Error> {
    let MilestonePatch {
        name,
        target_date,
        position,
        expect,
    } = patch;
    let names = names::load(tx).await?;
    let (project, before) = named(&names, project, milestone)?;
    expect.check(before)?;
    let mut others = project.milestones.clone();
    let (now, _) = take(&mut others, before.id.0);
    let place = position.0.map_or(now, |p| place(p, others.len()));
    let after = Milestone {
        name: name.0.map_or_else(|| before.name.clone(), Name::into_inner),
        target_date: target_date.or(before.target_date),
        position: index(place),
        ..before.clone()
    };
    refuse_taken(&others, &after)?;
    others.insert(place, after.clone());
    save(tx, project, others).await?;
    Ok(after)
}

pub async fn delete(tx: &mut WriteTx, project: &Ref, milestone: &Ref) -> Result<(), Error> {
    let names = names::load(tx).await?;
    let (project, milestone) = named(&names, project, milestone)?;
    let issues: Vec<_> = sqlx::query_scalar!(
        r#"select id as "id: IssueId" from issues where milestone_id = $1 order by id"#,
        milestone.id.0,
    )
    .fetch_all(&mut *tx.db)
    .await?;
    issue::change_all(tx, &names, &issues, |row| row.milestone_id = None).await?;
    sqlx::query!("delete from milestones where id = $1", milestone.id.0)
        .execute(&mut *tx.db)
        .await?;
    tx.record(Scope::default(), Some(milestone), None);
    let mut others = project.milestones.clone();
    take(&mut others, milestone.id.0);
    save(tx, project, others).await
}

async fn save(tx: &mut WriteTx, project: &Project, after: Vec<Milestone>) -> Result<(), Error> {
    for (place, mut milestone) in after.into_iter().enumerate() {
        milestone.position = index(place);
        let mut before = project.milestones.iter();
        let Some(before) = before.find(|old| old.id == milestone.id) else {
            continue;
        };
        if *before == milestone {
            continue;
        }
        sqlx::query!(
            "update milestones set name = $2, target_date = $3, position = $4 where id = $1",
            milestone.id.0,
            milestone.name,
            milestone.target_date.map(ToSqlx::to_sqlx) as _,
            milestone.position,
        )
        .execute(&mut *tx.db)
        .await?;
        tx.record(Scope::default(), Some(before), Some(&milestone));
    }
    Ok(())
}

fn named<'a>(
    names: &'a Names,
    project: &Ref,
    milestone: &Ref,
) -> Result<(&'a Project, &'a Milestone), Problem> {
    let project = names.project(project).map_err(UnresolvedRef::in_path)?;
    let milestone = names
        .milestone(Some(project.id), milestone)
        .map_err(UnresolvedRef::in_path)?;
    Ok((project, milestone))
}
