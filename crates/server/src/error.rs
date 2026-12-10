use axum::{
    http::{header, HeaderValue, StatusCode},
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
    #[error("{0}")]
    Credentials(&'static str),
    #[error("username is already in use")]
    UsernameConflict,
    #[error("account already configured; sign in with username and password")]
    AccountConfigured,
    #[error("account credentials are already configured")]
    AlreadySetup,
    #[error("too many failed login attempts")]
    TooManyLoginAttempts(u64),
    #[error("password hashing failed")]
    PasswordHash,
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
            Self::Unauthorized | Self::IngestUnauthorized(_) | Self::Credentials(_) => {
                StatusCode::UNAUTHORIZED
            }
            Self::AccountConfigured => StatusCode::UNAUTHORIZED,
            Self::TooManyLoginAttempts(_) => StatusCode::TOO_MANY_REQUESTS,
            Self::Forbidden => StatusCode::FORBIDDEN,
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::DeviceConflict | Self::UsernameConflict | Self::AlreadySetup => {
                StatusCode::CONFLICT
            }
            Self::BadRequest(_) | Self::Validation(_) => StatusCode::BAD_REQUEST,
            Self::SchemaVersion(_) | Self::Database(_) | Self::Worker | Self::PasswordHash => {
                StatusCode::INTERNAL_SERVER_ERROR
            }
        };
        let message = if status.is_server_error() {
            eprintln!("{self}");
            "internal server error".into()
        } else {
            self.to_string()
        };
        let mut response = (status, Json(ErrorResponse { error: message })).into_response();
        if let Self::TooManyLoginAttempts(seconds) = self {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from(seconds));
        }
        response
    }
}
