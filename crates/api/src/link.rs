use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::problem::open_enum;
use crate::{Actor, Call, Field, LinkId, Page, Ref, Title};

/// External URL attached to an issue; unique per `(issue, url)`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Link {
    pub id: LinkId,
    /// Issue key.
    pub issue: String,
    /// Normalized URL (may differ from the raw input).
    pub url: String,
    pub title: Option<String>,
    /// GitHub pull request state, or `null` for non-PR links.
    #[serde(default)]
    pub pull_request: Option<PullRequestState>,
    pub created_by: Actor,
    pub created_at: Timestamp,
}

open_enum!(
    /// Ordered by pull request lifecycle so concurrent webhook events with identical timestamps
    /// break ties deterministically.
    PullRequestState {
        Draft,
        Open,
        /// Closed without merging.
        Closed,
        Merged,
    }
);

impl PullRequestState {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Open => "open",
            Self::Closed => "closed",
            Self::Merged => "merged",
            Self::Unknown => "unknown",
        }
    }
}

/// Normalized `http` or `https` URL (max 2,000 bytes).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(min_length = 1, max_length = 2000))]
pub struct LinkUrl(String);

impl LinkUrl {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn site(&self) -> &str {
        site_of(&self.0)
    }
}

/// Extracts host from a pre-normalized `LinkUrl` without reparsing (hot path for 100k-issue filters).
pub(crate) fn site_of(url: &str) -> &str {
    let after_scheme = url.split_once("://").map_or(url, |(_, rest)| rest);
    let end = after_scheme.find(['/', '?', '#']);
    let authority = &after_scheme[..end.unwrap_or(after_scheme.len())];
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    // Avoid splitting bracketed IPv6 literals on internal colons.
    match host.rsplit_once(':') {
        Some((host, port)) if !port.ends_with(']') => host,
        _ => host,
    }
}

impl TryFrom<String> for LinkUrl {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let url = Url::parse(text.trim())
            .map_err(|_| "It must be a whole URL, such as https://github.com/acme/api/pull/7.")?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err("It must start with https:// or http://.".to_owned());
        }
        if url.as_str().len() > 2000 {
            return Err("It is longer than 2000 bytes.".to_owned());
        }
        Ok(Self(url.into()))
    }
}

impl std::str::FromStr for LinkUrl {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        Self::try_from(text.to_owned())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "schema", schema(example = json!({
    "url": "https://github.com/acme/api/pull/7", "title": "Keep the reset token for one hour"
})))]
pub struct PutLink {
    pub url: LinkUrl,
    /// Preserves an existing link's title when omitted.
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub title: Field<Option<Title>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::IntoParams))]
#[cfg_attr(feature = "schema", into_params(parameter_in = Query))]
pub struct DeleteLink {
    #[cfg_attr(
        feature = "schema",
        param(example = "https://github.com/acme/api/pull/7")
    )]
    pub url: LinkUrl,
}

impl Link {
    pub fn list(issue: &Ref) -> Call<Page<Self>> {
        Call::get(["issues", issue.as_str(), "links"])
    }

    pub fn put(issue: &Ref, link: &PutLink) -> Call<Self> {
        Call::put(["issues", issue.as_str(), "links"]).body(link)
    }

    pub fn delete(issue: &Ref, url: LinkUrl) -> Call<()> {
        Call::delete(["issues", issue.as_str(), "links"]).query(&DeleteLink { url })
    }
}
