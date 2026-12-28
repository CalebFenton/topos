use std::fmt;

use topos_api::{Problem, ProblemType};

#[derive(Debug)]
pub enum Error {
    Refused(Box<Problem>),
    Database(sqlx::Error),
    /// Stored rows that contradict each other: a fault in Topos.
    Inconsistent(String),
}

/// Primary keys whose `id` a client may choose.
const CLIENT_IDS: [&str; 8] = [
    "comments_pkey",
    "issues_pkey",
    "labels_pkey",
    "milestones_pkey",
    "projects_pkey",
    "statuses_pkey",
    "teams_pkey",
    "views_pkey",
];

/// Names that are unique without regard to case. Postgres folds some letters that the checks in
/// Rust do not.
const NAMES: [&str; 6] = [
    "uq_labels_name",
    "uq_milestones_project_id_name",
    "uq_projects_name",
    "uq_statuses_team_id_name",
    "uq_tokens_user_id_name",
    "uq_views_name",
];

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(problem) => problem.fmt(f),
            Self::Database(error) => error.fmt(f),
            Self::Inconsistent(what) => f.write_str(what),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Refused(problem) => Some(problem),
            Self::Database(error) => Some(error),
            Self::Inconsistent(_) => None,
        }
    }
}

impl From<Problem> for Error {
    fn from(problem: Problem) -> Self {
        Self::Refused(Box::new(problem))
    }
}

impl From<sqlx::Error> for Error {
    /// Maps unique violations of what a client chose to conflict `Problem`s.
    fn from(error: sqlx::Error) -> Self {
        let unique = error
            .as_database_error()
            .filter(|e| e.is_unique_violation())
            .and_then(sqlx::error::DatabaseError::constraint);
        match unique {
            Some(name) if CLIENT_IDS.contains(&name) => {
                let detail = "The `id` is in use. Send another, or none.";
                Problem::new(ProblemType::IdTaken, detail).into()
            }
            Some(name) if NAMES.contains(&name) => {
                let detail = "The name is in use. Use that object, or choose another name.";
                Problem::new(ProblemType::NameTaken, detail).into()
            }
            _ => Self::Database(error),
        }
    }
}

impl Error {
    pub fn into_problem(self) -> Problem {
        match self {
            Self::Refused(problem) => return *problem,
            Self::Database(error) if is_outage(&error) => {
                tracing::warn!(%error, "the database did not answer");
                let detail = "Topos cannot reach its database now. Send the request again, \
                              a write with the same Idempotency-Key.";
                return Problem::new(ProblemType::Unavailable, detail);
            }
            Self::Database(error) => tracing::error!(?error, "a statement failed"),
            Self::Inconsistent(what) => tracing::error!(what, "stored rows contradict each other"),
        }
        Problem::new(
            ProblemType::Internal,
            "A fault in Topos. The request changed nothing.",
        )
    }
}

fn is_outage(error: &sqlx::Error) -> bool {
    match error {
        sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed | sqlx::Error::Io(_) => true,
        sqlx::Error::Database(error) => error.code().is_some_and(|code| {
            // SQLSTATE classes: 08 connection, 53 resources/connections, 57 shutdown/statement_timeout, 55P03 lock_timeout.
            ["08", "53", "57"]
                .iter()
                .any(|class| code.starts_with(class))
                || code == "55P03"
        }),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{CLIENT_IDS, NAMES};

    #[test]
    fn the_constraints_that_have_an_answer_exist() {
        let schema = include_str!("../../schema.generated.sql");
        for name in CLIENT_IDS.iter().chain(&NAMES) {
            let word = |line: &str| line.split_whitespace().any(|word| word == *name);
            assert!(schema.lines().any(word), "{name} is not in the schema");
        }
    }
}
