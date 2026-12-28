use std::fmt::Write as _;

use clap::Args;
use topos_api::{Change, ChangesQuery, ClientError, Issue, ObjectKind, Op, Ref, phrases};

use crate::input;
use crate::output::{Text, at, by};
use crate::session::{ApiSession, CommandResult};

/// List what changed in the workspace after a sequence number, oldest first. The last line has the
/// number to go on from.
#[derive(Args)]
#[command(after_help = "  toposctl changes --after 0 --issue ENG-12")]
pub struct Changes {
    /// Sequence number; 0 is the start (required).
    #[arg(long, value_name = "SEQ", value_parser = input::number::<i64>)]
    after: i64,
    /// Only this issue and its parts.
    #[arg(long, value_name = "ID", value_parser = input::issue)]
    issue: Option<Ref>,
    /// Only this team.
    #[arg(short = 'T', long, value_name = "KEY", value_parser = input::name)]
    team: Option<Ref>,
    /// Wait up to this long for a change (at most 30).
    #[arg(long, value_name = "SECONDS", value_parser = input::number::<u32>)]
    wait: Option<u32>,
    /// 1 to 200 (default 50).
    #[arg(short, long, value_name = "N", value_parser = input::number::<u32>)]
    limit: Option<u32>,
}

impl Changes {
    pub async fn run(self, session: &ApiSession) -> CommandResult {
        let query = ChangesQuery {
            after: self.after,
            limit: self.limit,
            issue: self.issue,
            team: self.team,
            wait: self.wait,
        };
        session.show(Change::list(&query)).await
    }
}

impl Text for topos_api::Changes {
    fn text(&self) -> String {
        let mut lines: Vec<_> = self.items.iter().map(Text::text).collect();
        lines.push(format!(
            "next: {}  (newest: {})",
            self.next_after, self.head
        ));
        lines.join("\n")
    }
}

impl Text for Change {
    fn text(&self) -> String {
        let name = |value: serde_json::Value| value.as_str().unwrap_or_default().to_owned();
        let op = name(serde_json::json!(self.op));
        let object = name(serde_json::json!(self.object));
        let what = match (&self.handle, self.object) {
            (Some(name), ObjectKind::File) => format!("{} {name}", self.id),
            (Some(handle), _) => handle.clone(),
            (None, _) => self.id.to_string(),
        };
        let issue = self
            .issue
            .as_ref()
            .filter(|_| self.object != ObjectKind::Issue);
        let issue = issue.map_or_else(String::new, |issue| format!(" on {issue}"));
        let mut parts = vec![format!(
            "{} {} {} {op} {object} {what}{issue}",
            self.seq,
            self.at,
            by(&self.actor)
        )];
        // Omit initial field diffs on create; callers can inspect the object by handle.
        if op != "create" {
            parts.extend(
                self.changed.iter().map(|(field, change)| {
                    format!("{field}: {} -> {}", change["from"], change["to"])
                }),
            );
        }
        parts.join("; ")
    }
}

/// Every change of an issue and its parts, oldest first.
pub async fn history(session: &ApiSession, issue: &Ref) -> Result<Vec<Change>, ClientError> {
    let mut query = ChangesQuery {
        issue: Some(issue.clone()),
        limit: Some(200),
        ..ChangesQuery::default()
    };
    let mut history = Vec::new();
    loop {
        let page = session.send(&Change::list(&query)).await?;
        history.extend(page.items);
        if page.next_after >= page.head {
            return Ok(history);
        }
        query.after = page.next_after;
    }
}

/// Lines of `issue get` for each text that somebody edited, deleted, put back
/// or merged. `issue activity` has every other change.
pub fn trail(issue: &Issue, history: &[Change]) -> Vec<String> {
    let line = |change: &Change| {
        let did = did(issue, change)?;
        Some(format!(
            "trail: {} {} {did}",
            at(change.at),
            by(&change.actor)
        ))
    };
    history.iter().filter_map(line).collect()
}

/// What a line of the trail says. The issue shows all else as it is now.
fn did(issue: &Issue, change: &Change) -> Option<String> {
    let mut change = change.clone();
    let is_edit = change.object == ObjectKind::Issue && change.op == Op::Update;
    if is_edit {
        let is_text = |field: &str| matches!(field, "title" | "descriptionVersion");
        change.changed.retain(|field, _| is_text(field));
    }
    if matches!(change.object, ObjectKind::Link) || change.op == Op::Create {
        return None;
    }
    let phrases = phrases(issue.id, &change);
    let mut did: Vec<_> = phrases.iter().map(ToString::to_string).collect();
    let last = did.last_mut()?;
    // The commands that read an earlier text or bring something back take these.
    if matches!(change.object, ObjectKind::Comment | ObjectKind::File) {
        _ = write!(last, " {}", change.id);
    }
    let version = ["descriptionVersion", "version"];
    let version = version.iter().find_map(|field| change.changed.get(*field));
    if let Some(version) = version.filter(|_| change.op == Op::Update) {
        _ = write!(last, ", version {} -> {}", version["from"], version["to"]);
    }
    Some(did.join("; "))
}
