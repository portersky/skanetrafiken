//! SQLite pool initialization, migrations, and persistence helpers.

use std::env;
use std::time::{SystemTime, UNIX_EPOCH};

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;

/// Runtime database configuration.
#[derive(Debug, Clone)]
pub struct DbConfig {
    /// SQLite database file path (or `:memory:`).
    pub database_url: String,
}

impl DbConfig {
    /// Load DB config from the `DATABASE_URL` env var. Defaults to a file
    /// next to the executable so it works from any CWD.
    pub fn from_env() -> Self {
        let database_url = env::var("DATABASE_URL").unwrap_or_else(|_| {
            let db_path = std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(|p| p.to_path_buf().join("skt-api.db")))
                .unwrap_or_else(|| std::path::PathBuf::from("skt-api.db"));
            db_path.to_string_lossy().replace('\\', "/")
        });

        Self { database_url }
    }
}

/// Errors from initializing or verifying the DB pool.
#[derive(Debug, thiserror::Error)]
pub enum DbInitError {
    #[error("database connection failed: {0}")]
    Connection(#[from] sqlx::Error),

    #[error("migration failed: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
}

/// Initialize the SQLite pool and run pending migrations.
pub async fn init_pool(config: &DbConfig) -> Result<SqlitePool, DbInitError> {
    tracing::info!(url = %config.database_url, "connecting to database");

    // Build connect options from a path so Windows drive letters and
    // relative paths are handled correctly (sqlx URL parsing is finicky on
    // Windows).
    let mut opts = SqliteConnectOptions::new().create_if_missing(true);
    if config.database_url == ":memory:" {
        opts = opts.filename(":memory:");
    } else {
        opts = opts.filename(std::path::Path::new(&config.database_url));
    }

    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await?;

    sqlx::query("SELECT 1").execute(&pool).await?;
    run_migrations(&pool).await?;

    tracing::info!("database ready, migrations applied");
    Ok(pool)
}

/// Apply pending migrations to an existing pool.
pub async fn run_migrations(pool: &SqlitePool) -> Result<(), sqlx::migrate::MigrateError> {
    // Migrations live at the workspace root, shared by all crates.
    let migrations_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("migrations");
    sqlx::migrate::Migrator::new(migrations_dir)
        .await?
        .run(pool)
        .await
}

/// Current time in unix seconds.
pub(crate) fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0) as i64
}

/// Batch-insert one feed poll into the positions table in a single
/// transaction. History is kept indefinitely; there is no pruning.
pub async fn persist_positions(
    pool: &SqlitePool,
    positions: &[skt_core::gtfs_rt::VehiclePosition],
) -> Result<(), sqlx::Error> {
    let ts = now_unix();

    let mut tx = pool.begin().await?;
    for p in positions {
        sqlx::query(
            "INSERT INTO positions (ts, trip_id, vehicle_id, lat, lon, speed, bearing, feed_ts) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(ts)
        .bind(&p.trip_id)
        .bind(&p.vehicle_id)
        .bind(p.latitude)
        .bind(p.longitude)
        .bind(p.speed as f64)
        .bind(p.bearing as f64)
        .bind(Some(p.timestamp as i64))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    tracing::debug!(count = positions.len(), "stored position batch");
    Ok(())
}

/// Upsert a fetched trip into the trips table. `first_dep` is the scheduled
/// departure from the first stop; NULL disables late detection for it.
pub async fn store_trip(
    pool: &SqlitePool,
    trip_id: &str,
    date: &str,
    resp: &skt_core::rest_api::TripResponse,
) -> Result<(), sqlx::Error> {
    let route_name = resp.route.as_ref().and_then(|r| r.designation.clone());
    let direction = resp.route.as_ref().and_then(|r| r.direction.clone());
    let first_dep = resp.calls.first().and_then(|c| c.scheduled_departure.clone());
    let last_dep = resp
        .calls
        .iter()
        .rev()
        .find_map(|c| c.scheduled_departure.clone());
    let stops_json = serde_json::to_string(&resp.calls).unwrap_or_else(|_| "[]".into());

    // The watched flag is not touched on conflict, so re-fetching details
    // for a trip that someone registered keeps it armed.
    sqlx::query(
        "INSERT INTO trips (trip_id, date, route_name, direction, stops_json, first_dep, last_dep, fetched_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT (trip_id, date) DO UPDATE SET \
             route_name = excluded.route_name, \
             direction = excluded.direction, \
             stops_json = excluded.stops_json, \
             first_dep = excluded.first_dep, \
             last_dep = excluded.last_dep, \
             fetched_at = excluded.fetched_at",
    )
    .bind(trip_id)
    .bind(date)
    .bind(route_name)
    .bind(direction)
    .bind(stops_json)
    .bind(&first_dep)
    .bind(&last_dep)
    .bind(now_unix())
    .execute(pool)
    .await?;

    tracing::info!(trip_id, first_dep = ?first_dep, "trip stored");
    Ok(())
}
