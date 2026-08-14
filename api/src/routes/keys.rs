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

/// Add a key. Body: {"provider", "key", "label"?, "limit_30d"?,
/// "limit_per_min"?}.
pub async fn add(
    State(state): State<AppState>,
    Json(body): Json<AddKeyBody>,
) -> Result<impl IntoResponse, AppError> {
    if !is_provider(&body.provider) || body.key.trim().is_empty() {
        return Err(AppError::bad_request("provider must be 'rest' or 'gtfs' and key non-empty"));
    }
    if let Some((name, limit)) = positive_limit(body.limit_30d, body.limit_per_min) {
        return Err(AppError::bad_request(format!("{name} must be a positive number, got {limit}")));
    }

    let id = keys::add_key(&state.db, body).await.map_err(AppError::db)?;
    Ok((StatusCode::CREATED, Json(serde_json::json!({ "id": id }))))
}

/// Update label and/or budgets of an existing key. Every field is optional:
/// omitted fields stay unchanged, JSON null clears (label emptied, limit
/// removed). 404 when the id is unknown.
pub async fn update(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<serde_json::Value>,
) -> Result<impl IntoResponse, AppError> {
    let label: Option<Option<String>> = match body.get("label") {
        None => None, // no change
        Some(serde_json::Value::Null) => Some(None), // clear
        Some(serde_json::Value::String(s)) if !s.trim().is_empty() => Some(Some(s.clone())),
        _ => return Err(AppError::bad_request("label must be a non-empty string or null")),
    };
    let limit_30d = opt_limit(&body, "limit_30d")?;
    let limit_per_min = opt_limit(&body, "limit_per_min")?;

    let updated = keys::update_key(&state.db, id, label, limit_30d, limit_per_min)
        .await
        .map_err(AppError::db)?;
    match updated {
        true => Ok(StatusCode::NO_CONTENT),
        false => Err(AppError::not_found("no key with this id")),
    }
}

/// Per-minute usage series for one key, oldest first. Minutes without
/// traffic are omitted (read as zero). ?minutes caps the lookback window in
/// minutes: default 60, max one week.
pub async fn usage(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Query(params): Query<UsageQuery>,
) -> Result<impl IntoResponse, AppError> {
    let minutes = params.minutes.unwrap_or(60).clamp(1, 7 * 24 * 60);

    let series = match keys::usage_series(&state.db, id, minutes)
        .await
        .map_err(AppError::db)?
    {
        None => return Err(AppError::not_found("no key with this id")),
        Some(rows) => rows,
    };

    let out = series
        .into_iter()
        .map(|(minute, count)| serde_json::json!({ "minute": minute, "count": count }))
        .collect::<Vec<_>>();
    Ok(Json(out))
}

/// Omitted = no change, JSON null = clear, positive integer = set.
fn opt_limit(body: &serde_json::Value, field: &'static str) -> Result<Option<Option<i64>>, AppError> {
    match body.get(field) {
        None => Ok(None),
        Some(serde_json::Value::Null) => Ok(Some(None)),
        Some(v) => match v.as_i64().filter(|n| *n > 0) {
            Some(n) => Ok(Some(Some(n))),
            None => Err(AppError::bad_request(format!(
                "{field} must be a positive number or null"
            ))),
        },
    }
}

/// Reject a non-positive budget; returns (field name, value) when invalid.
fn positive_limit(
    limit_30d: Option<i64>,
    limit_per_min: Option<i64>,
) -> Option<(&'static str, i64)> {
    if let Some(limit) = limit_30d.filter(|v| *v <= 0) {
        return Some(("limit_30d", limit));
    }
    limit_per_min
        .filter(|v| *v <= 0)
        .map(|limit| ("limit_per_min", limit))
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

#[derive(Debug, Deserialize)]
pub(crate) struct UsageQuery {
    /// Lookback window in minutes (default 60).
    #[serde(default)]
    minutes: Option<i64>,
}

fn is_provider(p: &str) -> bool {
    p == "rest" || p == "gtfs"
}
