//! API key pool: selection with failover, rolling 30-day usage accounting,
//! and runtime management (seed from env, add, remove, list).

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use chrono::Local;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

/// One row in the api_keys table. The raw key value is never serialized.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct KeyRow {
    pub id: i64,
    pub provider: String,
    pub label: Option<String>,
    #[allow(dead_code)] // only read in-process, never sent to clients
    pub key: String,
    pub limit_30d: Option<i64>,
    /// Max requests per UTC minute; NULL = no per-minute limit.
    pub limit_per_min: Option<i64>,
}

/// Whether a usable key exists for a provider.
/// Remember which key id is in use per provider so a switch (failover)
/// can be announced with one log line + SSE event.
pub type LastKey = Arc<RwLock<HashMap<String, i64>>>;

pub fn announce_switch(
    last: &LastKey,
    key: &KeyRow,
    events: &tokio::sync::broadcast::Sender<crate::cache::FeedEvent>,
) {
    let prev = last.read().ok().and_then(|m| m.get(&key.provider).copied());
    if prev == Some(key.id) {
        return; // unchanged, nothing to announce
    }
    if let Ok(mut m) = last.write() {
        m.insert(key.provider.clone(), key.id);
    }
    tracing::info!(provider = %key.provider, key_id = key.id, label = ?key.label, "api key in use");
    events
        .send(crate::cache::FeedEvent::KeySwitch {
            provider: key.provider.clone(),
            label: key.label.clone(),
        })
        .ok();
}

#[derive(Debug)]
pub enum KeyAvailability {
    /// No keys registered at all (seed or POST /keys first).
    None,
    /// Keys exist but every limited one is inside its rolling 30-day budget.
    Exhausted,
    Ready(KeyRow),
}

/// Mask a key for display: `ab12...ef34`.
pub fn mask(key: &str) -> String {
    let bytes = key.as_bytes();
    if bytes.len() <= 8 {
        return "****".to_string();
    }
    format!("{}...{}", &key[..4], &key[key.len() - 4..])
}

/// Seed keys from environment variables on first startup: a provider gets
/// its env key only when it has no rows yet.
pub async fn seed(pool: &SqlitePool, gtfs: Option<&str>, rest: Option<&str>) {
    for (provider, value) in [("gtfs", gtfs), ("rest", rest)] {
        let Some(value) = value.filter(|v| !v.is_empty()) else { continue };
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM api_keys WHERE provider = ?")
            .bind(provider)
            .fetch_one(pool)
            .await
            .unwrap_or(0);
        if count == 0 {
            let res = sqlx::query(
                "INSERT INTO api_keys (provider, label, key) VALUES (?, 'env', ?)",
            )
            .bind(provider)
            .bind(value)
            .execute(pool)
            .await;
            match res {
                Ok(_) => tracing::info!(provider, "seeded api key from environment"),
                Err(err) => tracing::warn!("failed to seed {provider} key: {err}"),
            }
        }
    }
}

/// Total requests per key over the rolling last 30 days (including today).
async fn usage_30d(pool: &SqlitePool) -> Result<HashMap<i64, i64>, sqlx::Error> {
    let since = Local::now() - chrono::TimeDelta::days(29);
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT key_id, SUM(count) FROM usage WHERE day >= ? GROUP BY key_id",
    )
    .bind(since.format("%F").to_string())
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

/// Requests per key in the current UTC minute (the rate-limit window).
pub(crate) fn current_minute() -> i64 {
    (crate::db::now_unix() / 60) * 60
}

async fn usage_this_minute(pool: &SqlitePool) -> Result<HashMap<i64, i64>, sqlx::Error> {
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT key_id, SUM(count) FROM key_usage_series WHERE minute_ts = ? GROUP BY key_id",
    )
    .bind(current_minute())
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

/// Pick the first key in list order whose rolling 30-day window and current
/// minute are not full. Keys without a local limit never fill up locally.
pub async fn select_key(
    pool: &SqlitePool,
    provider: &str,
) -> Result<KeyAvailability, sqlx::Error> {
    let keys: Vec<KeyRow> = sqlx::query_as("SELECT * FROM api_keys WHERE provider = ? ORDER BY id")
        .bind(provider)
        .fetch_all(pool)
        .await?;

    if keys.is_empty() {
        return Ok(KeyAvailability::None);
    }

    let usage_30d = usage_30d(pool).await?;
    let usage_min = usage_this_minute(pool).await?;
    for k in &keys {
        let full_30d = matches!(
            (k.limit_30d, usage_30d.get(&k.id)),
            (Some(limit), Some(used)) if *used >= limit
        );
        let full_min = matches!(
            (k.limit_per_min, usage_min.get(&k.id)),
            (Some(limit), Some(used)) if *used >= limit
        );
        if !full_30d && !full_min {
            return Ok(KeyAvailability::Ready(k.clone()));
        }
    }
    Ok(KeyAvailability::Exhausted)
}

/// Count one upstream request for a key in its daily row and per-minute
/// series point. Call this once per successful outbound call, no code path
/// bypasses it.
pub async fn bump_usage(pool: &SqlitePool, key_id: i64) -> Result<(), sqlx::Error> {
    let day = Local::now().format("%F").to_string();
    sqlx::query(
        "INSERT INTO usage (key_id, day, count) VALUES (?, ?, 1) \
         ON CONFLICT (key_id, day) DO UPDATE SET count = count + 1",
    )
    .bind(key_id)
    .bind(day)
    .execute(pool)
    .await?;
    sqlx::query(
        "INSERT INTO key_usage_series (key_id, minute_ts, count) VALUES (?, ?, 1) \
         ON CONFLICT (key_id, minute_ts) DO UPDATE SET count = count + 1",
    )
    .bind(key_id)
    .bind(current_minute())
    .execute(pool)
    .await?;
    Ok(())
}

/// Key summary for GET /keys. Raw values are masked.
#[derive(Debug, Serialize)]
pub struct KeyInfo {
    pub id: i64,
    pub provider: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub value: String,
    /// Rolling last-30-days request count for this key.
    pub usage_30d: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit_30d: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining_30d: Option<i64>,
    /// Requests in the current UTC minute (rate-limit window).
    pub usage_1min: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit_per_min: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining_1min: Option<i64>,
    /// True when this is the key currently selected for its provider.
    pub active: bool,
}

/// List keys with usage vs budget. `active` marks the first usable key in
/// list order per provider (the one select_key would return).
pub async fn list_keys(
    pool: &SqlitePool,
    provider: Option<&str>,
) -> Result<Vec<KeyInfo>, sqlx::Error> {
    let providers = match provider {
        Some(p) => vec![p.to_string()],
        None => vec!["rest".to_string(), "gtfs".to_string()],
    };

    let usage = usage_30d(pool).await?;
    let usage_min = usage_this_minute(pool).await?;
    let mut out: Vec<KeyInfo> = Vec::new();

    for p in &providers {
        let active_id = match select_key(pool, p).await? {
            KeyAvailability::Ready(k) => Some(k.id),
            _ => None,
        };

        let keys: Vec<KeyRow> = sqlx::query_as(
            "SELECT * FROM api_keys WHERE provider = ? ORDER BY id",
        )
        .bind(p)
        .fetch_all(pool)
        .await?;

        for k in keys {
            let used = usage.get(&k.id).copied().unwrap_or(0);
            let used_min = usage_min.get(&k.id).copied().unwrap_or(0);
            out.push(KeyInfo {
                id: k.id,
                provider: k.provider.clone(),
                label: k.label.clone(),
                value: mask(&k.key),
                usage_30d: used,
                limit_30d: k.limit_30d,
                remaining_30d: k.limit_30d.map(|limit| (limit - used).max(0)),
                usage_1min: used_min,
                limit_per_min: k.limit_per_min,
                remaining_1min: k.limit_per_min.map(|limit| (limit - used_min).max(0)),
                active: Some(k.id) == active_id,
            });
        }
    }

    Ok(out)
}

/// Body for POST /keys.
#[derive(Debug, Deserialize)]
pub struct AddKeyBody {
    pub provider: String,
    #[serde(default)]
    pub label: Option<String>,
    pub key: String,
    #[serde(default)]
    pub limit_30d: Option<i64>,
    #[serde(default)]
    pub limit_per_min: Option<i64>,
}

/// Insert a new key. Returns its id.
pub async fn add_key(
    pool: &SqlitePool,
    body: AddKeyBody,
) -> Result<i64, sqlx::Error> {
    let result = sqlx::query(
        "INSERT INTO api_keys (provider, label, key, limit_30d, limit_per_min) \
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(body.provider)
    .bind(&body.label)
    .bind(&body.key)
    .bind(body.limit_30d)
    .bind(body.limit_per_min)
    .execute(pool)
    .await?;
    Ok(result.last_insert_rowid())
}

/// Partial update for PATCH /keys/{id}. `None` leaves a field untouched,
/// `Some(None)` clears it (label empty, or no limit).
pub async fn update_key(
    pool: &SqlitePool,
    id: i64,
    label: Option<Option<String>>,
    limit_30d: Option<Option<i64>>,
    limit_per_min: Option<Option<i64>>,
) -> Result<bool, sqlx::Error> {
    let current: Option<KeyRow> =
        sqlx::query_as("SELECT * FROM api_keys WHERE id = ?")
            .bind(id)
            .fetch_optional(pool)
            .await?;
    let Some(k) = current else { return Ok(false) };

    sqlx::query("UPDATE api_keys SET label = ?, limit_30d = ?, limit_per_min = ? WHERE id = ?")
        .bind(label.unwrap_or_else(|| k.label.clone()))
        .bind(limit_30d.unwrap_or(k.limit_30d))
        .bind(limit_per_min.unwrap_or(k.limit_per_min))
        .bind(id)
        .execute(pool)
        .await?;
    Ok(true)
}

/// Per-minute usage series for one key over the last `minutes` minutes,
/// oldest first. Minutes with no traffic have no row (read as zero).
/// Returns None when no api_keys row exists for id.
pub async fn usage_series(
    pool: &SqlitePool,
    id: i64,
    minutes: i64,
) -> Result<Option<Vec<(i64, i64)>>, sqlx::Error> {
    let exists: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM api_keys WHERE id = ?")
            .bind(id)
            .fetch_one(pool)
            .await?;
    if exists == 0 {
        return Ok(None);
    }

    let since = current_minute() - (minutes as i64 * 60);
    let rows: Vec<(i64, i64)> = sqlx::query_as("SELECT minute_ts, count FROM key_usage_series \
                    WHERE key_id = ? AND minute_ts > ? ORDER BY minute_ts")
        .bind(id)
        .bind(since)
        .fetch_all(pool)
        .await?;
    Ok(Some(rows))
}

/// Remove a key and its usage rows. Returns false when no row matched.
pub async fn remove_key(pool: &SqlitePool, id: i64) -> Result<bool, sqlx::Error> {
    let series =
        sqlx::query("DELETE FROM key_usage_series WHERE key_id = ?")
            .bind(id)
            .execute(pool)
            .await?;
    let usage = sqlx::query("DELETE FROM usage WHERE key_id = ?").bind(id).execute(pool).await?;
    let keys = sqlx::query("DELETE FROM api_keys WHERE id = ?").bind(id).execute(pool).await?;
    Ok(keys.rows_affected() > 0 || usage.rows_affected() > 0 || series.rows_affected() > 0)
}
