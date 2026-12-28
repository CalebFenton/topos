use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

mod phrase;

pub use phrase::{Phrase, phrases};

use crate::problem::open_enum;
use crate::{Actor, Call, Ref};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Change {
    pub seq: i64,
    pub at: Timestamp,
    pub actor: Actor,
    pub op: Op,
    pub object: ObjectKind,
    pub id: Uuid,
    /// Object handle at the time of the change; `null` for comments and links. For a file, its
    /// name: refer to the file by `id`.
    pub handle: Option<String>,
    /// Team key for team-scoped objects (required to interpret status handles).
    pub team: Option<String>,
    /// Present on changes to an issue or its parts.
    pub issue: Option<String>,
    /// `{field: {from, to}}`; long text fields record version numbers instead of text.
    pub changed: Map<String, Value>,
}

open_enum!(Op {
    Create,
    Update,
    /// Issue, comment, or file moved to the trash.
    Trash,
    /// Issue, comment, or file restored from the trash.
    Restore,
    /// Object permanently deleted.
    Delete,
    /// Prior log entries do not lead to current state; reload from scratch.
    Reset,
});

open_enum!(ObjectKind {
    Workspace,
    User,
    Team,
    Status,
    Label,
    View,
    Project,
    Milestone,
    Cycle,
    Issue,
    Comment,
    Link,
    File,
});

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Changes {
    pub items: Vec<Change>,
    /// Pass as `after` on the next call.
    pub next_after: i64,
    /// Latest change sequence number in the workspace.
    pub head: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::IntoParams))]
#[cfg_attr(feature = "schema", into_params(parameter_in = Query))]
pub struct ChangesQuery {
    /// Sequence number to resume from; `0` starts at the beginning of the log.
    #[cfg_attr(feature = "schema", param(minimum = 0, example = 0))]
    pub after: i64,
    /// Default: 50 (range 1 to 200).
    #[cfg_attr(feature = "schema", param(minimum = 1, maximum = 200))]
    pub limit: Option<u32>,
    /// Restrict to changes on this issue and its parts.
    pub issue: Option<Ref>,
    /// Restrict to changes in this team.
    pub team: Option<Ref>,
    /// Seconds to long-poll when no rows match yet (range 0 to 30).
    #[cfg_attr(feature = "schema", param(minimum = 0, maximum = 30))]
    pub wait: Option<u32>,
}

impl Change {
    pub fn list(query: &ChangesQuery) -> Call<Changes> {
        Call::get(["changes"]).query(query)
    }
}
