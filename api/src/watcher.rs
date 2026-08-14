//! Schedule-aware watching. Each stored trip with a scheduled departure
//! runs a small state machine: waiting -> armed -> late, or active as soon
//! it shows up in the feed. Transitions are emitted as SSE events.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::TimeZone;
use serde::Serialize;

/// Alerting starts this many seconds before the scheduled departure.
pub const WATCH_WINDOW_SECS: i64 = 1_800; // 30 minutes
/// A trip absent past first_dep + grace is reported late (once).
pub const LATE_GRACE_SECS: i64 = 60;
/// An active entry missing from the feed this long falls back to schedule.
const ACTIVE_STALE_SECS: i64 = 600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchStateName {
    /// More than WATCH_WINDOW before first_dep. No alerting yet.
    Waiting,
    /// Within the watch window, watching for GPS activation.
    Armed,
    /// Past first_dep + LATE_GRACE and still absent from the feed.
    Late,
    /// First sight in the feed; activation time and delay recorded.
    Active,
}

/// Watch state of one trip (trip ids are unique per day).
#[derive(Debug, Clone, Serialize)]
pub struct WatchEntry {
    pub trip_id: String,
    /// Scheduled departure from the first stop (ISO 8601 local time).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_dep: Option<String>,
    pub state: WatchStateName,
    /// Unix seconds of the first feed sighting.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activated_at: Option<i64>,
    /// Seconds from scheduled departure to activation (negative = early).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delay_secs: Option<i64>,
}

/// Shared map of watched trips, updated by the watcher task and read by
/// /status. Keyed by trip id.
pub struct WatcherState {
    entries: RwLock<HashMap<String, WatchEntry>>,
}

impl WatcherState {
    pub fn new() -> Self {
        Self { entries: RwLock::new(HashMap::new()) }
    }

    pub fn get(&self, trip_id: &str) -> Option<WatchEntry> {
        self.entries.read().ok()?.get(trip_id).cloned()
    }

    /// True while any trip is being actively watched (armed or late).
    /// Drives the adaptive feed poll interval.
    pub fn any_hot(&self) -> bool {
        self.entries.read().map_or(false, |m| {
            m.values().any(|e| matches!(e.state, WatchStateName::Armed | WatchStateName::Late))
        })
    }

    /// Insert or replace an entry. Returns true when the entry is new or
    /// its state changed; unchanged entries are left untouched so earlier
    /// activation data survives.
    pub fn set(&self, entry: &WatchEntry) -> bool {
        let mut map = match self.entries.write().ok() {
            Some(m) => m,
            None => return false,
        };
        let changed = map.get(&entry.trip_id).map_or(true, |old| old.state != entry.state);
        if !changed {
            return false;
        }
        map.insert(entry.trip_id.clone(), entry.clone());
        true
    }
}

fn now_unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64
}

/// Parse a local "YYYY-MM-DDTHH:MM:SS" string (fractional seconds ignored)
/// into unix seconds, interpreting it with the server's local offset.
pub fn parse_dep(iso: &str) -> Option<i64> {
    let base = iso.trim();
    if base.len() < 19 {
        return None;
    }
    let naive = chrono::NaiveDateTime::parse_from_str(&base[..19], "%Y-%m-%dT%H:%M:%S").ok()?;
    chrono::Local.from_local_datetime(&naive).earliest().map(|dt| dt.timestamp())
}

/// Compute the watch state for one trip from schedule, feed presence and
/// the previous entry. `pos_received_at` is the unix time of the cached
/// position (None when absent). Trips without a schedule stay in waiting /
/// active states only: no arming or late detection.
pub fn evaluate(
    trip_id: &str,
    first_dep_iso: Option<&str>,
    prev: Option<&WatchEntry>,
    pos_received_at: Option<i64>,
    now: i64,
) -> WatchEntry {
    let dep = first_dep_iso.and_then(parse_dep);
    let seen = pos_received_at.is_some();

    // Already active and still visible (or gone for less than a few
    // minutes): keep the original activation data.
    if let Some(p) = prev {
        if p.state == WatchStateName::Active
            && (seen || now - p.activated_at.unwrap_or(now) <= ACTIVE_STALE_SECS)
        {
            return p.clone();
        }
    }

    let mut entry = WatchEntry {
        trip_id: trip_id.to_string(),
        first_dep: first_dep_iso.map(String::from),
        state: WatchStateName::Waiting,
        activated_at: None,
        delay_secs: None,
    };

    if seen {
        let at = pos_received_at.unwrap_or(now);
        entry.state = WatchStateName::Active;
        entry.activated_at = Some(at);
        entry.delay_secs = dep.map(|d| at - d);
    } else if let Some(d) = dep {
        if now < d - WATCH_WINDOW_SECS {
            entry.state = WatchStateName::Waiting;
        } else if now > d + LATE_GRACE_SECS {
            entry.state = WatchStateName::Late;
        } else {
            entry.state = WatchStateName::Armed;
        }
    }

    entry
}

/// One watcher cycle: evaluate every stored trip for today and tomorrow,
/// update the shared map, emit events on transitions out of waiting.
pub async fn run_cycle(state: &crate::state::AppState) {
    let now = now_unix();
    let local = chrono::Local::now();
    let today = local.format("%F").to_string();
    let tomorrow = (local + chrono::TimeDelta::days(1)).format("%F").to_string();

    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT trip_id, first_dep FROM trips \
         WHERE date IN (?, ?) AND first_dep IS NOT NULL",
    )
    .bind(&today)
    .bind(&tomorrow)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();

    for (trip_id, first_dep_iso) in rows {
        let pos = state.cache.get(&trip_id).map(|p| p.received_at as i64);
        let prev = state.watcher.get(&trip_id);

        let entry = evaluate(
            &trip_id,
            Some(first_dep_iso.as_str()),
            prev.as_ref(),
            pos,
            now,
        );

        if state.watcher.set(&entry) {
            match entry.state {
                WatchStateName::Waiting => {}
                _ => {
                    tracing::info!(trip_id = %trip_id, state = ?entry.state, "watch state changed");
                    state.events.send(crate::cache::FeedEvent::WatchState(entry)).ok();
                }
            }
        }
    }
}

/// Background watcher task. Cycles every 10 s while trips are hot, every
/// 60 s otherwise.
pub async fn run_watcher(state: Arc<crate::state::AppState>) {
    tracing::info!("starting schedule watcher");
    loop {
        run_cycle(&state).await;
        let secs = if state.watcher.any_hot() { 10 } else { 60 };
        tokio::time::sleep(std::time::Duration::from_secs(secs)).await;
    }
}
