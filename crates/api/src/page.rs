use serde::{Deserialize, Serialize};

/// List page. Only issues and comments paginate; all other lists return every item with `nextCursor: null`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Page<T> {
    pub items: Vec<T>,
    /// Pass as `cursor` with the same filter and sort for the next page; `null` on the last page.
    pub next_cursor: Option<String>,
    /// Latest workspace change sequence when the first page was read.
    pub head: i64,
}
