use serde::{Deserialize, Serialize};

use crate::{Call, Category, CommentId, IssueId, Ref};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SearchResult {
    pub id: IssueId,
    pub key: String,
    pub title: String,
    pub status: String,
    pub category: Category,
    pub matched_in: MatchedIn,
    /// Comment ID when matched in or via a comment: `matchedIn` is `comment`, or `semantic` and a
    /// comment is nearest.
    pub comment: Option<CommentId>,
    /// Semantic similarity score (1 is identical; `null` for lexical matches). Not a percentage;
    /// responses fill up to `limit` even with distant matches, so inspect titles.
    pub similarity: Option<f32>,
    /// Single-line excerpt from the description or matching comment, from the passage that matched;
    /// `null` if no description.
    pub snippet: Option<String>,
}

/// Issues that a search found, best match first. There is no next page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SearchPage {
    pub items: Vec<SearchResult>,
    /// Always `null`.
    pub next_cursor: Option<String>,
    /// Latest workspace change sequence when the page was read.
    pub head: i64,
    /// Descriptions and comments whose present text is not yet found by meaning, such as after a
    /// large batch. While it is not 0, a missing issue may exist.
    pub pending_vectors: u64,
}

/// Highest-precedence match source: `key` (exact issue key), `title` (all words in title),
/// `description` (all words across title and description), `comment` (all words across title and
/// one comment), or `semantic` (vector similarity of a passage of the description or a comment).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(
    feature = "sqlx",
    derive(sqlx::Type),
    sqlx(type_name = "text", rename_all = "lowercase")
)]
pub enum MatchedIn {
    Key,
    Title,
    Description,
    Comment,
    Semantic,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::IntoParams))]
#[cfg_attr(feature = "schema", into_params(parameter_in = Query))]
pub struct SearchQuery {
    /// Keywords or draft text (1 to 2,000 characters). Words match prefixes; `"quoted phrases"`
    /// match exact sequences. Case-insensitive, English-stemmed, stop words ignored, punctuation
    /// splits tokens (`tx.rs` matches `crates/store/src/tx.rs`).
    #[cfg_attr(
        feature = "schema",
        param(min_length = 1, max_length = 2000, example = "login \"by email\"")
    )]
    pub query: String,
    /// Issue list filter (such as `team:ENG -category:canceled`); bare words match titles only.
    pub filter: Option<String>,
    /// Default: 10 (range 1 to 50).
    #[cfg_attr(feature = "schema", param(minimum = 1, maximum = 50))]
    pub limit: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::IntoParams))]
#[cfg_attr(feature = "schema", into_params(parameter_in = Query))]
pub struct SimilarQuery {
    /// Issue list filter (such as `team:ENG -category:canceled`).
    pub filter: Option<String>,
    /// Default: 5 (range 1 to 50).
    #[cfg_attr(feature = "schema", param(minimum = 1, maximum = 50))]
    pub limit: Option<u32>,
}

impl SearchResult {
    /// Max characters accepted in `query`; matches the embedding model's effective input window.
    pub const LONGEST: usize = 2000;

    pub fn search(query: &SearchQuery) -> Call<SearchPage> {
        Call::get(["search"]).query(query)
    }

    pub fn similar(issue: &Ref, query: &SimilarQuery) -> Call<SearchPage> {
        Call::get(["issues", issue.as_str(), "similar"]).query(query)
    }
}
