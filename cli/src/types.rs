//! Wire types for skt-api responses and SSE event payloads.
//! Mirrors server-side structs (cache::CachedPosition, watcher::WatchEntry,
//! keys::KeyInfo); the CLI keeps its own copies so it does not depend on
//! api-crate internals.

use serde::Deserialize;

/// One position from a `position` SSE batch (mirrors cache::CachedPosition).
#[derive(Debug, Deserialize)]
pub struct FeedPosition {
    pub trip_id: String,
    pub latitude: f64,
    pub longitude: f64,
    /// Speed in meters/second (raw feed value).
    pub speed: f32,
    /// Bearing in degrees (raw feed value).
    /// When the server received this position (unix seconds).
    pub received_at: u64,
}

/// Watch state for one trip. Deserializes from both the /status response
/// (which adds date + message) and `state` SSE events.
#[derive(Debug, Clone, Deserialize)]
pub struct WatchStatus {
    pub trip_id: String,
    /// Scheduled departure of the first stop (ISO 8601 local time).
    #[serde(default)]
    pub first_dep: Option<String>,
    /// waiting / armed / late / active (server sends snake_case).
    pub state: String,
    /// Present only on /status responses.
    #[serde(default)]
    pub date: Option<String>,
    /// Human-readable summary, present only on /status responses.
    #[serde(default)]
    pub message: Option<String>,
}

/// One row of GET /api/v1/keys (value already masked by the server).
#[derive(Debug, Deserialize)]
pub struct KeyInfo {
    pub id: i64,
    pub provider: String,
    #[serde(default)]
    pub label: Option<String>,
    pub value: String,
    pub usage_30d: i64,
    #[serde(default)]
    pub limit_30d: Option<i64>,
    #[serde(default)]
    pub remaining_30d: Option<i64>,
    /// Requests in the current minute (rate-limit window).
    #[serde(default)]
    pub usage_1min: i64,
    #[serde(default)]
    pub limit_per_min: Option<i64>,
    pub active: bool,
}
