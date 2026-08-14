mod cache;
mod config;
mod db;
mod error;
mod keys;
mod routes;
mod state;
mod watcher;

use std::sync::Arc;

use axum::routing::get;
use axum::Json;
use dotenvy::dotenv;
use serde_json::json;
use tokio::net::TcpListener;
use tower_http::cors::CorsLayer;

use crate::config::AppConfig;
use crate::db::{DbConfig, init_pool};
use crate::state::AppState;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt::init();
    dotenv().ok();

    let app_config = match AppConfig::from_env() {
        Ok(c) => c,
        Err(err) => {
            eprintln!("config error: {err}");
            std::process::exit(1);
        }
    };

    if app_config.api_key_gtfs.is_none() {
        tracing::warn!("SKANETRAFIK_API_KEY_GTFS not set, gtfs feed stays off until a key is added via POST /api/v1/keys");
    }
    if app_config.api_key_rest.is_none() {
        tracing::warn!("SKANETRAFIK_API_KEY_REST not set, REST proxy returns 503 until a key is added via POST /api/v1/keys");
    }

    let db_config = DbConfig::from_env();
    let db = match init_pool(&db_config).await {
        Ok(pool) => pool,
        Err(err) => {
            eprintln!("database error: {err}");
            std::process::exit(1);
        }
    };

    keys::seed(
        &db,
        app_config.api_key_gtfs.as_deref(),
        app_config.api_key_rest.as_deref(),
    )
    .await;

    let state = AppState::new(
        app_config.poll_interval,
        app_config.poll_interval_idle,
        db,
    );
    tokio::spawn(cache::run_poller(Arc::new(state.clone())));
    tokio::spawn(watcher::run_watcher(Arc::new(state.clone())));

    let app = build_app(state);

    println!("skt-api listening on http://{}", app_config.bind_addr);
    if app_config.bind_addr.ip().is_unspecified() {
        println!("  (bound to all interfaces; use the machine's LAN IP for other devices)");
    }

    let listener = match TcpListener::bind(app_config.bind_addr).await {
        Ok(l) => l,
        Err(err) => {
            eprintln!("failed to bind {}: {}", app_config.bind_addr, err);
            std::process::exit(1);
        }
    };

    // Graceful shutdown on Ctrl+C (SIGINT) or SIGTERM. Drains in-flight
    // requests and lets the poller task exit instead of being killed.
    let shutdown = async {
        let ctrl_c = async {
            tokio::signal::ctrl_c().await.expect("install Ctrl+C handler");
        };

        #[cfg(unix)]
        let terminate = async {
            use tokio::signal::unix::{SignalKind, signal};
            signal(SignalKind::terminate())
                .expect("install SIGTERM handler")
                .recv()
                .await;
        };

        #[cfg(not(unix))]
        let terminate = std::future::pending::<()>();

        tokio::select! {
            _ = ctrl_c => {},
            _ = terminate => {},
        }

        tracing::info!("shutdown signal received, draining connections...");
    };

    if let Err(err) = axum::serve(listener, app).with_graceful_shutdown(shutdown).await {
        eprintln!("server error: {err}");
        std::process::exit(1);
    }
    tracing::info!("server stopped");
}

fn build_app(state: AppState) -> axum::Router {
    axum::Router::new()
        // Health / version (always available)
        .route("/version", get(version))
        // API routes under /api
        .nest("/api", routes::api_router())
        .with_state(state)
        .layer(CorsLayer::very_permissive())
}

async fn version() -> Json<serde_json::Value> {
    Json(json!({ "name": "skt-api", "version": env!("CARGO_PKG_VERSION") }))
}
