use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

/// Server configuration from environment variables.
pub struct AppConfig {
    pub bind_addr: SocketAddr,
    /// How often the GTFS-RT feed is polled while trips are being watched.
    pub poll_interval: Duration,
    /// Feed poll interval when no trip is armed or late (quiet hours).
    pub poll_interval_idle: Duration,
    /// Bootstraps the GTFS-RT feed key. DB-backed keys come later.
    pub api_key_gtfs: Option<String>,
    /// Bootstraps the Trafiklab REST proxy key. DB-backed keys come later.
    pub api_key_rest: Option<String>,
}

impl AppConfig {
    /// Load configuration from the process environment (or .env file).
    pub fn from_env() -> Result<Self, String> {
        let host = match std::env::var("HOST_ALL").as_deref() {
            Ok(v) if v == "true" || v == "1" => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            _ => std::env::var("HOST")
                .ok()
                .and_then(|h| h.parse::<IpAddr>().ok())
                .unwrap_or_else(|| IpAddr::V4(Ipv4Addr::LOCALHOST)),
        };

        let port = env_var("PORT").and_then(|v| v.parse().ok()).unwrap_or(8080);
        let poll_interval_secs =
            env_var("POLL_INTERVAL").and_then(|v| v.parse().ok()).unwrap_or(10);
        let poll_idle_secs = env_var("POLL_INTERVAL_IDLE")
            .and_then(|v| v.parse().ok())
            .unwrap_or(300);

        Ok(Self {
            bind_addr: (host, port).into(),
            poll_interval: Duration::from_secs(poll_interval_secs),
            poll_interval_idle: Duration::from_secs(poll_idle_secs),
            api_key_gtfs: env_var("SKANETRAFIK_API_KEY_GTFS"),
            api_key_rest: env_var("SKANETRAFIK_API_KEY_REST"),
        })
    }
}

fn env_var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|s| !s.is_empty())
}
