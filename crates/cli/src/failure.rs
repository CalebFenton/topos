//! What went wrong, as an exit code, as text and as a line of JSON.

use std::collections::HashMap;
use std::fmt;
use std::process::ExitCode;

use serde_json::{Map, Value, json};
use topos_api::{ClientError, FieldCode, FieldViolation, Problem};

/// One for each thing that the caller can do next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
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

#[derive(Debug)]
pub struct Failure {
    exit: Exit,
    cause: Cause,
    /// Below the message, such as the usage of the command. Text shows it in place of candidates.
    hint: Option<String>,
    /// The write may be saved. The same command with this key does not write twice.
    retry_key: Option<String>,
}

#[derive(Debug)]
enum Cause {
    /// No server judged this.
    Here {
        detail: String,
        candidates: Vec<String>,
    },
    Server(Box<Problem>),
}

/// The flag that the help of a command shows, by each of its long names.
pub type Flags = HashMap<String, String>;

impl Failure {
    pub fn new(exit: Exit, detail: impl Into<String>) -> Self {
        let cause = Cause::Here {
            detail: detail.into(),
            candidates: Vec::new(),
        };
        Self {
            exit,
            cause,
            hint: None,
            retry_key: None,
        }
    }

    pub fn usage(detail: impl Into<String>) -> Self {
        Self::new(Exit::Usage, detail)
    }

    pub fn auth(detail: impl Into<String>) -> Self {
        Self::new(Exit::Auth, detail)
    }

    pub fn io(what: &str, error: &impl fmt::Display) -> Self {
        Self::new(Exit::Error, format!("{what}: {error}."))
    }

    /// With the names that would do.
    pub fn with_candidates(mut self, names: Vec<String>) -> Self {
        if let Cause::Here { candidates, .. } = &mut self.cause {
            *candidates = names;
        }
        self
    }

    pub fn with_hint(self, hint: Option<String>) -> Self {
        Self { hint, ..self }
    }

    /// Of a request that is a part of a command: the key of the whole command is what helps.
    pub fn of_command(mut self, key: &str) -> Self {
        if let Some(retry_key) = &mut self.retry_key {
            key.clone_into(retry_key);
        }
        self
    }

    /// Of a dry run, which saves nothing.
    pub fn of_dry_run(self) -> Self {
        Self {
            retry_key: None,
            ..self
        }
    }

    pub fn is(&self, exit: Exit) -> bool {
        self.exit == exit
    }

    /// Prints one JSON object on stderr when the caller asked for JSON, else text.
    pub fn report(self, as_json: bool, flags: &Flags) -> ExitCode {
        let exit = ExitCode::from(self.exit as u8);
        crate::output::note(&if as_json {
            json!({ "error": self.json() }).to_string()
        } else {
            format!("toposctl: {}", self.text_for(flags))
        });
        exit
    }

    /// The fields of the server's `Problem`, and what only this program knows.
    fn json(&self) -> Map<String, Value> {
        let mut error = Map::from_iter([("exitCode".to_owned(), json!(self.exit as u8))]);
        for (name, text) in [("retryKey", &self.retry_key), ("hint", &self.hint)] {
            error.extend(text.iter().map(|text| (name.to_owned(), json!(text))));
        }
        error.extend(match &self.cause {
            Cause::Here { detail, candidates } => {
                let mut fields = Map::from_iter([("detail".to_owned(), json!(detail))]);
                if !candidates.is_empty() {
                    fields.insert("candidates".to_owned(), json!(candidates));
                }
                fields
            }
            Cause::Server(problem) => match json!(problem) {
                Value::Object(fields) => fields,
                _ => unreachable!("a struct is an object"),
            },
        });
        error
    }

    /// For a person or an agent at the command line, with the flag of the command in place of the
    /// field of the API.
    pub fn text_for(mut self, flags: &Flags) -> String {
        if let Cause::Server(problem) = &mut self.cause {
            for violation in &mut problem.violations {
                if let Some(flag) = flag(&violation.field, flags) {
                    violation.field = flag;
                }
            }
        }
        match &self.retry_key {
            Some(key) => format!(
                "{self}\nThe write may be saved. Run the same command again with \
                 --idempotency-key {key}"
            ),
            None => self.to_string(),
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.cause {
            Cause::Here { detail, candidates } => {
                f.write_str(detail)?;
                if self.hint.is_none() && !candidates.is_empty() {
                    write!(f, " Available: {}", candidates.join(", "))?;
                }
            }
            Cause::Server(problem) => problem.fmt(f)?,
        }
        match &self.hint {
            Some(hint) => write!(f, "\n{hint}"),
            None => Ok(()),
        }
    }
}

impl From<Problem> for Failure {
    fn from(problem: Problem) -> Self {
        let unknown = |wrong: &FieldViolation| wrong.code == FieldCode::UnknownReference;
        let wrong = &problem.violations;
        let exit = match problem.status {
            401 | 403 => Exit::Auth,
            404 => Exit::NotFound,
            409 => Exit::Conflict,
            408 | 429 | 500.. => Exit::Error,
            _ if !wrong.is_empty() && wrong.iter().all(unknown) => Exit::NotFound,
            _ => Exit::Usage,
        };
        Self {
            exit,
            cause: Cause::Server(Box::new(problem)),
            hint: None,
            retry_key: None,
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
                let failure = match problem {
                    // The reason is its detail, and which request that was.
                    Some(problem) => Self::from(Problem {
                        detail: reason,
                        ..*problem
                    }),
                    None => Self::new(Exit::Error, reason),
                };
                Self {
                    retry_key: key,
                    ..failure
                }
            }
        }
    }
}

/// `addLabels[0]` is `--add-label`, which takes `--add-labels` too.
fn flag(field: &str, flags: &Flags) -> Option<String> {
    let field = field.strip_prefix("set.").unwrap_or(field);
    let name = field.split(['[', '.']).next().unwrap_or_default();
    let flag = flags.get(&kebab_case(name))?;
    Some(format!("--{flag}"))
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

#[cfg(test)]
mod tests {
    use topos_api::ProblemType;

    use super::*;

    #[test]
    fn each_refusal_has_the_exit_code_that_says_what_to_do() {
        let wrong = |code| FieldViolation::new("status", code, "It is wrong.");
        let invalid =
            |codes: &[FieldCode]| Problem::invalid(codes.iter().map(|code| wrong(*code)).collect());
        let of = |r#type| Problem::new(r#type, "");
        let (unknown, value) = (FieldCode::UnknownReference, FieldCode::InvalidValue);
        for (problem, exit) in [
            (of(ProblemType::MalformedRequest), Exit::Usage),
            (of(ProblemType::MethodNotAllowed), Exit::Usage),
            (of(ProblemType::TooLarge), Exit::Usage),
            (of(ProblemType::UnsupportedMediaType), Exit::Usage),
            (of(ProblemType::IdempotencyKeyReused), Exit::Usage),
            (invalid(&[value]), Exit::Usage),
            (invalid(&[unknown, value]), Exit::Usage),
            (invalid(&[unknown, unknown]), Exit::NotFound),
            (of(ProblemType::NotFound), Exit::NotFound),
            (of(ProblemType::Unauthenticated), Exit::Auth),
            (of(ProblemType::Forbidden), Exit::Auth),
            (of(ProblemType::ValueChanged), Exit::Conflict),
            (of(ProblemType::AlreadyClaimed), Exit::Conflict),
            (of(ProblemType::RateLimited), Exit::Error),
            (of(ProblemType::Internal), Exit::Error),
            (of(ProblemType::Unavailable), Exit::Error),
        ] {
            let of = problem.r#type;
            assert_eq!(Failure::from(problem).exit, exit, "{of:?}");
        }
    }
}
