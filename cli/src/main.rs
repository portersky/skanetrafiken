mod config;
mod output;
mod skill;

use std::time::Duration;

use clap::{Parser, Subcommand};
use colored::Colorize;
use reqwest::Client;
use skt_core::gtfs_rt;
use skt_core::rest_api as rest;

#[derive(Parser)]
#[command(name = "skt", version, about = "Skånetrafiken bus tracker")]
struct Cli {
    /// Proxy through an skt-api server (shared polling + caching).
    /// Falls back to the SKT_API_URL environment variable.
    /// Default: talk directly to Trafiklab / Samtrafiken.
    #[arg(short = 'u', long)]
    url: Option<String>,

    /// Print the bundled agent skill file and exit.
    #[arg(long)]
    skills: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Watch a trip until its bus GPS becomes active
    Watch {
        /// Trip ID to watch (from `skt route` or departures)
        #[arg(short = 't', long = "trip-id")]
        trip_id: String,

        /// Poll interval in seconds
        #[arg(short = 'i', long, default_value_t = 10)]
        interval: u64,

        /// Keep polling after the bus becomes active (default: exit)
        #[arg(short = 'f', long)]
        follow: bool,
    },

    /// Show departures from a stop
    Departures {
        /// Stop ID (from `skt search`)
        stop_id: String,
    },

    /// Search for stops by name
    Search {
        /// Name or part of a name to search for
        query: String,
    },

    /// Show all stops and schedule for a trip
    Trip {
        /// Trip ID (from `skt route` or departures)
        trip_id: String,

        /// Start date in YYYY-MM-DD format
        start_date: String,
    },

    /// Find buses from one stop to another
    Route {
        /// Origin stop name or ID
        #[arg(short = 'f', long)]
        from: String,

        /// Destination stop name or ID
        #[arg(short = 't', long)]
        to: String,
    },
}

/// Where data comes from.
enum Source {
    /// Direct access to Trafiklab / Samtrafiken (existing behavior).
    Direct(config::Config),
    /// Proxy through an skt-api server base URL.
    Proxy(String),
}

fn resolve_source(cli_url: Option<String>) -> Result<Source, Box<dyn std::error::Error>> {
    let url = cli_url.or_else(|| std::env::var("SKT_API_URL").ok()).filter(|s| !s.is_empty());
    if let Some(url) = url {
        Ok(Source::Proxy(url.trim_end_matches('/').to_string()))
    } else {
        Ok(Source::Direct(config::Config::load()?))
    }
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();

    if cli.skills {
        skill::print_skill();
        return;
    }

    let source = match resolve_source(cli.url) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("{}", format!("error: {err}").red());
            std::process::exit(1);
        }
    };

    let command = match cli.command {
        Some(command) => command,
        None => {
            Cli::parse_from(["skt", "--help"]);
            unreachable!()
        }
    };

    let http = Client::new();

    let result = match &command {
        Commands::Watch { trip_id, interval, follow } => {
            watch(&http, &source, trip_id, *interval, *follow).await
        }
        Commands::Departures { stop_id } => departures(&http, &source, stop_id).await,
        Commands::Search { query } => search(&http, &source, query).await,
        Commands::Trip { trip_id, start_date } => {
            trip_details(&http, &source, trip_id, start_date).await
        }
        Commands::Route { from, to } => find_route(&http, &source, from, to).await,
    };

    if let Err(err) = result {
        eprintln!("{}", format!("error: {err}").red());
        std::process::exit(1);
    }
}

/// Watch a trip until its bus GPS becomes active.
async fn watch(
    http: &Client,
    source: &Source,
    trip_id: &str,
    interval: u64,
    follow: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    println!(
        "Watching for trip {} ... (Ctrl+C to stop)",
        trip_id.cyan()
    );

    let mut found = false;

    loop {
        if let Some(pos) = fetch_position(http, source, trip_id).await? {
            found = true;
            let speed_kmh = pos.speed * 3.6;
            let bearing = pos.bearing;
            let vehicle_id = pos.vehicle_id.as_deref().unwrap_or("N/A");

            if !follow {
                println!();
            }
            let now = chrono::Local::now().format("%H:%M:%S");
            println!("[{}] {} Trip {}", now.to_string().dimmed(), "🚌".bold(), trip_id.cyan());
            println!("  Position: {:.4}, {:.4}", pos.latitude, pos.longitude);
            println!("  Speed: {:.1} km/h", speed_kmh);
            println!("  Bearing: {:.0}°", bearing);
            println!("  Vehicle: {}", vehicle_id);

            if speed_kmh > 1.0 {
                println!("  Status: {}", "MOVING".green().bold());
            } else {
                println!("  Status: {}", "STOPPED".yellow().bold());
            }

            if !follow {
                return Ok(());
            }
            println!();
        } else if found {
            let now = chrono::Local::now().format("%H:%M:%S");
            println!("[{}] Trip not in feed", now.to_string().dimmed());
        } else {
            let now = chrono::Local::now().format("%H:%M:%S");
            print!("\r[{}] polling...   \x1b[K", now.to_string().dimmed());
        }

        tokio::time::sleep(Duration::from_secs(interval)).await;
    }
}

/// One position, in the shape both data sources provide.
struct Position {
    latitude: f64,
    longitude: f64,
    speed: f32,
    bearing: f32,
    vehicle_id: Option<String>,
}

/// Latest position for a trip, or None if it is not in the feed yet.
async fn fetch_position(
    http: &Client,
    source: &Source,
    trip_id: &str,
) -> Result<Option<Position>, Box<dyn std::error::Error>> {
    match source {
        Source::Direct(cfg) => {
            let positions = gtfs_rt::fetch_vehicle_positions(http, &cfg.api_key_gtfs).await?;
            Ok(positions
                .into_iter()
                .find(|p| p.trip_id.as_deref() == Some(trip_id))
                .map(|p| Position {
                    latitude: p.latitude,
                    longitude: p.longitude,
                    speed: p.speed,
                    bearing: p.bearing,
                    vehicle_id: p.vehicle_id,
                }))
        }
        Source::Proxy(base) => {
            let url = format!("{base}/api/v1/trips/{trip_id}/position");
            let resp = http.get(&url).send().await?;
            if resp.status() == reqwest::StatusCode::NOT_FOUND {
                return Ok(None);
            }
            let pos: gtfs_rt::VehiclePosition = parse_proxy(resp).await?;
            Ok(Some(Position {
                latitude: pos.latitude,
                longitude: pos.longitude,
                speed: pos.speed,
                bearing: pos.bearing,
                vehicle_id: pos.vehicle_id,
            }))
        }
    }
}

/// Show current departures at a stop.
async fn departures(
    http: &Client,
    source: &Source,
    stop_id: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let items = departures_data(http, source, stop_id).await?;
    output::print_departures(stop_id, &items);
    Ok(())
}

/// Search for stops by name.
async fn search(
    http: &Client,
    source: &Source,
    query: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let items = stop_search(http, source, query).await?;
    output::print_stop_search(query, &items);
    Ok(())
}

/// Show trip details (all stops for a trip).
async fn trip_details(
    http: &Client,
    source: &Source,
    trip_id: &str,
    start_date: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let calls = trip_calls(http, source, trip_id, start_date).await?;
    output::print_trip(trip_id, start_date, &calls);
    Ok(())
}

/// Find buses from one stop to another.
async fn find_route(
    http: &Client,
    source: &Source,
    from: &str,
    to: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    // Search origin stop
    let origin = stop_search(http, source, from).await?.into_iter().next();
    if origin.is_none() {
        println!("No stops found for '{from}'.");
        return Ok(());
    }
    let origin = origin.unwrap();

    // Search destination stop to get the name for filtering
    let dest_results = stop_search(http, source, to).await?;
    if dest_results.is_empty() {
        println!("No stops found for '{to}'.");
        return Ok(());
    }
    let dest_names: Vec<String> = dest_results.iter().map(|s| s.name.clone()).collect();

    // Get departures from origin and filter by destination
    let departures = departures_data(http, source, &origin.id).await?;
    let matching: Vec<&rest::Departure> = departures
        .iter()
        .filter(|d| {
            let dest = d
                .route
                .as_ref()
                .map(|r| r.destination_name.clone())
                .unwrap_or_default();
            dest_names.iter().any(|dn| dest.contains(dn))
        })
        .collect();

    if matching.is_empty() {
        println!("No departures from '{from}' to '{to}'.");
        return Ok(());
    }

    output::print_route(&origin.name, to, &matching);
    Ok(())
}

/// Stop search data, whichever source is active.
async fn stop_search(
    http: &Client,
    source: &Source,
    query: &str,
) -> Result<Vec<rest::StopGroup>, Box<dyn std::error::Error>> {
    match source {
        Source::Direct(cfg) => Ok(rest::search_stops(http, &cfg.api_key_rest, query).await?.stop_groups),
        Source::Proxy(base) => {
            let url = format!("{base}/api/v1/stops/search?q={}", rest::urlencoding(query));
            let resp: rest::StopSearchResponse = parse_proxy(http.get(&url).send().await?).await?;
            Ok(resp.stop_groups)
        }
    }
}

/// Departures data, whichever source is active.
async fn departures_data(
    http: &Client,
    source: &Source,
    stop_id: &str,
) -> Result<Vec<rest::Departure>, Box<dyn std::error::Error>> {
    match source {
        Source::Direct(cfg) => Ok(rest::departures(http, &cfg.api_key_rest, stop_id).await?.departures),
        Source::Proxy(base) => {
            let url = format!("{base}/api/v1/stops/{stop_id}/departures");
            let resp: rest::DepartureResponse = parse_proxy(http.get(&url).send().await?).await?;
            Ok(resp.departures)
        }
    }
}

/// Trip detail calls, whichever source is active.
async fn trip_calls(
    http: &Client,
    source: &Source,
    trip_id: &str,
    start_date: &str,
) -> Result<Vec<rest::TripCall>, Box<dyn std::error::Error>> {
    match source {
        Source::Direct(cfg) => Ok(rest::trip_details(http, &cfg.api_key_rest, trip_id, start_date).await?.calls),
        Source::Proxy(base) => {
            let url = format!("{base}/api/v1/trips/{trip_id}?date={start_date}");
            let resp: rest::TripResponse = parse_proxy(http.get(&url).send().await?).await?;
            Ok(resp.calls)
        }
    }
}

/// Parse a successful skt-api response, or turn the error body into a message.
async fn parse_proxy<T: for<'de> serde::Deserialize<'de>>(
    resp: reqwest::Response,
) -> Result<T, Box<dyn std::error::Error>> {
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("server HTTP {}: {}", status, body).into());
    }

    Ok(resp.json().await?)
}
