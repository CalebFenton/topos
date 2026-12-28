use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Call, GroupBy, Layout, Sort};

/// Identifies the caller's agent session (`pi:…`, `claude:…`, `codex:…`, `antigravity:…`,
/// `paseo:…`) or browser page load (`page:…`).
pub const TOPOS_CLIENT_SESSION: &str = "Topos-Client-Session";

/// Identifies which first-party surface sent the request (`cli`, `mcp`, `web`).
pub const TOPOS_CLIENT_SURFACE: &str = "Topos-Client-Surface";

/// Identifies the CLI command (`issue.claim`) or MCP tool (`tool:topos_claim_issue`).
pub const TOPOS_CLIENT_COMMAND: &str = "Topos-Client-Command";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientSurface {
    Cli,
    Mcp,
    Web,
}

impl ClientSurface {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cli => "cli",
            Self::Mcp => "mcp",
            Self::Web => "web",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TelemetryBatch {
    pub events: Vec<ClientEvent>,
}

impl TelemetryBatch {
    pub const MAX_EVENTS: usize = 100;

    pub fn record(&self) -> Call<()> {
        Call::post(["telemetry"], self)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientEvent {
    pub occurred_at: Timestamp,
    #[serde(flatten)]
    pub kind: ClientEventKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandTrigger {
    Key,
    Button,
    Palette,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DraftOutcome {
    Created,
    Abandoned,
    Discarded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SimilarAction {
    Open,
    Related,
    Duplicate,
    Merge,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutosaveOutcome {
    Conflict,
    Refused,
    Offline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictResolution {
    Replaced,
    Discarded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkTelemetry {
    Loaded,
    Offline,
    Recovered,
    Outdated,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "eventName", content = "properties", rename_all = "snake_case")]
pub enum ClientEventKind {
    #[serde(rename_all = "camelCase")]
    Page {
        screen: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layout: Option<Layout>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filter: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sort: Option<Sort>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group_by: Option<GroupBy>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        view: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Command {
        command: String,
        trigger: CommandTrigger,
        acted: bool,
    },
    #[serde(rename_all = "camelCase")]
    Chooser {
        chooser: String,
        query: String,
        shown: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        picked: Option<usize>,
    },
    #[serde(rename_all = "camelCase")]
    NewIssue {
        outcome: DraftOutcome,
        similar_shown: usize,
        similar_opened: usize,
        duration_ms: u64,
    },
    #[serde(rename_all = "camelCase")]
    Similar { shown: usize, action: SimilarAction },
    #[serde(rename_all = "camelCase")]
    Autosave {
        outcome: AutosaveOutcome,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resolution: Option<ConflictResolution>,
    },
    #[serde(rename_all = "camelCase")]
    Link {
        state: LinkTelemetry,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        issues: Option<usize>,
    },
    #[serde(rename_all = "camelCase")]
    Fault {
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        location: Option<String>,
    },
}

impl ClientEventKind {
    pub const fn event_name(&self) -> &'static str {
        match self {
            Self::Page { .. } => "page",
            Self::Command { .. } => "command",
            Self::Chooser { .. } => "chooser",
            Self::NewIssue { .. } => "new_issue",
            Self::Similar { .. } => "similar",
            Self::Autosave { .. } => "autosave",
            Self::Link { .. } => "link",
            Self::Fault { .. } => "fault",
        }
    }

    pub fn properties(&self) -> Value {
        let mut tagged = serde_json::to_value(self).expect("a client event serializes to JSON");
        tagged["properties"].take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_events_round_trip_and_expose_properties() {
        let event = ClientEvent {
            occurred_at: Timestamp::UNIX_EPOCH,
            kind: ClientEventKind::Chooser {
                chooser: "Palette".to_owned(),
                query: "claim".to_owned(),
                shown: 3,
                picked: Some(0),
            },
        };
        let batch = TelemetryBatch {
            events: vec![event.clone()],
        };
        let encoded = serde_json::to_string(&batch).unwrap();
        let decoded: TelemetryBatch = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, batch);
        assert_eq!(event.kind.event_name(), "chooser");
        assert_eq!(event.kind.properties()["chooser"], "Palette");
        assert_eq!(event.kind.properties()["picked"], 0);
    }
}
