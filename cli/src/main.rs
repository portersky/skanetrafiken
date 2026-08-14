mod config;
mod output;
mod skill;
mod types;
mod watch;

use clap::{Parser, Subcommand, ValueEnum};
use colored::Colorize;
use reqwest::Client;
use skt_core::rest_api as rest;

#[derive(Parser)]
#[command(name = "skt", version, about = "Skånetrafiken bus tracker")]
struct Cli {
    /// Base URL of the skt-api server. Falls back to the SKT_API_URL
    /// environment variable, default http://127.0.0.1:8080.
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
    /// Live board for one or more trips (state, departure, position)
    Watch {
        /// Trip IDs to watch (from `skt route` or departures); repeatable
        #[arg(required = true)]
        trip_ids: Vec<String>,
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

    /// Show all stops and schedule for a trip. Also stores the schedule on
    /// the server so `watch` can arm/late-detect this trip.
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

    /// List the server's API keys with 30-day usage vs budget
    Keys,

    /// Add an API key to the server's pool
    AddKey {
        /// Which product this key covers
        provider: Provider,

        /// Key value from trafiklab.se
        key_value: String,

        /// Optional human-readable label
        #[arg(long)]
        label: Option<String>,

        /// Rolling 30-day request budget for this key
        #[arg(short = 'b', long)]
        budget: Option<u64>,
    },

    /// Remove an API key from the server's pool by id (see `skt keys`)
    RmKey {
        /// Key ID as listed by `skt keys`
        id: i64,
    },
}

/// Trafiklab product a key can cover.
#[derive(Clone, Copy, ValueEnum)]
enum Provider {
    Gtfs,
    Rest,
}

impl Provider {
    fn as_str(&self) -> &'static str {
        match self {
            Provider::Gtfs => "gtfs",
            Provider::Rest => "rest",
        }
    }
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();

    if cli.skills {
        skill::print_skill();
        return;
    }

    let base = config::base_url(cli.url.as_deref());

    let command = match cli.command {
        Some(command) => command,
        None => {
            Cli::parse_from(["skt", "--help"]);
            unreachable!()
        }
    };

    let http = Client::new();

    let result = match &command {
        Commands::Watch { trip_ids } => watch::run(&http, &base, trip_ids).await,
        Commands::Departures { stop_id } => departures(&http, &base, stop_id).await,
        Commands::Search { query } => search(&http, &base, query).await,
        Commands::Trip { trip_id, start_date } => {
            trip_details(&http, &base, trip_id, start_date).await
        }
        Commands::Route { from, to } => find_route(&http, &base, from, to).await,
        Commands::Keys => list_keys(&http, &base).await,
        Commands::AddKey { provider, key_value, label, budget } => {
            add_key(
                &http,
                &base,
                *provider,
                key_value.clone(),
                label.as_deref(),
                *budget,
            )
            .await
        }
        Commands::RmKey { id } => rm_key(&http, &base, *id).await,
    };

    if let Err(err) = result {
        eprintln!("{}", format!("error: {err}").red());
        std::process::exit(1);
    }
}

/// Show current departures at a stop.
async fn departures(
    http: &Client,
    base: &str,
    stop_id: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let items = departures_data(http, base, stop_id).await?;
    output::print_departures(stop_id, &items);
    Ok(())
}

/// Search for stops by name.
async fn search(
    http: &Client,
    base: &str,
    query: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let items = stop_search(http, base, query).await?;
    output::print_stop_search(query, &items);
    Ok(())
}

/// Show trip details (all stops for a trip); storing happens server-side.
async fn trip_details(
    http: &Client,
    base: &str,
    trip_id: &str,
    start_date: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let calls = trip_calls(http, base, trip_id, start_date).await?;
    output::print_trip(trip_id, start_date, &calls);
    Ok(())
}

/// Find buses from one stop to another.
async fn find_route(
    http: &Client,
    base: &str,
    from: &str,
    to: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    // Search origin stop
    let origin = stop_search(http, base, from).await?.into_iter().next();
    if origin.is_none() {
        println!("No stops found for '{from}'.");
        return Ok(());
    }
    let origin = origin.unwrap();

    // Search destination stop to get the name for filtering
    let dest_results = stop_search(http, base, to).await?;
    if dest_results.is_empty() {
        println!("No stops found for '{to}'.");
        return Ok(());
    }
    let dest_names: Vec<String> = dest_results.iter().map(|s| s.name.clone()).collect();

    // Get departures from origin and filter by destination
    let departures = departures_data(http, base, &origin.id).await?;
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

/// List the server's API keys with usage vs budget.
async fn list_keys(http: &Client, base: &str) -> Result<(), Box<dyn std::error::Error>> {
    let url = format!("{base}/api/v1/keys");
    let keys = fetch_json::<Vec<types::KeyInfo>>(send_with_hint(http.get(&url), base).await?)
        .await?;
    output::print_keys(&keys);
    Ok(())
}

/// Add a key to the server pool.
async fn add_key(
    http: &Client,
    base: &str,
    provider: Provider,
    key_value: String,
    label: Option<&str>,
    budget: Option<u64>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut body = serde_json::json!({ "provider": provider.as_str(), "key": key_value });
    if let Some(label) = label.filter(|s| !s.trim().is_empty()) {
        body["label"] = serde_json::json!(label);
    }
    if let Some(budget) = budget {
        body["limit_30d"] = serde_json::json!(i64::try_from(budget)?);
    }

    let url = format!("{base}/api/v1/keys");
    let resp = send_with_hint(http.post(&url).json(&body), base).await?;
    if !resp.status().is_success() {
        return server_error(resp).await;
    }

    #[derive(serde::Deserialize)]
    struct Created {
        id: i64,
    }
    let created: Created = resp.json().await?;
    let label_part = label.map(|l| format!(" \"{l}\"")).unwrap_or_default();
    println!(
        "Added key #{} for {}{}",
        created.id,
        provider.as_str(),
        label_part
    );
    Ok(())
}

/// Remove a key from the server pool.
async fn rm_key(http: &Client, base: &str, id: i64) -> Result<(), Box<dyn std::error::Error>> {
    let url = format!("{base}/api/v1/keys/{id}");
    let resp = send_with_hint(http.delete(&url), base).await?;

    if resp.status() == reqwest::StatusCode::NO_CONTENT {
        println!("Removed key #{id}.");
        return Ok(());
    }
    server_error(resp).await
}

/// Turn a non-success response into an error carrying its body.
async fn server_error(resp: reqwest::Response) -> Result<(), Box<dyn std::error::Error>> {
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    Err(format!("server HTTP {}: {}", status, body).into())
}

/// Send a request, turning "no HTTP response at all" into a hint that the
/// local server is probably not running.
async fn send_with_hint(
    req: reqwest::RequestBuilder,
    base: &str,
) -> Result<reqwest::Response, Box<dyn std::error::Error>> {
    match req.send().await {
        Ok(resp) => Ok(resp),
        Err(err) => Err(format!("cannot reach skt-api at {base} (is the server running?)\n{err}").into()),
    }
}

/// Stop search data from the server.
async fn stop_search(
    http: &Client,
    base: &str,
    query: &str,
) -> Result<Vec<rest::StopGroup>, Box<dyn std::error::Error>> {
    let url = format!("{base}/api/v1/stops/search?q={}", rest::urlencoding(query));
    fetch_json::<rest::StopSearchResponse>(send_with_hint(http.get(&url), base).await?)
        .await
        .map(|r| r.stop_groups)
}

/// Departures data from the server.
async fn departures_data(
    http: &Client,
    base: &str,
    stop_id: &str,
) -> Result<Vec<rest::Departure>, Box<dyn std::error::Error>> {
    let url = format!("{base}/api/v1/stops/{stop_id}/departures");
    fetch_json::<rest::DepartureResponse>(send_with_hint(http.get(&url), base).await?)
        .await
        .map(|r| r.departures)
}

/// Trip detail calls from the server.
async fn trip_calls(
    http: &Client,
    base: &str,
    trip_id: &str,
    start_date: &str,
) -> Result<Vec<rest::TripCall>, Box<dyn std::error::Error>> {
    let url = format!("{base}/api/v1/trips/{trip_id}?date={start_date}");
    fetch_json::<rest::TripResponse>(send_with_hint(http.get(&url), base).await?)
        .await
        .map(|r| r.calls)
}

/// Parse a successful skt-api response, or turn the error body into a message.
async fn fetch_json<T: for<'de> serde::Deserialize<'de>>(
    resp: reqwest::Response,
) -> Result<T, Box<dyn std::error::Error>> {
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("server HTTP {}: {}", status, body).into());
    }

    Ok(resp.json().await?)
}
