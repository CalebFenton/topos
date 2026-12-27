use topos_api::{
    Filter, GroupBy, Imported, Layout, Miss, Name, Names, NewView, ObjectKind, Page, Ref, View,
    ViewId, ViewPatch,
};
use uuid::Uuid;

use crate::change::{Logged, refuse_taken};
use crate::page::whole;
use crate::tx::{Scope, Tx, WriteTx};
use crate::{Error, favorite, issue, names};

impl Logged for View {
    const OBJECT: ObjectKind = ObjectKind::View;

    fn id(&self) -> Uuid {
        self.id.0
    }

    fn handle(&self) -> Option<String> {
        Some(self.name.clone())
    }
}

pub async fn list(tx: &mut Tx) -> Result<Page<View>, Error> {
    let names = names::load(tx).await?;
    Ok(whole(tx, names.views))
}

pub async fn create(tx: &mut WriteTx, new: NewView) -> Result<View, Error> {
    let view = whole_view(new);
    let names = names::load(tx).await?;
    refuse_taken(&names.views, &view)?;
    refuse_unreadable(tx, &names, &view).await?;
    add(tx, &view).await?;
    Ok(view)
}

pub(crate) async fn import(
    tx: &mut WriteTx,
    names: &mut Names,
    new: NewView,
    done: &mut Imported,
) -> Result<(), Error> {
    let view = whole_view(new);
    let name = view.name.to_lowercase();
    let mut known = names.views.iter();
    let known = known.find(|known| known.id == view.id || known.name.to_lowercase() == name);
    let Some(known) = known else {
        add(tx, &view).await?;
        names.views.push(view);
        done.count(1, 0);
        return Ok(());
    };
    let id = known.id;
    if *known == (View { id, ..view.clone() }) {
        done.count(0, 1);
    } else {
        let name = view.name;
        let why = format!("view \"{name}\": it is here and differs");
        done.left_out.push(why);
    }
    Ok(())
}

fn whole_view(new: NewView) -> View {
    let NewView {
        id,
        name,
        filter,
        sort,
        group_by,
        layout,
    } = new;
    View {
        id: id.0.unwrap_or_else(ViewId::new),
        name: name.into_inner(),
        filter: filter.or(String::new()),
        sort: sort.or(View::SORT),
        group_by: group_by.or(GroupBy::default()),
        layout: layout.or(Layout::default()),
    }
}

async fn add(tx: &mut WriteTx, view: &View) -> Result<(), Error> {
    sqlx::query!(
        "insert into views (id, name, filter, sort, group_by, layout)
         values ($1, $2, $3, $4, $5, $6)",
        view.id.0,
        view.name,
        view.filter,
        view.sort.name(),
        view.group_by as _,
        view.layout as _,
    )
    .execute(&mut *tx.db)
    .await?;
    tx.record(Scope::default(), None, Some(view));
    Ok(())
}

pub async fn update(tx: &mut WriteTx, view: &Ref, patch: ViewPatch) -> Result<View, Error> {
    let ViewPatch {
        name,
        filter,
        sort,
        group_by,
        layout,
        expect,
    } = patch;
    let names = names::load(tx).await?;
    let before = names.view(view).map_err(Miss::in_path)?;
    expect.check(before)?;
    let after = View {
        id: before.id,
        name: name.0.map_or_else(|| before.name.clone(), Name::into_inner),
        filter: filter.or(before.filter.clone()),
        sort: sort.or(before.sort),
        group_by: group_by.or(before.group_by),
        layout: layout.or(before.layout),
    };
    refuse_taken(&names.views, &after)?;
    // Only re-validate filter when modified so a view broken by a renamed status can still be renamed.
    if after.filter != before.filter {
        refuse_unreadable(tx, &names, &after).await?;
    }
    sqlx::query!(
        "update views set name = $2, filter = $3, sort = $4, group_by = $5, layout = $6
         where id = $1",
        after.id.0,
        after.name,
        after.filter,
        after.sort.name(),
        after.group_by as _,
        after.layout as _,
    )
    .execute(&mut *tx.db)
    .await?;
    tx.record(Scope::default(), Some(before), Some(&after));
    Ok(after)
}

pub async fn delete(tx: &mut WriteTx, view: &Ref) -> Result<(), Error> {
    let names = names::load(tx).await?;
    let view = names.view(view).map_err(Miss::in_path)?;
    favorite::remove_all(tx, &[view.id.0]).await?;
    sqlx::query!("delete from views where id = $1", view.id.0)
        .execute(&mut *tx.db)
        .await?;
    tx.record(Scope::default(), Some(view), None);
    Ok(())
}

/// Timezone does not affect filter syntax or reference validation.
async fn refuse_unreadable(tx: &mut Tx, names: &Names, view: &View) -> Result<Filter, Error> {
    issue::filter::parse(tx, names, &[&view.filter], &jiff::tz::TimeZone::UTC).await
}
