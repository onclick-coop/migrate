use std::fmt;

/// Error raised from inside a `migrate` body (via the `Result` impls of
/// [`IntoRows`](crate::IntoRows)) or by the runner. Aborting a step with this
/// error rolls back the step's transaction — it is the first-class way to
/// assert a data invariant (e.g. "orphans cannot exist, I have an FK").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrateError {
    message: String,
}

impl MigrateError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for MigrateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "migration error: {}", self.message)
    }
}

impl std::error::Error for MigrateError {}

impl From<rusqlite::Error> for MigrateError {
    fn from(err: rusqlite::Error) -> Self {
        Self::new(err.to_string())
    }
}

impl From<postgres::Error> for MigrateError {
    fn from(err: postgres::Error) -> Self {
        // postgres::Error's Display is terse ("db error"); the server detail
        // lives in the source chain.
        match err.as_db_error() {
            Some(db) => Self::new(format!("{db}")),
            None => Self::new(err.to_string()),
        }
    }
}
