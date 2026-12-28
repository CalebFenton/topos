//! What went wrong, as an exit code, a line of text and a line of JSON.

use std::process::ExitCode;

use serde::Serialize;
use serde_json::{Map, Value, json};
use topos_api::{ClientError, FieldCode, FieldViolation, Problem, ProblemType};
use uuid::Uuid;

/// One for each thing that the caller can do next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// No final answer: run it again.
    Error = 1,
    /// Change the command.
    Usage = 2,
    /// Use one of the names that the message lists.
    NotFound = 3,
    /// Sign in, or ask a person.
    Auth = 4,
    /// Read the present state, and decide again.
    Conflict = 5,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Failure {
    code: Kind,
    exit_code: u8,
    message: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    candidates: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    fields: Vec<Wrong>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_key: Option<String>,
    #[serde(flatten)]
    server: Box<Server>,
    /// Beside the message in text, such as the usage of the command, in place of `candidates`.
    #[serde(skip)]
    pub about: Option<String>,
}

/// What only an answer of the server has.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Server {
    #[serde(skip_serializing_if = "Option::is_none")]
    r#type: Option<ProblemType>,
    #[serde(skip_serializing_if = "Option::is_none")]
    current: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    existing: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retry_after: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    request_id: Option<Uuid>,
}

#[derive(Debug, Serialize)]
struct Wrong {
    #[serde(skip_serializing_if = "Option::is_none")]
    flag: Option<String>,
    /// The API's name, for what has no flag.
    #[serde(skip_serializing_if = "Option::is_none")]
    field: Option<String>,
    code: FieldCode,
    message: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    candidates: Vec<String>,
}

impl Failure {
    pub fn new(code: Kind, message: impl Into<String>) -> Self {
        Self {
            code,
            exit_code: code as u8,
            message: message.into(),
            candidates: Vec::new(),
            fields: Vec::new(),
            retry_key: None,
            server: Box::default(),
            about: None,
        }
    }

    pub fn usage(message: impl Into<String>) -> Self {
        Self::new(Kind::Usage, message)
    }

    pub fn auth(message: impl Into<String>) -> Self {
        Self::new(Kind::Auth, message)
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(Kind::Conflict, message)
    }

    pub fn io(what: &str, error: &impl std::fmt::Display) -> Self {
        Self::new(Kind::Error, format!("{what}: {error}."))
    }

    /// With the names that would do, and what text shows in their place.
    pub fn with(self, candidates: Vec<String>, about: Option<String>) -> Self {
        Self {
            candidates,
            about,
            ..self
        }
    }

    /// With one more sentence, unless it is empty.
    pub fn also(mut self, more: &str) -> Self {
        if !more.is_empty() {
            self.message = format!("{} {more}", self.message);
        }
        self
    }

    pub fn is(&self, code: Kind) -> bool {
        self.code == code
    }

    /// Writes the flags of the command where the server wrote names of the API.
    pub fn in_flags(mut self, flags: &[String]) -> Self {
        self.message = with_flags(&self.message, flags);
        for wrong in &mut self.fields {
            wrong.message = with_flags(&wrong.message, flags);
            wrong.flag = wrong.field.as_ref().and_then(|name| flag(name, flags));
            if wrong.flag.is_some() {
                wrong.field = None;
            }
        }
        if !self.fields.is_empty() {
            let all: Vec<_> = self.fields.iter().map(Wrong::text).collect();
            self.message = all.join(" ");
        }
        if let [wrong] = self.fields.as_slice() {
            self.candidates.clone_from(&wrong.candidates);
        }
        self
    }

    /// One JSON object on stderr when the caller asked for JSON, else text.
    pub fn report(&self, as_json: bool) -> ExitCode {
        crate::output::note(&if as_json {
            json!({ "error": self }).to_string()
        } else {
            format!("toposctl: {}", self.text())
        });
        ExitCode::from(self.exit_code)
    }

    fn text(&self) -> String {
        let mut lines = Vec::new();
        if self.fields.is_empty() {
            let listed = self.about.is_none().then_some(self.candidates.as_slice());
            lines.push(with_names(&self.message, listed.unwrap_or_default()));
        }
        let fields = self.fields.iter();
        lines.extend(fields.map(|wrong| with_names(&wrong.text(), &wrong.candidates)));
        lines.extend(
            self.server
                .current
                .iter()
                .map(|now| format!("Current: {}", Value::from(now.clone()))),
        );
        lines.extend(self.about.clone());
        if let Some(key) = &self.retry_key {
            lines.push(format!(
                "The write may be saved. Run the same command again with --idempotency-key {key}"
            ));
        }
        lines.join("\n")
    }
}

impl Wrong {
    fn text(&self) -> String {
        let name = self.flag.as_ref().or(self.field.as_ref());
        match name.filter(|name| !name.is_empty()) {
            // Such a message names what it did not find; one of many objects needs its place too.
            Some(name) if self.code != FieldCode::UnknownReference || name.contains('[') => {
                format!("{name}: {}", self.message)
            }
            _ => self.message.clone(),
        }
    }
}

fn with_names(message: &str, names: &[String]) -> String {
    if names.is_empty() {
        message.to_owned()
    } else {
        format!("{message} Available: {}", names.join(", "))
    }
}

impl From<FieldViolation> for Wrong {
    fn from(error: FieldViolation) -> Self {
        let FieldViolation {
            field,
            code,
            message,
            mut candidates,
            allowed,
        } = error;
        candidates.extend(allowed);
        Self {
            flag: None,
            field: Some(field),
            code,
            message,
            candidates,
        }
    }
}

impl From<Problem> for Failure {
    fn from(problem: Problem) -> Self {
        let unknown = |wrong: &FieldViolation| wrong.code == FieldCode::UnknownReference;
        let wrong = &problem.violations;
        let code = match problem.status {
            401 | 403 => Kind::Auth,
            404 => Kind::NotFound,
            409 => Kind::Conflict,
            429 | 500.. => Kind::Error,
            _ if !wrong.is_empty() && wrong.iter().all(unknown) => Kind::NotFound,
            _ => Kind::Usage,
        };
        Self {
            candidates: problem.candidates,
            fields: problem.violations.into_iter().map(Wrong::from).collect(),
            server: Box::new(Server {
                r#type: Some(problem.r#type),
                current: problem.current,
                existing: problem.existing,
                retry_after: problem.retry_after,
                request_id: Some(problem.request_id).filter(|id| !id.is_nil()),
            }),
            ..Self::new(code, problem.detail)
        }
    }
}

impl From<ClientError> for Failure {
    fn from(error: ClientError) -> Self {
        match error {
            ClientError::Refused(problem) => (*problem).into(),
            ClientError::NoAnswer {
                reason,
                key,
                problem,
            } => {
                let failure = problem.map(|problem| Self::from(*problem));
                Self {
                    message: reason,
                    retry_key: key,
                    ..failure.unwrap_or_else(|| Self::new(Kind::Error, ""))
                }
            }
        }
    }
}

/// `addLabels[0]` is `--add-label`, when the command has that flag.
fn flag(field: &str, flags: &[String]) -> Option<String> {
    let field = field.strip_prefix("set.").unwrap_or(field);
    let name = field.split(['[', '.']).next().unwrap_or_default();
    let name = match name {
        "addLabels" => "add-label",
        "descriptionEdits" => "replace",
        "dueDate" => "due",
        "labels" => "label",
        "removeLabels" => "remove-label",
        "startDate" => "start",
        "targetDate" => "target",
        "teams" => "team",
        name => &kebab_case(name),
    };
    let known = flags.iter().any(|flag| flag == name);
    known.then(|| format!("--{name}"))
}

/// `descriptionVersion` as `description-version`.
fn kebab_case(name: &str) -> String {
    let mut kebab = String::with_capacity(name.len() + 2);
    for letter in name.chars() {
        if letter.is_ascii_uppercase() {
            kebab.push('-');
        }
        kebab.push(letter.to_ascii_lowercase());
    }
    kebab
}

/// Replaces each name of a field in backticks.
fn with_flags(text: &str, flags: &[String]) -> String {
    let mut parts = text.split('`');
    let mut done = parts.next().unwrap_or_default().to_owned();
    while let Some(name) = parts.next() {
        match flag(name, flags) {
            Some(flag) => done.push_str(&flag),
            None => done.extend(["`", name, "`"]),
        }
        done.push_str(parts.next().unwrap_or_default());
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_refusal_has_the_exit_code_that_says_what_to_do() {
        let wrong = |code| FieldViolation::new("status", code, "It is wrong.");
        let invalid =
            |codes: &[FieldCode]| Problem::invalid(codes.iter().map(|code| wrong(*code)).collect());
        let (unknown, value) = (FieldCode::UnknownReference, FieldCode::InvalidValue);
        for (problem, code) in [
            (Problem::new(ProblemType::MalformedRequest, ""), Kind::Usage),
            (Problem::new(ProblemType::MethodNotAllowed, ""), Kind::Usage),
            (Problem::new(ProblemType::TooLarge, ""), Kind::Usage),
            (
                Problem::new(ProblemType::UnsupportedMediaType, ""),
                Kind::Usage,
            ),
            (
                Problem::new(ProblemType::IdempotencyKeyReused, ""),
                Kind::Usage,
            ),
            (invalid(&[value]), Kind::Usage),
            (invalid(&[unknown, value]), Kind::Usage),
            (invalid(&[unknown, unknown]), Kind::NotFound),
            (Problem::new(ProblemType::NotFound, ""), Kind::NotFound),
            (Problem::new(ProblemType::Unauthenticated, ""), Kind::Auth),
            (Problem::new(ProblemType::Forbidden, ""), Kind::Auth),
            (Problem::new(ProblemType::ValueChanged, ""), Kind::Conflict),
            (
                Problem::new(ProblemType::AlreadyClaimed, ""),
                Kind::Conflict,
            ),
            (Problem::new(ProblemType::RateLimited, ""), Kind::Error),
            (Problem::new(ProblemType::Internal, ""), Kind::Error),
            (Problem::new(ProblemType::Unavailable, ""), Kind::Error),
        ] {
            let of = problem.r#type;
            assert_eq!(Failure::from(problem).code, code, "{of:?}");
        }
    }

    #[test]
    fn an_error_names_the_flag_and_not_the_field() {
        let flags = ["add-label", "description-version", "replace"].map(str::to_owned);
        let errors = vec![
            FieldViolation::new("addLabels[0]", FieldCode::InvalidValue, "It is empty."),
            FieldViolation::new(
                "descriptionVersion",
                FieldCode::Required,
                "Send its `descriptionVersion`, or `descriptionEdits`, `x`.",
            ),
        ];
        let failure = Failure::from(Problem::invalid(errors)).in_flags(&flags);
        assert_eq!(
            failure.text(),
            "--add-label: It is empty.\n\
             --description-version: Send its --description-version, or --replace, `x`."
        );
    }
}
