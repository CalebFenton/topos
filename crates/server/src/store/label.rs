use topos_api::{
    Color, Label, LabelId, LabelPatch, Name, NewLabel, ObjectKind, Page, Ref, UnresolvedRef,
};
use uuid::Uuid;

use crate::store::change::{Logged, refuse_taken};
use crate::store::page::whole;
use crate::store::tx::{Scope, Tx, WriteTx};
use crate::store::{Error, issue, names};

impl Logged for Label {
    const OBJECT: ObjectKind = ObjectKind::Label;

    fn id(&self) -> Uuid {
        self.id.0
    }

    fn handle(&self) -> Option<String> {
        Some(self.name.clone())
    }
}

pub async fn list(tx: &mut Tx) -> Result<Page<Label>, Error> {
    let names = names::load(tx).await?;
    Ok(whole(tx, names.labels))
}

pub async fn get(tx: &mut Tx, label: &Ref) -> Result<Label, Error> {
    let names = names::load(tx).await?;
    Ok(names.label(label).map_err(UnresolvedRef::in_path)?.clone())
}

pub async fn create(tx: &mut WriteTx, new: NewLabel) -> Result<Label, Error> {
    let NewLabel { id, name, color } = new;
    let label = Label {
        id: id.0.unwrap_or_else(LabelId::new),
        name: name.into_inner(),
        color: color.or(Color::default()),
    };
    refuse_taken(&names::load(tx).await?.labels, &label)?;
    sqlx::query!(
        "insert into labels (id, name, color) values ($1, $2, $3)",
        label.id.0,
        label.name,
        label.color.0,
    )
    .execute(&mut *tx.db)
    .await?;
    tx.record(Scope::default(), None, Some(&label));
    Ok(label)
}

pub async fn update(tx: &mut WriteTx, label: &Ref, patch: LabelPatch) -> Result<Label, Error> {
    let LabelPatch {
        name,
        color,
        expect,
    } = patch;
    let names = names::load(tx).await?;
    let before = names.label(label).map_err(UnresolvedRef::in_path)?;
    expect.check(before)?;
    let after = Label {
        id: before.id,
        name: name.0.map_or_else(|| before.name.clone(), Name::into_inner),
        color: color.or(before.color.clone()),
    };
    refuse_taken(&names.labels, &after)?;
    sqlx::query!(
        "update labels set name = $2, color = $3 where id = $1",
        after.id.0,
        after.name,
        after.color.0,
    )
    .execute(&mut *tx.db)
    .await?;
    tx.record(Scope::default(), Some(before), Some(&after));
    Ok(after)
}

pub async fn delete(tx: &mut WriteTx, label: &Ref) -> Result<(), Error> {
    let names = names::load(tx).await?;
    let label = names.label(label).map_err(UnresolvedRef::in_path)?;
    let labeled = issue::with_label(tx, &names, label.id).await?;
    sqlx::query!("delete from labels where id = $1", label.id.0)
        .execute(&mut *tx.db)
        .await?;
    tx.record(Scope::default(), Some(label), None);
    issue::log(tx, &names, &labeled).await?;
    Ok(())
}
