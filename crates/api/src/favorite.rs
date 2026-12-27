use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{Call, IssueId, ObjectKind, Page, ProjectId, ViewId};

/// Per-member sidebar bookmark; private to the member and excluded from the change log.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Favorite {
    /// `view`, `project`, or `issue`.
    pub object: ObjectKind,
    pub id: Uuid,
}

impl Favorite {
    pub const fn view(id: ViewId) -> Self {
        let object = ObjectKind::View;
        Self { object, id: id.0 }
    }

    pub const fn project(id: ProjectId) -> Self {
        let object = ObjectKind::Project;
        Self { object, id: id.0 }
    }

    pub const fn issue(id: IssueId) -> Self {
        let object = ObjectKind::Issue;
        Self { object, id: id.0 }
    }

    pub fn list() -> Call<Page<Self>> {
        Call::get(["favorites"])
    }

    fn path(self) -> [String; 3] {
        let kind = match self.object {
            ObjectKind::View => "views",
            ObjectKind::Project => "projects",
            _ => "issues",
        };
        ["favorites".to_owned(), kind.to_owned(), self.id.to_string()]
    }

    pub fn add(self) -> Call<Self> {
        Call::put(self.path().iter().map(String::as_str))
    }

    pub fn remove(self) -> Call<()> {
        Call::delete(self.path().iter().map(String::as_str))
    }
}
