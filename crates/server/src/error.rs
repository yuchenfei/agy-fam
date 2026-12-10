use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use protocol::ErrorResponse;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("authentication required")]
    Unauthorized,
    #[error("{0}")]
    IngestUnauthorized(&'static str),
    #[error("administrator role required")]
    Forbidden,
    #[error("member not found")]
    NotFound,
    #[error("device is registered to another member")]
    DeviceConflict,
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    Validation(#[from] protocol::ValidationError),
    #[error("unsupported database schema version {0}")]
    SchemaVersion(u32),
    #[error("database operation failed: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("database worker is unavailable")]
    Worker,
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let status = match self {
            Self::Unauthorized | Self::IngestUnauthorized(_) => StatusCode::UNAUTHORIZED,
            Self::Forbidden => StatusCode::FORBIDDEN,
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::DeviceConflict => StatusCode::CONFLICT,
            Self::BadRequest(_) | Self::Validation(_) => StatusCode::BAD_REQUEST,
            Self::SchemaVersion(_) | Self::Database(_) | Self::Worker => {
                StatusCode::INTERNAL_SERVER_ERROR
            }
        };
        let message = if status.is_server_error() {
            eprintln!("{self}");
            "internal server error".into()
        } else {
            self.to_string()
        };
        (status, Json(ErrorResponse { error: message })).into_response()
    }
}
