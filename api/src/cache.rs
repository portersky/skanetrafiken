use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use skt_core::gtfs_rt::VehiclePosition;
use tokio::sync::broadcast;

/// One vehicle position with the time we received it.
#[derive(Debug, Clone, Serialize)]
pub struct CachedPosition {
    pub trip_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vehicle_id: Option<String>,
    pub latitude: f64,
    pub longitude: f64,
    /// Speed in meters/second (raw feed value).
    pub speed: f32,
    /// Bearing in degrees (raw feed value).
    pub bearing: f32,
    /// Feed timestamp from the GTFS-RT entity (unix seconds).
    pub feed_ts: u64,
    /// When we received this position (unix seconds).
    pub received_at: u64,
}

/// Live events pushed to SSE subscribers.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FeedEvent {
    /// Positions for all currently tracked trips after a poll.
    Positions(Vec<CachedPosition>),
    /// A trip that was not in the previous feed now is (GPS active).
    GpsActive { trip_id: String },
    /// The provider switched to a different key (failover).
    KeySwitch {
        provider: String,
        label: Option<String>,
    },
    /// Schedule-aware watch state transition for one trip.
    WatchState(crate::watcher::WatchEntry),
}

/// In-memory position cache, keyed by trip id. Replaced wholesale on
/// every poll; a trip missing from one poll is gone until it reappears.
pub struct PositionCache {
    map: RwLock<HashMap<String, CachedPosition>>,
}

impl PositionCache {
    pub fn new() -> Self {
        Self { map: RwLock::new(HashMap::new()) }
    }

    /// Get the latest position for a trip.
    pub fn get(&self, trip_id: &str) -> Option<CachedPosition> {
        self.map.read().ok()?.get(trip_id).cloned()
    }

    /// Replace the cache with positions from a new poll and emit events
    /// for trips that just became GPS-active.
    pub fn update(&self, positions: Vec<VehiclePosition>, events: &broadcast::Sender<FeedEvent>) {
        let received_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let mut new_map: HashMap<String, CachedPosition> = HashMap::new();
        for p in positions {
            let Some(trip_id) = p.trip_id else { continue };
            new_map.insert(
                trip_id.clone(),
                CachedPosition {
                    trip_id,
                    vehicle_id: p.vehicle_id,
                    latitude: p.latitude,
                    longitude: p.longitude,
                    speed: p.speed,
                    bearing: p.bearing,
                    feed_ts: p.timestamp as u64,
                    received_at,
                },
            );
        }

        // Trips present now but not in the previous poll. The read guard
        // is dropped before taking the write lock below.
        let newly_active = {
            let old_keys = self
                .map
                .read()
                .map(|m| m.keys().cloned().collect::<HashSet<_>>())
                .unwrap_or_default();
            new_map.keys().filter(|id| !old_keys.contains(*id)).cloned().collect::<Vec<_>>()
        };

        let all: Vec<CachedPosition> = new_map.values().cloned().collect();
        if let Ok(mut map) = self.map.write() {
            *map = new_map;
        }

        for trip_id in newly_active {
            tracing::info!(trip_id = %trip_id, "bus GPS activated");
            events.send(FeedEvent::GpsActive { trip_id }).ok();
        }
        if !all.is_empty() {
            events.send(FeedEvent::Positions(all)).ok();
        }
    }
}

/// Background poller task. Fetches the GTFS-RT feed, updates the position
/// cache and broadcasts events to SSE clients. Adaptive interval: fast
/// while any trip is armed or late, slow otherwise (keeps 30-day budgets
/// low during quiet hours).
pub async fn run_poller(state: Arc<crate::state::AppState>) {
    tracing::info!(
        active_secs = state.poll_interval.as_secs(),
        idle_secs = state.poll_interval_idle.as_secs(),
        "starting gtfs-rt poller"
    );

    loop {
        match crate::keys::select_key(&state.db, "gtfs")
            .await
            .unwrap_or(crate::keys::KeyAvailability::None)
        {
            crate::keys::KeyAvailability::Ready(key) => {
                crate::keys::announce_switch(&state.last_key, &key, &state.events);

                // Map the error to a string up front: Box<dyn Error> is not
                // Send, and it must not be held across the await below.
                match skt_core::gtfs_rt::fetch_vehicle_positions(&state.http, &key.key)
                    .await
                    .map_err(|err| err.to_string())
                {
                    Ok(positions) => {
                        if let Err(err) = crate::db::persist_positions(&state.db, &positions).await {
                            tracing::warn!("failed to store position history: {err}");
                        }
                        if let Err(err) = crate::keys::bump_usage(&state.db, key.id).await {
                            tracing::warn!("failed to count feed request: {err}");
                        }
                        state.cache.update(positions, &state.events);
                    }
                    Err(msg) => tracing::warn!("feed fetch failed: {msg}"),
                }
            }
            crate::keys::KeyAvailability::None => {
                // No gtfs key yet (seed or POST /api/v1/keys). Re-check every
                // cycle so a key added at runtime starts the feed.
                tracing::debug!("feed suspended: no gtfs api key");
            }
            crate::keys::KeyAvailability::Exhausted => {
                // All keys inside their 30-day budget. Suspended until
                // requests age out of the window or a new key is added.
                tracing::debug!("feed suspended: all gtfs api keys at budget");
            }
        }

        // Fast cadence only while something is being watched; coarse idle
        // history otherwise. First fetch happens immediately on boot.
        let interval = if state.watcher.any_hot() {
            state.poll_interval
        } else {
            state.poll_interval_idle
        };
        tokio::time::sleep(interval).await;
    }
}
