use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

/// Error returned to API clients. Upstream failures become 502,
/// missing keys become 503.
#[derive(Debug)]
pub struct AppError {
    status: StatusCode,
    message: String,
}

impl AppError {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self { status, message: message.into() }
    }

    /// No API key configured for the requested provider.
    pub fn no_key(provider: &str) -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            format!("no {provider} api key configured"),
        )
    }

    /// All keys of a provider are inside their rolling 30-day budget.
    pub fn exhausted(provider: &str) -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            format!("all {provider} api keys at 30-day budget, suspended until requests age out or a new key is added"),
        )
    }

    /// Upstream (Trafiklab / Samtrafiken) request failed.
    pub fn upstream(err: impl std::fmt::Display) -> Self {
        Self::new(StatusCode::BAD_GATEWAY, format!("upstream error: {err}"))
    }

    /// Invalid request parameters from the client.
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }

    /// Resource not found.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, message)
    }

    /// Local database failure.
    pub fn db(err: impl std::fmt::Display) -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("database error: {err}"),
        )
    }
}

impl From<reqwest::Error> for AppError {
    fn from(err: reqwest::Error) -> Self {
        AppError::upstream(err)
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.message }))).into_response()
    }
}
