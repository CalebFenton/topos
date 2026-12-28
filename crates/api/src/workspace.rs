use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{Call, Expect, Field, Name, Role, TokenKind, WorkspaceId};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Workspace {
    pub id: WorkspaceId,
    /// URL path prefix and `Topos-Workspace` header value.
    pub slug: String,
    pub name: String,
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            id: WorkspaceId(Uuid::nil()),
            slug: String::new(),
            name: String::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({ "name": "Acme Labs" })))]
pub struct WorkspacePatch {
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub name: Field<Name>,
    #[serde(default, skip_serializing_if = "Expect::is_empty")]
    pub expect: Expect,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Me {
    pub user: String,
    pub role: Role,
    /// Workspace slug.
    pub workspace: String,
    /// `null` for browser sessions.
    pub token: Option<CurrentToken>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct CurrentToken {
    pub name: String,
    pub kind: TokenKind,
    pub expires_at: Option<Timestamp>,
}

impl Workspace {
    pub fn get() -> Call<Self> {
        Call::get(["workspace"])
    }

    pub fn update(patch: &WorkspacePatch) -> Call<Self> {
        Call::patch(["workspace"], patch)
    }
}

impl Me {
    pub fn get() -> Call<Self> {
        Call::get(["me"])
    }
}
