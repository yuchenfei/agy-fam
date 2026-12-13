pub mod app;
mod process;
pub mod quota;
pub mod scheduler;
pub mod source;
pub mod update;
pub mod wal_copy;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("{0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Validation(#[from] protocol::ValidationError),
    #[error("{0}")]
    Http(#[from] reqwest::Error),
    #[error("HTTP {status}{detail}")]
    HttpStatus {
        status: reqwest::StatusCode,
        detail: String,
    },
}

pub type Result<T> = std::result::Result<T, Error>;
