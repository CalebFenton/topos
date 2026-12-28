use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::{Call, LinkUrl, PullRequestState, Ref};

/// GitHub webhook configuration for this workspace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct GitHub {
    /// Webhook payload URL to register on GitHub.
    pub url: String,
    /// When the current secret was generated; `null` if disconnected.
    pub connected_at: Option<Timestamp>,
    /// Last verified webhook delivery under the current secret.
    pub last_call_at: Option<Timestamp>,
    /// Webhook signing secret; returned only when connecting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(value_type = String, required = false))]
    pub secret: Option<String>,
}

impl GitHub {
    pub fn get() -> Call<Self> {
        Call::get(["integrations", "github"])
    }

    /// Generates a new signing secret, invalidating any prior secret.
    pub fn connect() -> Call<Self> {
        Call::put(["integrations", "github"])
    }

    pub fn disconnect() -> Call<()> {
        Call::delete(["integrations", "github"])
    }
}

/// Subset of a GitHub webhook payload, with the names that GitHub gives its fields. Unknown fields are ignored because GitHub extends payloads.
#[derive(Clone, Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({ "pull_request": {
    "id": 1007,
    "html_url": "https://github.com/acme/api/pull/7",
    "number": 7,
    "title": "ENG-1: Keep the reset token for one hour",
    "state": "open",
    "draft": false,
    "merged_at": null,
    "updated_at": "2026-12-22T12:00:00Z",
    "head": { "ref": "ann/eng-1-reset-token", "repo": { "id": 1, "full_name": "acme/api" } },
    "base": { "ref": "main", "repo": { "id": 1, "full_name": "acme/api" } }
} })))]
pub struct GitHubEvent {
    /// Omitted on non-PR events such as `ping`; Topos ignores those events.
    #[serde(default)]
    pub pull_request: Option<PullRequest>,
}

#[derive(Clone, Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct PullRequest {
    /// Stable GitHub pull request ID (survives repository renames).
    pub id: i64,
    pub html_url: LinkUrl,
    pub number: i64,
    pub title: String,
    /// `open` or `closed`.
    pub state: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub merged_at: Option<Timestamp>,
    pub updated_at: Timestamp,
    pub head: Branch,
    pub base: Branch,
}

#[derive(Clone, Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Branch {
    pub r#ref: String,
    /// `null` if the repository was deleted.
    #[serde(default)]
    pub repo: Option<Repository>,
}

#[derive(Clone, Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Repository {
    pub id: i64,
    pub full_name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct GitHubDeliveryResult {
    /// Issue keys referenced by the pull request.
    pub issues: Vec<String>,
}

impl PullRequest {
    pub fn now(&self) -> PullRequestState {
        match (self.state.as_str(), self.merged_at, self.draft) {
            (_, Some(_), _) => PullRequestState::Merged,
            ("closed", None, _) => PullRequestState::Closed,
            (_, None, true) => PullRequestState::Draft,
            (_, None, false) => PullRequestState::Open,
        }
    }

    pub fn is_from_a_fork(&self) -> bool {
        let id = |branch: &Branch| branch.repo.as_ref().map(|repo| repo.id);
        id(&self.head) != id(&self.base)
    }

    pub fn client(&self) -> String {
        let repo = self.base.repo.as_ref();
        let repo = repo.map_or_default(|repo| repo.full_name.as_str());
        format!("GitHub {repo}#{}", self.number)
    }

    /// Extracts candidate issue keys from title and head branch; callers filter out unknown teams.
    pub fn named(&self) -> Vec<Ref> {
        let mut found: Vec<Ref> = Vec::new();
        for text in [&self.title, &self.head.r#ref] {
            let chunks = text.split(|c: char| !c.is_alphanumeric() && c != '-');
            for chunk in chunks {
                let parts: Vec<_> = chunk.split('-').collect();
                let pairs = parts.windows(2);
                for pair in
                    pairs.filter(|pair| pair[0].starts_with(|c: char| c.is_ascii_alphabetic()))
                {
                    let key = Ref::from(format!("{}-{}", pair[0], pair[1]).to_uppercase());
                    if key.issue_key().is_some() && !found.contains(&key) {
                        found.push(key);
                    }
                }
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn named(title: &str, branch: &str) -> Vec<String> {
        let event = json!({
            "id": 1, "html_url": "https://github.com/acme/api/pull/7", "number": 7, "title": title,
            "state": "open", "updated_at": "2026-12-22T12:00:00Z",
            "head": { "ref": branch }, "base": { "ref": "main" },
        });
        let pull: PullRequest = serde_json::from_value(event).unwrap();
        pull.named().iter().map(ToString::to_string).collect()
    }

    #[test]
    fn a_title_and_a_branch_name_issues() {
        for (title, branch, expected) in [
            ("DEL-12: Fix it", "caleb/del-12-fix-it", &["DEL-12"][..]),
            ("Fix it (ENG-1, ops-2)", "main", &["ENG-1", "OPS-2"]),
            ("Fix it", "eng-7/fix-it", &["ENG-7"]),
            ("Fix it", "fix_ENG-7_now", &["ENG-7"]),
            ("ENG-12abc, XENG-, ENG--3 and ENG 4", "main", &[]),
            ("żENG-3", "v2-eng-12", &["ENG-12"]),
        ] {
            assert_eq!(named(title, branch), expected, "{title} on {branch}");
        }
    }
}
