use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::{Call, CodeId, Email, Field, Name, Role, User, Username};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Account {
    pub email: String,
    pub workspaces: Vec<Membership>,
    pub invitations: Vec<PendingInvitation>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Membership {
    /// Sent in `Topos-Workspace` and used as the URL prefix: 3 to 48 lowercase letters, digits, and hyphens.
    pub slug: String,
    pub name: String,
    pub role: Role,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct PendingInvitation {
    pub slug: String,
    pub name: String,
    pub role: Role,
    /// Name of the inviting admin.
    pub invited_by: String,
    pub expires_at: Timestamp,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({ "email": "ann@example.com" })))]
pub struct CodeRequest {
    pub email: Email,
}

/// Returned identically for every address, including ones that receive no email.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SignInCodeChallenge {
    pub id: CodeId,
    pub expires_at: Timestamp,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(
    example = json!({ "id": "0193a7c2-5b1e-7d3a-9f44-2b6c1e8a7f10", "code": "01234567" })))]
pub struct SignIn {
    /// Returned by `POST /sign-in-codes`.
    pub id: CodeId,
    pub code: SignInCode,
}

/// Eight-digit code from the sign-in email.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(pattern = "^[0-9]{8}$"))]
pub struct SignInCode(pub String);

impl SignInCode {
    /// Must equal the schema's `pattern` above, which takes only a literal.
    pub const PATTERN: &str = "^[0-9]{8}$";
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::IntoParams))]
#[cfg_attr(feature = "schema", into_params(parameter_in = Query))]
pub struct SignOut {
    /// `true` also ends the sessions in all other browsers.
    #[serde(default)]
    pub everywhere: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(
    example = json!({ "workspaceSlug": "acme", "name": "Ann Okafor" })))]
pub struct AcceptInvitation {
    /// `slug` of the invitation in `GET /account`.
    pub workspace_slug: String,
    pub name: Name,
    /// 1 to 32 lowercase letters, digits, `.`, `_`, or `-`, starting with a letter or digit.
    /// Derived from the email if omitted; returning members keep their prior username.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub username: Field<Username>,
}

impl Account {
    pub fn get() -> Call<Self> {
        Call::get(["account"])
    }

    pub fn request_code(request: &CodeRequest) -> Call<SignInCodeChallenge> {
        Call::post(["sign-in-codes"], request)
    }

    pub fn sign_in(sign_in: &SignIn) -> Call<Self> {
        Call::post(["sessions"], sign_in)
    }

    pub fn sign_out(query: &SignOut) -> Call<()> {
        Call::delete(["sessions", "current"]).query(query)
    }

    pub fn join(accept: &AcceptInvitation) -> Call<User> {
        Call::post(["account", "memberships"], accept)
    }

    pub fn decline(workspace: &str) -> Call<()> {
        Call::delete(["account", "invitations", workspace])
    }
}
