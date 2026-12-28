use std::fmt;

use topos_api::{Code, Problem, Reason};

#[derive(Debug)]
pub enum Error {
    Refused(Problem),
    Database(sqlx::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(problem) => problem.fmt(f),
            Self::Database(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

impl From<Problem> for Error {
    fn from(problem: Problem) -> Self {
        Self::Refused(problem)
    }
}

impl From<sqlx::Error> for Error {
    /// Maps `*_pkey` and `*_name_key` unique violations to conflict `Problem`s
    /// (Postgres case-folding can catch duplicates missed by Rust checks).
    fn from(error: sqlx::Error) -> Self {
        let unique = error
            .as_database_error()
            .filter(|e| e.is_unique_violation())
            .and_then(sqlx::error::DatabaseError::constraint);
        match unique {
            Some(name) if name.ends_with("_pkey") => {
                let detail = "The `id` is in use. Send another, or none.";
                Problem::conflict(Reason::IdTaken, detail).into()
            }
            Some(name) if name.ends_with("_name_key") => {
                let detail = "The name is in use. Use that object, or choose another name.";
                Problem::conflict(Reason::NameTaken, detail).into()
            }
            _ => Self::Database(error),
        }
    }
}

impl Error {
    pub fn into_problem(self) -> Problem {
        let error = match self {
            Self::Refused(problem) => return problem,
            Self::Database(error) => error,
        };
        if is_outage(&error) {
            tracing::warn!(%error, "the database did not answer");
            let detail = "Topos cannot reach its database now. Send the request again, \
                          a write with the same Idempotency-Key.";
            return Problem::new(Code::Unavailable, detail);
        }
        tracing::error!(?error, "a statement failed");
        Problem::new(
            Code::Internal,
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
