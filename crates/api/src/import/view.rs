use super::stored;
use crate::{Field, NewView, View};

impl From<View> for NewView {
    fn from(view: View) -> Self {
        let View {
            id,
            name,
            filter,
            sort,
            group_by,
            layout,
        } = view;
        Self {
            id: Field(Some(id)),
            name: stored(name),
            filter: Field(Some(filter)),
            sort: Field(Some(sort)),
            group_by: Field(Some(group_by)),
            layout: Field(Some(layout)),
        }
    }
}
