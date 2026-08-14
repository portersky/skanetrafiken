//! Control API: manage the Trafiklab key pool and see usage vs budget.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;

use crate::error::AppError;
use crate::keys::{self, AddKeyBody};
use crate::state::AppState;

/// List keys (masked) with rolling 30-day usage vs budget and the active
/// flag. Optional ?provider=rest|gtfs filter.
pub async fn list(
    State(state): State<AppState>,
    Query(params): Query<ListQuery>,
) -> Result<impl IntoResponse, AppError> {
    let provider = match params.provider.as_deref() {
        Some(p) if is_provider(p) => Some(p.to_string()),
        None => None,
        Some(_) => return Err(AppError::bad_request("provider must be 'rest' or 'gtfs'")),
    };

    let list = keys::list_keys(&state.db, provider.as_deref()).await;
    Ok(Json(list.map_err(AppError::db)?))
}

/// Add a key. Body: {"provider": "gtfs", "label"?, "key": "...", "limit_30d"?}.
pub async fn add(
    State(state): State<AppState>,
    Json(body): Json<AddKeyBody>,
) -> Result<impl IntoResponse, AppError> {
    if !is_provider(&body.provider) || body.key.trim().is_empty() {
        return Err(AppError::bad_request("provider must be 'rest' or 'gtfs' and key non-empty"));
    }

    let id = keys::add_key(&state.db, body).await.map_err(AppError::db)?;
    Ok((StatusCode::CREATED, Json(serde_json::json!({ "id": id }))))
}

/// Remove a key (and its usage rows). 404 when the id is unknown.
pub async fn remove(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<impl IntoResponse, AppError> {
    match keys::remove_key(&state.db, id).await.map_err(AppError::db)? {
        true => Ok(StatusCode::NO_CONTENT),
        false => Err(AppError::not_found("no key with this id")),
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct ListQuery {
    #[serde(default)]
    provider: Option<String>,
}

fn is_provider(p: &str) -> bool {
    p == "rest" || p == "gtfs"
}
