use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::{Call, Email, Page, Ref, Role};

/// Workspace invitation matched by email on sign-in (carries no secret token).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Invitation {
    /// Handle for this invitation.
    pub email: String,
    pub role: Role,
    /// Username of the inviting admin.
    pub invited_by: String,
    pub created_at: Timestamp,
    pub expires_at: Timestamp,
    /// Present only in the creation response. False if email delivery failed; the invitation still holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(value_type = bool, required = false))]
    pub email_sent: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(
    example = json!({ "emails": ["dora@example.com"], "role": "member" })))]
pub struct NewInvitations {
    /// Atomic batch (1 to 50). Re-inviting an existing address updates its role and resends mail;
    /// inviting an active member returns 422.
    #[cfg_attr(feature = "schema", schema(min_items = 1, max_items = 50))]
    pub emails: Vec<Email>,
    pub role: Role,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Invitations {
    pub items: Vec<Invitation>,
}

impl Invitation {
    pub fn list() -> Call<Page<Self>> {
        Call::get(["invitations"])
    }

    pub fn create(new: &NewInvitations) -> Call<Invitations> {
        Call::post(["invitations"], new)
    }

    pub fn delete(email: &Ref) -> Call<()> {
        Call::delete(["invitations", email.as_str()])
    }
}
