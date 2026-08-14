use std::collections::HashSet;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive};
use axum::response::{IntoResponse, Sse};
use axum::Json;
use futures::Stream;
use serde::Deserialize;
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

/// Trip details from Trafiklab (TTL-cached proxy).
pub async fn details(
    State(state): State<AppState>,
    Path(trip_id): Path<String>,
    Query(params): Query<TripQuery>,
) -> Result<impl IntoResponse, AppError> {
    let path = format!("/trips/{trip_id}/{}/", params.date);
    Ok(Json(proxied(&state, &path).await?))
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
