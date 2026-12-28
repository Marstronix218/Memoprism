use thiserror::Error;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("{0}")]
    ModelUnavailable(String),
    #[error("the local model returned an unusable response: {0}")]
    Model(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    /// A save based on stale data (optimistic concurrency). The message
    /// starts with `conflict:` so the app can tell it apart.
    #[error("conflict: {0}")]
    Conflict(String),
    /// Recent activity could not be matched to projects, so figures and
    /// questions built on it would be out of date: none are returned.
    #[error("Memoprism couldn't match your latest activity to your projects, so these figures may be out of date. Try again.")]
    ProgressOutOfDate(#[source] Box<AppError>),
}

pub type AppResult<T> = Result<T, AppError>;

impl serde::Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}
