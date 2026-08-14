use axum::extract::{Path, Query, State};
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;

use crate::error::AppError;
use crate::state::AppState;
use super::proxied;

/// Stop search proxy: /stops/search?q=...
pub async fn search(
    State(state): State<AppState>,
    Query(params): Query<SearchQuery>,
) -> Result<impl IntoResponse, AppError> {
    let path = format!("/stops/name/{}", skt_core::rest_api::urlencoding(&params.q));
    Ok(Json(proxied(&state, &path).await?))
}

/// Departures proxy: /stops/{stop_id}/departures
pub async fn departures(
    State(state): State<AppState>,
    Path(stop_id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
    let path = format!("/departures/{stop_id}");
    Ok(Json(proxied(&state, &path).await?))
}

#[derive(Deserialize)]
pub(crate) struct SearchQuery {
    q: String,
}
