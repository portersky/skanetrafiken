mod keys;
mod stops;
mod trips;

use axum::routing::{delete, get};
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
        .route("/trips/{trip_id}/status", get(trips::status))
        .route("/trips/{trip_id}/history", get(trips::trip_history))
        .route("/trips/{trip_id}", get(trips::details))
        .route("/history", get(trips::all_history))
        .route("/stream", get(trips::stream))
        .route("/stops/search", get(stops::search))
        .route("/stops/{stop_id}/departures", get(stops::departures))
        .route("/keys", get(keys::list).post(keys::add))
        .route("/keys/{id}", delete(keys::remove))
}

/// Fetch a Trafiklab REST path through the shared client with TTL caching.
/// The key is never included in the cache key (no secrets in state).
pub(crate) async fn proxied(state: &AppState, path: &str) -> Result<Value, AppError> {
    if let Some(cached) = state.rest_cache.get(path) {
        return Ok(cached);
    }

    match crate::keys::select_key(&state.db, "rest").await.map_err(AppError::db)? {
        crate::keys::KeyAvailability::Ready(key) => {
            crate::keys::announce_switch(&state.last_key, &key, &state.events);

            let url = format!("https://realtime-api.trafiklab.se/v1{path}?key={}", key.key);
            let resp = state.http.get(&url).send().await?;

            if !resp.status().is_success() {
                let status = resp.status();
                let body = resp.text().await.unwrap_or_default();
                return Err(AppError::upstream(format!("HTTP {}: {}", status, body)));
            }

            let value: Value = resp.json().await?;
            if let Err(err) = crate::keys::bump_usage(&state.db, key.id).await {
                tracing::warn!("failed to count rest request: {err}");
            }
            state.rest_cache.put(path, value.clone());
            Ok(value)
        }
        crate::keys::KeyAvailability::None => Err(AppError::no_key("rest")),
        crate::keys::KeyAvailability::Exhausted => Err(AppError::exhausted("rest")),
    }
}
