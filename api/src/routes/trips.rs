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

/// Register a trip for schedule-aware watching (opt-in). Creates a minimal
/// row when details are not stored yet so GPS-only watches survive. The
/// flag persists across server restarts; clearing it is `watch_remove`.
pub async fn watch_add(
    State(state): State<AppState>,
    Path(trip_id): Path<String>,
    Query(params): Query<TripWatchQuery>,
) -> Result<impl IntoResponse, AppError> {
    // A completed trip is terminal and cannot be re-armed.
    let rows: Vec<(Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT last_dep, first_dep FROM trips WHERE trip_id = ? AND date = ?",
    )
    .bind(&trip_id)
    .bind(&params.date)
    .fetch_all(&state.db)
    .await
    .map_err(AppError::db)?;
    if let Some((last_dep, _first_dep)) = rows.first().cloned() {
        if crate::watcher::completed(last_dep.as_deref(), crate::db::now_unix()) {
            return Err(AppError::conflict("trip already completed; it cannot be watched"));
        }
    }

    sqlx::query(
        "INSERT INTO trips (trip_id, date, stops_json, fetched_at, watched) \
         VALUES (?, ?, '[]', ?, 1) \
         ON CONFLICT (trip_id, date) DO UPDATE SET watched = 1",
    )
    .bind(&trip_id)
    .bind(&params.date)
    .bind(crate::db::now_unix())
    .execute(&state.db)
    .await
    .map_err(AppError::db)?;

    Ok(StatusCode::NO_CONTENT)
}

/// Stop watching a trip. Idempotent: also clears the in-memory entry so
/// the feed poll drops back to idle cadence when nothing else is hot.
pub async fn watch_remove(
    State(state): State<AppState>,
    Path(trip_id): Path<String>,
    Query(params): Query<TripWatchQuery>,
) -> Result<impl IntoResponse, AppError> {
    sqlx::query("UPDATE trips SET watched = 0 WHERE trip_id = ? AND date = ?")
        .bind(&trip_id)
        .bind(&params.date)
        .execute(&state.db)
        .await
        .map_err(AppError::db)?;

    state.watcher.remove(&trip_id);
    Ok(StatusCode::NO_CONTENT)
}

/// All trips currently armed, live from the watcher map (sorted by id).
pub async fn watch_list(State(state): State<AppState>) -> Json<Vec<crate::watcher::WatchEntry>> {
    Json(state.watcher.all())
}

/// Schedule-aware watch state (waiting/armed/late/active/completed) with
/// the scheduled departure, activation time and delay. The trip must have
/// been stored via the details endpoint first.
pub async fn status(
    State(state): State<AppState>,
    Path(trip_id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
    let rows: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT date, first_dep, last_dep FROM trips WHERE trip_id = ? ORDER BY date",
    )
    .bind(&trip_id)
    .fetch_all(&state.db)
    .await
    .map_err(AppError::db)?;

    if rows.is_empty() {
        return Err(AppError::not_found(
            "no stored trip for this id; fetch the details endpoint first",
        ));
    }

    // Prefer the closest future scheduled departure, else the latest past one.
    let now = crate::db::now_unix();
    let dep_of = |row: &(String, Option<String>, Option<String>)| -> Option<i64> {
        row.1.as_deref().and_then(crate::watcher::parse_dep)
    };
    let chosen = rows
        .iter()
        .filter(|row| dep_of(row).map_or(false, |t| t >= now))
        .min_by_key(|row| dep_of(row).unwrap_or(i64::MAX))
        .or_else(|| rows.iter().max_by_key(|row| dep_of(row).unwrap_or(i64::MIN)))
        .cloned()
        .expect("rows non-empty");

    // Completed is terminal: do not re-derive waiting/late for a finished trip.
    if crate::watcher::completed(chosen.2.as_deref(), now) {
        let entry = crate::watcher::WatchEntry {
            trip_id: trip_id.clone(),
            first_dep: chosen.1,
            state: crate::watcher::WatchStateName::Completed,
            activated_at: None,
            delay_secs: None,
        };
        let mut v = serde_json::to_value(&entry).map_err(|e| AppError::bad_request(e.to_string()))?;
        v["date"] = serde_json::json!(chosen.0);
        v["message"] = serde_json::json!("completed");
        return Ok(Json(v));
    }

    let pos = state.cache.get(&trip_id).map(|p| p.received_at as i64);
    let prev = state.watcher.get(&trip_id);
    let entry = crate::watcher::evaluate(
        &trip_id,
        chosen.1.as_deref(),
        prev.as_ref(),
        pos,
        now,
    );

    // Wall-clock "HH:MM" straight out of the stored ISO string.
    let dep_hm = chosen.1.as_ref().and_then(|s| s.get(11..16)).map(String::from);
    let message = match entry.state {
        crate::watcher::WatchStateName::Waiting => match &dep_hm {
            Some(hm) => format!("waiting until {hm}"),
            None => "no schedule stored, watching for GPS activation".to_string(),
        },
        crate::watcher::WatchStateName::Armed => match &dep_hm {
            Some(hm) => format!("armed, departs {hm}"),
            None => "waiting".to_string(),
        },
        crate::watcher::WatchStateName::Late => match &dep_hm {
            Some(hm) => format!("late, scheduled for {hm}"),
            None => "not seen in feed".to_string(),
        },
        crate::watcher::WatchStateName::Active => match entry.delay_secs {
            Some(d) if d >= 0 => format!("active, GPS was on {d}s after schedule"),
            Some(d) => format!("active, GPS was on {}s before schedule", -d),
            None => "active".to_string(),
        },
        // evaluate() never yields completed; kept for exhaustiveness.
        crate::watcher::WatchStateName::Completed => "completed".to_string(),
    };

    let mut v = serde_json::to_value(&entry).map_err(|e| AppError::bad_request(e.to_string()))?;
    v["date"] = serde_json::json!(chosen.0);
    v["message"] = serde_json::json!(message);
    Ok(Json(v))
}

/// Server-sent events. With no filter, or with ?trips=all, every trip in
/// the feed is served: one stream works as a live data hub for many
/// clients at once.
///
/// Query: ?trips=id1,id2 (omit or 'all' for every trip).
/// Emits a `position` batch after each poll, `gps_active` when a trip first
/// appears in the feed, and `state` on schedule-aware state transitions.
pub async fn stream(
    State(state): State<AppState>,
    Query(params): Query<StreamQuery>,
) -> Sse<impl Stream<Item = Result<Event, serde_json::Error>> + Send> {
    // No filter, or ?trips=all: serve every trip in the feed.
    let watch_all = params.trips.trim().is_empty() || params.trips.trim() == "all";
    let allowed: HashSet<String> = if watch_all {
        HashSet::new()
    } else {
        params
            .trips
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect()
    };

    let mut rx = state.events.subscribe();

    let stream = async_stream::try_stream! {
        loop {
            match rx.recv().await {
                Ok(FeedEvent::GpsActive { trip_id }) if watch_all || allowed.contains(&trip_id) => {
                    yield Event::default().event("gps_active").data(trip_id);
                }
                // GpsActive outside our filter set: ignore.
                Ok(FeedEvent::GpsActive { .. }) => {}
                // Key failover announcements reach every subscriber.
                Ok(FeedEvent::KeySwitch { ref provider, ref label }) => {
                    yield Event::default().event("key_switch").data(serde_json::to_string(&serde_json::json!({ "provider": provider, "label": label }))?);
                }
                // Watch state transitions for trips in our filter set.
                Ok(FeedEvent::WatchState(ref entry)) if watch_all || allowed.contains(&entry.trip_id) => {
                    yield Event::default().event("state").data(serde_json::to_string(entry)?);
                }
                Ok(FeedEvent::WatchState(_)) => {}
                Ok(FeedEvent::Positions(all)) => {
                    let batch: Vec<_> = if watch_all {
                        all
                    } else {
                        all.into_iter().filter(|p| allowed.contains(&p.trip_id)).collect()
                    };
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
pub(crate) struct TripWatchQuery {
    /// Schedule date of the trip to arm, in YYYY-MM-DD.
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
