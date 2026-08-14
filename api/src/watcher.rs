//! Schedule-aware watching. Each stored trip with a scheduled departure
//! runs a small state machine: waiting -> armed -> late, or active as soon
//! it shows up in the feed. Transitions are emitted as SSE events.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::TimeZone;
use serde::Serialize;

/// Alerting starts this many seconds before the scheduled departure.
pub const WATCH_WINDOW_SECS: i64 = 1_800; // 30 minutes
/// A trip absent past first_dep + grace is reported late (once).
pub const LATE_GRACE_SECS: i64 = 60;
/// Past last_dep plus this many seconds a watch auto-completes and the
/// trip can no longer be armed.
pub const DONE_GRACE_SECS: i64 = 900; // 15 minutes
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
    /// Last scheduled stop plus grace has passed. Terminal state, emitted
    /// once, then the trip is dropped from the watch set.
    Completed,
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

    /// Remove one entry (explicit unwatch or auto-completion).
    pub fn remove(&self, trip_id: &str) -> Option<WatchEntry> {
        let mut map = self.entries.write().ok()?;
        map.remove(trip_id)
    }

    /// Drop every entry whose trip id is not in `keep`. Cycles through the
    /// active watch list, so this both implements unwatching and stops old
    /// (e.g. late) entries from pinning the feed poll to hot cadence.
    pub fn retain_only(&self, keep: &HashSet<String>) {
        if let Ok(mut map) = self.entries.write() {
            map.retain(|id, _| keep.contains(id));
        }
    }

    /// All current entries, sorted by trip id (for GET /watch).
    pub fn all(&self) -> Vec<WatchEntry> {
        let Ok(map) = self.entries.read() else { return Vec::new() };
        let mut v: Vec<WatchEntry> = map.values().cloned().collect();
        v.sort_by(|a, b| a.trip_id.cmp(&b.trip_id));
        v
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

/// True once the trip's last scheduled stop plus DONE_GRACE_SECS has
/// passed. Completed is terminal: the trip can no longer be armed.
pub fn completed(last_dep_iso: Option<&str>, now: i64) -> bool {
    match last_dep_iso.and_then(parse_dep) {
        Some(t) => now > t + DONE_GRACE_SECS,
        None => false, // schedule unknown; cannot complete without it
    }
}

/// One watcher cycle over the active watch list for today and tomorrow:
/// auto-complete finished trips (emitted once), evaluate the rest, drop map
/// entries that left the list, and clear stale flags from earlier days.
pub async fn run_cycle(state: &crate::state::AppState) {
    let now = now_unix();
    let local = chrono::Local::now();
    let today = local.format("%F").to_string();
    let tomorrow = (local + chrono::TimeDelta::days(1)).format("%F").to_string();

    let rows: Vec<(String, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT trip_id, date, first_dep, last_dep FROM trips \
         WHERE date IN (?, ?) AND watched = 1 AND first_dep IS NOT NULL",
    )
    .bind(&today)
    .bind(&tomorrow)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();

    let mut keep = HashSet::new();
    for (trip_id, row_date, first_dep_iso, last_dep_iso) in rows {
        if completed(last_dep_iso.as_deref(), now) {
            // Terminal: emit once and disarm. The flag lives in SQLite so a
            // restart cannot re-arm it; PUT /watch refuses to set it again.
            tracing::info!(trip_id = %trip_id, "trip watch auto-completed");
            sqlx::query("UPDATE trips SET watched = 0 WHERE trip_id = ? AND date = ?")
                .bind(&trip_id)
                .bind(&row_date)
                .execute(&state.db)
                .await
                .ok();
            let done = WatchEntry {
                trip_id: trip_id.clone(),
                first_dep: first_dep_iso,
                state: WatchStateName::Completed,
                activated_at: None,
                delay_secs: None,
            };
            state.events.send(crate::cache::FeedEvent::WatchState(done)).ok();
            continue;
        }

        keep.insert(trip_id.clone());
        let pos = state.cache.get(&trip_id).map(|p| p.received_at as i64);
        let prev = state.watcher.get(&trip_id);

        let entry = evaluate(
            &trip_id,
            first_dep_iso.as_deref(),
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

    // Entries no longer in the active list (unwatched, completed, or past
    // their date) are dropped; without this a late trip would pin the feed
    // poll to hot cadence until restart.
    state.watcher.retain_only(&keep);

    // Stale flags from earlier days are meaningless and get cleared. Cheap:
    // one small update per cycle on a tiny table.
    sqlx::query("UPDATE trips SET watched = 0 WHERE date < ? AND watched = 1")
        .bind(&today)
        .execute(&state.db)
        .await
        .ok();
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::AppState;

    async fn test_state() -> AppState {
        let db = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect(":memory:")
            .await
            .expect("db");
        AppState::new(
            std::time::Duration::from_secs(10),
            std::time::Duration::from_secs(60),
            db,
        )
    }

    /// Insert one stored trip row. Returns nothing; trips are looked up in
    /// the DB by the test itself.
    async fn insert_trip(
        state: &AppState,
        trip_id: &str,
        date: &str,
        first_dep: Option<&str>,
        last_dep: Option<&str>,
        watched: i64,
    ) {
        sqlx::query(
            "INSERT INTO trips (trip_id, date, stops_json, first_dep, last_dep, fetched_at, watched) \
             VALUES (?, ?, '[]', ?, ?, 0, ?)",
        )
        .bind(trip_id)
        .bind(date)
        .bind(first_dep)
        .bind(last_dep)
        .bind(watched)
        .execute(&state.db)
        .await
        .unwrap();
    }

    /// Local ISO 8601 for `offset` seconds from now (matches parse_dep).
    fn dep_at(offset: i64) -> String {
        let dt = chrono::Local::now() + chrono::TimeDelta::seconds(offset);
        dt.format("%Y-%m-%dT%H:%M:%S").to_string()
    }

    /// Migrations (including 0005_watch) must be applied before use.
    async fn migrated_state() -> AppState {
        let state = test_state().await;
        crate::db::run_migrations(&state.db)
            .await
            .expect("migrations");
        state
    }

    #[tokio::test]
    async fn cycle_watches_only_flagged_trips() {
        let today = chrono::Local::now().format("%F").to_string();
        let state = migrated_state().await;
        // Not armed: no flag. Armed: within the watch window.
        insert_trip(&state, "t-off", &today, Some(&dep_at(900)), None, 0).await;
        insert_trip(&state, "t-on", &today, Some(&dep_at(900)), None, 1).await;

        run_cycle(&state).await;

        assert!(state.watcher.get("t-off").is_none());
        let on = state.watcher.get("t-on").expect("flagged trip is armed");
        assert_eq!(on.state, WatchStateName::Armed);
    }

    #[tokio::test]
    async fn completed_trip_disarms_and_stays_off() {
        let today = chrono::Local::now().format("%F").to_string();
        let state = migrated_state().await;
        // Last stop long past plus grace: terminal, never enters the map.
        insert_trip(&state, "t-done", &today, Some(&dep_at(-7200)), Some(&dep_at(-3600)), 1).await;

        run_cycle(&state).await;

        assert!(state.watcher.get("t-done").is_none());
        let (watched,): (i64,) = sqlx::query_as(
            "SELECT watched FROM trips WHERE trip_id = 't-done' AND date = ?",
        )
        .bind(&today)
        .fetch_one(&state.db)
        .await
        .unwrap();
        assert_eq!(watched, 0);
        // Nothing hot: the feed poll stays at idle cadence.
        assert!(!state.watcher.any_hot());
    }

    #[tokio::test]
    async fn unwatching_drops_stale_entries() {
        let today = chrono::Local::now().format("%F").to_string();
        let state = migrated_state().await;
        // Past first_dep + grace: late, which pins the hot cadence.
        insert_trip(&state, "t-late", &today, Some(&dep_at(-600)), None, 1).await;

        run_cycle(&state).await;
        assert_eq!(
            state.watcher.get("t-late").expect("late entry").state,
            WatchStateName::Late
        );
        assert!(state.watcher.any_hot());

        sqlx::query("UPDATE trips SET watched = 0 WHERE trip_id = 't-late'")
            .execute(&state.db)
            .await
            .unwrap();
        run_cycle(&state).await;

        assert!(state.watcher.get("t-late").is_none());
        assert!(!state.watcher.any_hot());
    }

    #[test]
    fn completed_requires_known_last_dep_in_the_past() {
        let now = chrono::Utc::now().timestamp();
        assert!(!completed(None, now));
        assert!(completed(Some(&dep_at(-10_000)), now));
        assert!(!completed(Some(&dep_at(3600)), now));
    }
}
