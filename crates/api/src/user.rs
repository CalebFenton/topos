use serde::{Deserialize, Serialize};

use crate::{Call, Expect, Field, Name, Page, Ref, UserId, Username};

/// Active or former workspace member.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct User {
    pub id: UserId,
    pub username: String,
    pub name: String,
    pub email: String,
    pub role: Role,
    /// False for former members.
    pub active: bool,
    /// True if unread inbox notifications are emailed as a digest.
    #[serde(default)]
    pub mail: bool,
}

/// `admin` can also manage users, invitations, GitHub, and workspace settings.
/// Every member can read all teams.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "sqlx",
    derive(sqlx::Type),
    sqlx(type_name = "text", rename_all = "lowercase")
)]
pub enum Role {
    Admin,
    Member,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({ "name": "Ann Okafor" })))]
pub struct UserPatch {
    /// Self only.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub name: Field<Name>,
    /// Self only. Former usernames keep resolving and are never reassigned.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub username: Field<Username>,
    /// Self only. Emails unread notifications in one digest after `TOPOS_MAIL_DELAY` (default 30 min).
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub mail: Field<bool>,
    /// Admin only.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub role: Field<Role>,
    #[serde(default, skip_serializing_if = "Expect::is_empty")]
    pub expect: Expect,
}

impl User {
    pub fn list() -> Call<Page<Self>> {
        Call::get(["users"])
    }

    pub fn get(user: &Ref) -> Call<Self> {
        Call::get(["users", user.as_str()])
    }

    pub fn update(user: &Ref, patch: &UserPatch) -> Call<Self> {
        Call::patch(["users", user.as_str()], patch)
    }

    pub fn remove(user: &Ref) -> Call<Self> {
        Call::delete(["users", user.as_str()])
    }
}
