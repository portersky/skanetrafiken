use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::broadcast;

use crate::cache::{FeedEvent, PositionCache};
use crate::watcher::WatcherState;

/// Shared application state for all handlers.
#[derive(Clone)]
pub struct AppState {
    pub cache: Arc<PositionCache>,
    /// Broadcast channel for live events (position batches, gps_active).
    pub events: broadcast::Sender<FeedEvent>,
    pub http: reqwest::Client,
    /// SQLite pool for position history and stored trips.
    pub db: sqlx::SqlitePool,
    /// TTL cache for Trafiklab REST proxy responses.
    pub rest_cache: Arc<TtlCache<Value>>,
    pub poll_interval: Duration,
    /// Feed poll interval when no trip is being watched (quiet hours).
    pub poll_interval_idle: Duration,
    /// Watch state for schedule-aware trips.
    pub watcher: Arc<WatcherState>,
    /// Last selected key id per provider (failover announcement).
    pub last_key: crate::keys::LastKey,
}

impl AppState {
    pub fn new(
        poll_interval: Duration,
        poll_interval_idle: Duration,
        db: sqlx::SqlitePool,
    ) -> Self {
        let (events, _) = broadcast::channel(256);
        Self {
            cache: Arc::new(PositionCache::new()),
            events,
            http: reqwest::Client::new(),
            db,
            rest_cache: Arc::new(TtlCache::new(Duration::from_secs(30))),
            poll_interval,
            poll_interval_idle,
            watcher: Arc::new(WatcherState::new()),
            last_key: Arc::new(RwLock::new(HashMap::new())),
        }
    }
}

/// Small in-memory TTL cache. Keeps the Trafiklab REST proxy from
/// hammering upstream when several clients ask for the same stop at once.
pub struct TtlCache<T> {
    map: RwLock<HashMap<String, (Instant, T)>>,
    ttl: Duration,
}

impl<T: Clone> TtlCache<T> {
    pub fn new(ttl: Duration) -> Self {
        Self { map: RwLock::new(HashMap::new()), ttl }
    }

    /// Get a cached value if it is still fresh.
    pub fn get(&self, key: &str) -> Option<T> {
        let map = self.map.read().ok()?;
        let (at, value) = map.get(key)?;
        (at.elapsed() < self.ttl).then(|| value.clone())
    }

    /// Store a value with the current timestamp.
    pub fn put(&self, key: &str, value: T) {
        if let Ok(mut map) = self.map.write() {
            map.insert(key.to_string(), (Instant::now(), value));
        }
    }
}
