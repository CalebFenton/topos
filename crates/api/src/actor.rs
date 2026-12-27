use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Actor {
    /// Username, or `null` for automated system and integration writes (such as Topos or GitHub).
    pub user: Option<String>,
    /// True for `agent` tokens and external integrations.
    pub agent: bool,
    /// Token name, `web`, `topos`, or an integration identifier such as `GitHub acme/api#7`.
    pub client: String,
}
