//! An issue as text.

use topos_api::{
    Change, DescriptionVersion, Issue, IssueContext, Issues, Op, RelatedIssue, SearchResult,
    SubIssues,
};

use crate::change::trail;
use crate::inbox;
use crate::output::{Text, at, by, quoted};

impl Text for Issue {
    fn text(&self) -> String {
        let priority = serde_json::json!(self.priority);
        let labels = match &self.labels[..] {
            [] => String::new(),
            labels => format!("  [{}]", labels.join(", ")),
        };
        let trash = self.trashed_at.map_or("", |_| "  (in the trash)");
        let similar = self.similar.iter().map(|found| {
            let SearchResult {
                key, status, title, ..
            } = found;
            format!("\n  {key}  {status}  {title}")
        });
        let similar: String = similar.collect();
        let similar = match similar.as_str() {
            "" => similar,
            _ => format!("\nsimilar:{similar}"),
        };
        format!(
            "{}  {}  {}  {}  {}{labels}{trash}{similar}",
            self.key,
            self.status,
            priority.as_str().unwrap_or_default(),
            self.assignee.as_deref().unwrap_or("-"),
            self.title
        )
    }
}

pub fn whole(context: &IssueContext, history: &[Change]) -> String {
    let issue = &context.issue;
    let SubIssues { total, closed } = issue.sub_issues;
    let author = by(&issue.created_by);
    let read = match &issue.read {
        Some(read) if read.current => format!("{}, this text", read.user),
        Some(read) => format!("{}, an earlier text", read.user),
        None => "nobody".to_owned(),
    };
    let facts = [
        Some(issue.text()),
        issue
            .trashed_at
            .map(|when| format!("in the trash since: {}", at(when))),
        issue.due_date.map(|day| format!("due: {day}")),
        issue.estimate.map(|size| format!("estimate: {size}")),
        Some(format!("created: {} by {author}", at(issue.created_at))),
        Some(format!("updated: {}", at(issue.updated_at))),
        Some(format!("read by a person: {read}")),
        Some(format!("followed by: {}", inbox::names(&context.followers))),
        Some(format!("url: {}", issue.url)),
        (total > 0).then(|| format!("sub-issues: {closed} of {total} closed")),
        issue
            .project
            .as_ref()
            .map(|name| format!("project: {name}")),
        issue
            .milestone
            .as_ref()
            .map(|name| format!("milestone: {name}")),
        issue
            .cycle
            .as_ref()
            .map(|number| format!("cycle: {number}")),
    ];
    let mut lines: Vec<_> = facts.into_iter().flatten().collect();
    lines.extend(context.issues.iter().map(Text::text));
    for link in &context.links {
        lines.push(format!("link: {}", link.text()));
    }
    for file in &context.files {
        lines.push(format!("file: {}", file.listed()));
    }
    lines.extend(trail(issue, history));
    if let Some(text) = &issue.description {
        let version = issue.description_version;
        let edit = history.iter().rev().find(|change| {
            let to = change.changed.get("descriptionVersion");
            let is_this = to.is_some_and(|to| to["to"] == version);
            change.id == issue.id.0 && change.op == Op::Update && is_this
        });
        let edited = edit.map_or_else(String::new, |edit| {
            format!(", edited {} by {}", at(edit.at), by(&edit.actor))
        });
        lines.push(format!(
            "description, version {version}{edited}:\n{}",
            quoted(text)
        ));
    }
    lines.extend(context.comments.iter().map(Text::listed));
    if context.next_cursor.is_some() {
        let key = &issue.key;
        lines.push(format!("More comments follow: toposctl comment list {key}"));
    }
    lines.join("\n")
}

impl Text for RelatedIssue {
    fn text(&self) -> String {
        let how = serde_json::json!(self.r#type);
        let how = how.as_str().unwrap_or_default().replace('_', " ");
        let trash = if self.trashed { "  (in the trash)" } else { "" };
        format!(
            "{how}: {}  {}  {}{trash}",
            self.key, self.status, self.title
        )
    }
}

impl Text for Issues {
    fn text(&self) -> String {
        let lines: Vec<_> = self.items.iter().map(Text::text).collect();
        lines.join("\n")
    }
}

impl Text for DescriptionVersion {
    fn text(&self) -> String {
        let key = self.from_issue.as_ref();
        let key = key.map_or_else(String::new, |key| format!("{key}  "));
        format!(
            "{key}{}  {} by {}",
            self.version,
            at(self.at),
            by(&self.actor)
        )
    }

    // Raw description only so output can be piped straight back into `--description -`.
    fn whole(&self) -> String {
        self.description.clone()
    }
}
