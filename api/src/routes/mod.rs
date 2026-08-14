mod stops;
mod trips;

use axum::routing::get;
use axum::Router;
use serde_json::Value;

use crate::error::AppError;
use crate::state::AppState;

/// API routes under /api.
pub fn api_router() -> Router<AppState> {
    Router::new().nest("/v1", v1())
}

fn v1() -> Router<AppState> {
    Router::new()
        .route("/trips/{trip_id}/position", get(trips::position))
        .route("/trips/{trip_id}/history", get(trips::trip_history))
        .route("/trips/{trip_id}", get(trips::details))
        .route("/history", get(trips::all_history))
        .route("/stream", get(trips::stream))
        .route("/stops/search", get(stops::search))
        .route("/stops/{stop_id}/departures", get(stops::departures))
}

/// Fetch a Trafiklab REST path through the shared client with TTL caching.
/// The key is never included in the cache key (no secrets in state).
pub(crate) async fn proxied(state: &AppState, path: &str) -> Result<Value, AppError> {
    let key = state.api_key_rest.as_ref().ok_or_else(|| AppError::no_key("rest"))?;

    if let Some(cached) = state.rest_cache.get(path) {
        return Ok(cached);
    }

    let url = format!("https://realtime-api.trafiklab.se/v1{path}?key={key}");
    let resp = state.http.get(&url).send().await?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(AppError::upstream(format!("HTTP {}: {}", status, body)));
    }

    let value: Value = resp.json().await?;
    state.rest_cache.put(path, value.clone());
    Ok(value)
}
