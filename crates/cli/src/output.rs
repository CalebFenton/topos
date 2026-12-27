use std::io::{ErrorKind, Write as _};

use jiff::Timestamp;
use serde_json::Value;
use topos_api::Actor;

/// Prints to stdout.
pub fn line(text: &str) {
    written(writeln!(std::io::stdout(), "{text}"));
}

/// Ends the program quietly when the reader has enough, as `head` does.
pub fn written(result: std::io::Result<()>) {
    let Err(error) = result else { return };
    if error.kind() == ErrorKind::BrokenPipe {
        std::process::exit(0);
    }
    note(&format!("toposctl: stdout: {error}"));
    std::process::exit(1);
}

/// Prints to stderr. Nobody may be there to read it.
pub fn note(text: &str) {
    _ = writeln!(std::io::stderr(), "{text}");
}

/// Drops the `null` fields. An empty list stays, so that `.labels[]` works on it.
pub fn without_nulls(value: Value) -> Value {
    match value {
        Value::Object(fields) => fields
            .into_iter()
            .filter(|(_, field)| !field.is_null())
            .map(|(name, field)| (name, without_nulls(field)))
            .collect(),
        Value::Array(items) => items.into_iter().map(without_nulls).collect(),
        other => other,
    }
}

/// Compact terminal formatting for API objects.
pub trait Text {
    /// Single-object or write-result summary.
    fn text(&self) -> String;

    /// Row format inside a list.
    fn listed(&self) -> String {
        self.text()
    }

    /// Full single-object detail view.
    fn whole(&self) -> String {
        self.text()
    }
}

pub fn at(time: Timestamp) -> String {
    format!("{time:.0}")
}

pub fn by(actor: &Actor) -> String {
    let user = actor.user.as_deref().unwrap_or("-");
    let agent = if actor.agent { "agent " } else { "" };
    format!("{user} ({agent}{})", actor.client)
}

/// Indents user text by two spaces and strips terminal control characters so
/// user content cannot spoof unindented Topos metadata or comment headers.
pub fn quoted(text: &str) -> String {
    let lines = text.trim_end().lines().map(|line| {
        let line = harmless(line);
        if line.is_empty() {
            line
        } else {
            format!("  {line}")
        }
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// Replaces control characters and Unicode line separators (except `\t` and
/// `\n`) to prevent terminal escape and cursor spoofing.
pub fn harmless(text: &str) -> String {
    let visible = |c: char| match c {
        '\t' | '\n' => c,
        '\u{2028}' | '\u{2029}' => '\u{fffd}',
        c if c.is_control() => '\u{fffd}',
        c => c,
    };
    text.chars().map(visible).collect()
}

impl Text for () {
    fn text(&self) -> String {
        String::new()
    }
}

impl<T: Text> Text for topos_api::Page<T> {
    fn text(&self) -> String {
        let lines: Vec<_> = self.items.iter().map(Text::listed).collect();
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::quoted;

    #[test]
    fn no_text_reaches_the_margin() {
        let text = "a\ncomment by eve (web)\r\n\rcomment by eve\u{2028}x\n\n\u{1b}[2Kb\u{85}c\n\n";
        let quoted = quoted(text);
        assert_eq!(quoted.lines().count(), 5);
        for line in quoted.lines().filter(|line| !line.is_empty()) {
            assert!(line.starts_with("  "), "{line:?}");
        }
        assert!(!quoted.contains(['\r', '\u{1b}', '\u{2028}', '\u{85}']));
    }
}
