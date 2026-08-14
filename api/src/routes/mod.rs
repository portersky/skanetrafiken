mod keys;
mod stops;
mod trips;

use axum::extract::{Query, State};
use axum::routing::{delete, get, put};
use axum::Json;
use axum::Router;
use serde::Deserialize;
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
        .route("/watch", get(trips::watch_list))
        .route(
            "/trips/{trip_id}/watch",
            put(trips::watch_add).delete(trips::watch_remove),
        )
        .route("/history", get(trips::all_history))
        .route("/history/rest", get(rest_history))
        .route("/stream", get(trips::stream))
        .route("/stops/search", get(stops::search))
        .route("/stops/{stop_id}/departures", get(stops::departures))
        .route("/keys", get(keys::list).post(keys::add))
        .route("/keys/{id}/usage", get(keys::usage))
        .route("/keys/{id}", delete(keys::remove).patch(keys::update))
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
            persist_rest_response(&state.db, path, &value).await;
            state.rest_cache.put(path, value.clone());
            Ok(value)
        }
        crate::keys::KeyAvailability::None => Err(AppError::no_key("rest")),
        crate::keys::KeyAvailability::Exhausted => Err(AppError::exhausted("rest")),
    }
}

/// Store one upstream response in the rest_cache table. Best-effort: a DB
/// failure must not break the proxy.
async fn persist_rest_response(db: &sqlx::SqlitePool, path: &str, body: &Value) {
    let Ok(body_text) = serde_json::to_string(body) else { return };
    if let Err(err) = sqlx::query(
        "INSERT INTO rest_cache (path, fetched_at, body) VALUES (?, ?, ?)",
    )
    .bind(path)
    .bind(crate::db::now_unix())
    .bind(body_text)
    .execute(db)
    .await
    {
        tracing::warn!("failed to store rest response {}: {err}", path);
    }
}

/// Query params for GET /history/rest.
#[derive(Deserialize)]
pub struct RestHistoryQuery {
    /// Upstream path prefix, e.g. "/trips/121...", "/departures/<stop id>".
    path: String,
    /// Window start in unix seconds (default: beginning of time).
    #[serde(default)]
    start: i64,
    /// Window end in unix seconds (defaults to now).
    #[serde(default)]
    end: Option<i64>,
    /// Max rows, newest first (default 100, capped at 1000).
    #[serde(default)]
    limit: Option<i64>,
}

/// Stored Trafiklab REST responses within a time window. Prefix-matches the
/// stored path so e.g. `path=/trips/121...` finds every date for one trip and
/// `path=/departures/<stop id>` the whole board history of a stop.
pub async fn rest_history(
    State(state): State<AppState>,
    Query(q): Query<RestHistoryQuery>,
) -> Result<Json<Vec<Value>>, AppError> {
    if q.start > q.end.unwrap_or_else(crate::db::now_unix) {
        return Err(AppError::bad_request("start is after end"));
    }
    // Escape LIKE wildcards in the prefix, then match "prefix...".
    let escaped = q
        .path
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    let pattern = format!("{}%", escaped);

    let rows: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT fetched_at, path, body FROM rest_cache \
         WHERE path LIKE ? ESCAPE '\\' AND fetched_at >= ? AND fetched_at <= ? \
         ORDER BY fetched_at DESC LIMIT ?",
    )
    .bind(pattern)
    .bind(q.start)
    .bind(q.end.unwrap_or_else(crate::db::now_unix))
    .bind(rest_history_limit(q.limit))
    .fetch_all(&state.db)
    .await
    .map_err(AppError::db)?;

    let out = rows
        .into_iter()
        .map(|(fetched_at, path, body)| {
            serde_json::json!({
                "fetched_at": fetched_at,
                "path": path,
                "body": serde_json::from_str::<Value>(&body).unwrap_or(Value::String(body)),
            })
        })
        .collect();
    Ok(Json(out))
}

fn rest_history_limit(limit: Option<i64>) -> i64 {
    limit.unwrap_or(100).clamp(1, 1_000)
}
