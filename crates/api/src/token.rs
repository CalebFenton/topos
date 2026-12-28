use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::{Call, Field, Name, Page, Ref, TokenId};

/// Workspace-scoped API token belonging to one user.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Token {
    pub id: TokenId,
    /// Handle and `actor.client` value for writes made with this token.
    pub name: String,
    pub kind: TokenKind,
    pub created_at: Timestamp,
    /// Updated at one-minute granularity; `null` if never used.
    pub last_used_at: Option<Timestamp>,
    pub expires_at: Option<Timestamp>,
    /// Bearer secret; returned only in the creation response.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(value_type = String, required = false))]
    pub secret: Option<String>,
}

/// `agent`: marks writes as agent-authored and blocks changes to users, invitations, other tokens,
/// GitHub, and workspace settings. `read_only`: rejects all writes. `person`: full user
/// permissions except creating tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "sqlx",
    derive(sqlx::Type),
    sqlx(type_name = "text", rename_all = "snake_case")
)]
pub enum TokenKind {
    Agent,
    ReadOnly,
    Person,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({ "name": "codex@laptop", "kind": "agent" })))]
pub struct NewToken {
    /// Unique among the caller's tokens.
    pub name: Name,
    pub kind: TokenKind,
    /// Never expires when omitted.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub expires_at: Field<Timestamp>,
}

impl Token {
    pub fn list() -> Call<Page<Self>> {
        Call::get(["tokens"])
    }

    pub fn create(new: &NewToken) -> Call<Self> {
        Call::post(["tokens"], new)
    }

    pub fn delete(token: &Ref) -> Call<()> {
        Call::delete(["tokens", token.as_str()])
    }
}
