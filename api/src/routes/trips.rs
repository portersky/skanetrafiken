use std::collections::HashSet;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive};
use axum::response::{IntoResponse, Sse};
use axum::Json;
use futures::Stream;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::cache::FeedEvent;
use crate::error::AppError;
use crate::state::AppState;
use super::proxied;

/// Latest cached position for a trip. 404 if the bus is not in the feed.
pub async fn position(
    State(state): State<AppState>,
    Path(trip_id): Path<String>,
) -> impl IntoResponse {
    match state.cache.get(&trip_id) {
        Some(pos) => (StatusCode::OK, Json(pos)).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "no position for this trip" })),
        )
            .into_response(),
    }
}

/// Trip details from Trafiklab (TTL-cached proxy). Fetching also stores
/// the trip in SQLite for replay and schedule-aware watching.
pub async fn details(
    State(state): State<AppState>,
    Path(trip_id): Path<String>,
    Query(params): Query<TripQuery>,
) -> Result<impl IntoResponse, AppError> {
    let value = proxied(&state, &format!("/trips/{trip_id}/{}/", params.date)).await?;

    // Best-effort persistence: a parse or DB failure must not break the proxy.
    if let Ok(resp) = serde_json::from_value::<skt_core::rest_api::TripResponse>(value.clone())
    {
        if let Err(err) = crate::db::store_trip(&state.db, &trip_id, &params.date, &resp).await {
            tracing::warn!("failed to store trip {trip_id}: {err}");
        }
    }

    Ok(Json(value))
}

/// Server-sent events for one or more trips. Query: ?trips=id1,id2.
/// Emits a `position` batch after each poll and `gps_active` when a trip
/// first appears in the feed.
pub async fn stream(
    State(state): State<AppState>,
    Query(params): Query<StreamQuery>,
) -> Sse<impl Stream<Item = Result<Event, serde_json::Error>> + Send> {
    let allowed: HashSet<String> = params
        .trips
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();

    let mut rx = state.events.subscribe();

    let stream = async_stream::try_stream! {
        loop {
            match rx.recv().await {
                Ok(FeedEvent::GpsActive { trip_id }) if allowed.contains(&trip_id) => {
                    yield Event::default().event("gps_active").data(trip_id);
                }
                // GpsActive for a trip not in our filter set: ignore.
                Ok(FeedEvent::GpsActive { .. }) => {}
                Ok(FeedEvent::Positions(all)) => {
                    let batch: Vec<_> = all.into_iter()
                        .filter(|p| allowed.contains(&p.trip_id))
                        .collect();
                    if !batch.is_empty() {
                        yield Event::default().event("position").data(serde_json::to_string(&batch)?);
                    }
                }
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    tracing::warn!("sse subscriber lagged, skipped {n} events");
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    };

    Sse::new(stream).keep_alive(KeepAlive::default())
}

#[derive(Deserialize)]
pub(crate) struct TripQuery {
    date: String,
}

#[derive(Deserialize)]
pub(crate) struct StreamQuery {
    #[serde(default)]
    trips: String,
}

/// Stored position history for one trip within a time window.
pub async fn trip_history(
    State(state): State<AppState>,
    Path(trip_id): Path<String>,
    Query(q): Query<HistoryQuery>,
) -> Result<Json<Vec<HistoryPoint>>, AppError> {
    let end = q.end.unwrap_or_else(crate::db::now_unix);
    if q.start > end {
        return Err(AppError::bad_request("start is after end"));
    }

    let points: Vec<HistoryPoint> = sqlx::query_as(
        "SELECT ts, trip_id, vehicle_id, lat, lon, speed, bearing, feed_ts \
         FROM positions WHERE trip_id = ? AND ts >= ? AND ts <= ? ORDER BY ts LIMIT ?",
    )
    .bind(&trip_id)
    .bind(q.start)
    .bind(end)
    .bind(clamp_limit(q.limit))
    .fetch_all(&state.db)
    .await
    .map_err(AppError::db)?;

    Ok(Json(points))
}

/// Stored positions for all trips, or a comma-separated subset, within a
/// time window. Used by replay and map views.
pub async fn all_history(
    State(state): State<AppState>,
    Query(q): Query<AllHistoryQuery>,
) -> Result<Json<Vec<HistoryPoint>>, AppError> {
    let end = q.end.unwrap_or_else(crate::db::now_unix);
    if q.start > end {
        return Err(AppError::bad_request("start is after end"));
    }

    let mut qb = sqlx::QueryBuilder::<sqlx::Sqlite>::new(
        "SELECT ts, trip_id, vehicle_id, lat, lon, speed, bearing, feed_ts \
         FROM positions WHERE ts >= ",
    );
    qb.push_bind(q.start).push(" AND ts <= ").push_bind(end);

    if let Some(trips) = &q.trips {
        let ids: Vec<String> = trips
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
        if !ids.is_empty() {
            qb.push(" AND trip_id IN (");
            for (i, id) in ids.iter().enumerate() {
                if i > 0 {
                    qb.push(", ");
                }
                qb.push_bind(id.clone());
            }
            qb.push(")");
        }
    }

    qb.push(" ORDER BY ts LIMIT ").push_bind(clamp_limit(q.limit));

    let points: Vec<HistoryPoint> = qb
        .build_query_as::<HistoryPoint>()
        .fetch_all(&state.db)
        .await
        .map_err(AppError::db)?;
    Ok(Json(points))
}

#[derive(Deserialize)]
pub(crate) struct HistoryQuery {
    /// Window start in unix seconds.
    pub start: i64,
    /// Window end in unix seconds (defaults to now).
    #[serde(default)]
    pub end: Option<i64>,
    /// Max rows to return (default 5000, capped at 20000).
    #[serde(default)]
    pub limit: Option<i64>,
}

#[derive(Deserialize)]
pub(crate) struct AllHistoryQuery {
    /// Window start in unix seconds.
    pub start: i64,
    /// Window end in unix seconds (defaults to now).
    #[serde(default)]
    pub end: Option<i64>,
    /// Optional comma-separated trip filter.
    #[serde(default)]
    pub trips: Option<String>,
    /// Max rows to return (default 5000, capped at 20000).
    #[serde(default)]
    pub limit: Option<i64>,
}

/// One stored position row for replay and map views.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct HistoryPoint {
    pub ts: i64,
    pub trip_id: Option<String>,
    pub vehicle_id: Option<String>,
    pub lat: f64,
    pub lon: f64,
    pub speed: f32,
    pub bearing: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feed_ts: Option<i64>,
}

fn clamp_limit(limit: Option<i64>) -> i64 {
    limit.unwrap_or(5_000).clamp(1, 20_000)
}
