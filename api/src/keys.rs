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

/// Pick the first key in list order whose rolling 30-day window is not
/// full. Keys without a local limit never fill up locally.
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

    let usage = usage_30d(pool).await?;
    for k in &keys {
        let full = matches!(
            (k.limit_30d, usage.get(&k.id)),
            (Some(limit), Some(used)) if *used >= limit
        );
        if !full {
            return Ok(KeyAvailability::Ready(k.clone()));
        }
    }
    Ok(KeyAvailability::Exhausted)
}

/// Count one upstream request for a key in its daily row. Call this once
/// per successful outbound call, no code path bypasses it.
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
            out.push(KeyInfo {
                id: k.id,
                provider: k.provider.clone(),
                label: k.label.clone(),
                value: mask(&k.key),
                usage_30d: used,
                limit_30d: k.limit_30d,
                remaining_30d: k.limit_30d.map(|limit| (limit - used).max(0)),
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
}

/// Insert a new key. Returns its id.
pub async fn add_key(
    pool: &SqlitePool,
    body: AddKeyBody,
) -> Result<i64, sqlx::Error> {
    let result = sqlx::query(
        "INSERT INTO api_keys (provider, label, key, limit_30d) VALUES (?, ?, ?, ?)",
    )
    .bind(body.provider)
    .bind(&body.label)
    .bind(&body.key)
    .bind(body.limit_30d)
    .execute(pool)
    .await?;
    Ok(result.last_insert_rowid())
}

/// Remove a key and its usage rows. Returns false when no row matched.
pub async fn remove_key(pool: &SqlitePool, id: i64) -> Result<bool, sqlx::Error> {
    let usage = sqlx::query("DELETE FROM usage WHERE key_id = ?").bind(id).execute(pool).await?;
    let keys = sqlx::query("DELETE FROM api_keys WHERE id = ?").bind(id).execute(pool).await?;
    Ok(keys.rows_affected() > 0 || usage.rows_affected() > 0)
}
