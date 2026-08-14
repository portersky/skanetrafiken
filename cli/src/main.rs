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
#[command(
    name = "skt",
    version,
    about = "Track Skånetrafiken buses and departures from the terminal",
    long_about = "A thin client for a local skt-api server. Every command shows one\n\
                  piece of the picture: search for stops, read a departure board, find\n\
                  routes between places, or watch a bus until its GPS goes active.",
    after_help = "EXAMPLES:\n  \
                  skt search \"Centralstation\"\n  \
                  skt departures 740020101\n  \
                  skt route -f \"Lund\" -t \"Malmö C\"\n  \
                  skt trip 121120000307556479\n  \
                  skt watch 121120000307556479\n\n\
                  Run `skt <command> --help` for details on any command.",
    arg_required_else_help = true
)]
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
    #[command(after_help = "EXAMPLE:\n  \
                           skt watch 121120000307556479\n\n\
                           Each trip is registered with the server; watching is
                           opt-in and persists across restarts. Stop it later
                           with `skt unwatch`. If no schedule is stored yet,
                           today's trip details are loaded automatically so the
                           board can arm and detect late buses.")]
    Watch {
        /// Trip IDs to watch (from `skt route` or departures); repeatable
        #[arg(required = true)]
        trip_ids: Vec<String>,
    },

    /// Stop watching trips; the server stops tracking them
    #[command(after_help = "EXAMPLE:\n  \
                           skt unwatch 121120000307556479")]
    Unwatch {
        /// Trip IDs to stop watching; repeatable
        #[arg(required = true)]
        trip_ids: Vec<String>,
    },

    /// Show departures from a stop
    #[command(after_help = "EXAMPLE:\n  \
                           skt departures 740020101\n\n\
                           Use `skt search` to find a stop ID.")]
    Departures {
        /// Stop ID (from `skt search`)
        stop_id: String,
    },

    /// Search for stops by name
    #[command(after_help = "EXAMPLE:\n  \
                           skt search \"Centralstation\"")]
    Search {
        /// Name or part of a name to search for
        query: String,
    },

    /// Show all stops and schedule for a trip
    #[command(after_help = "EXAMPLE:\n  \
                           skt trip 121120000307556479\n\n\
                           Fetches today's schedule unless a date is given. Storing the\n\
                           schedule lets `watch` detect late buses.")]
    Trip {
        /// Trip ID (from `skt route` or departures)
        trip_id: String,

        /// Start date in YYYY-MM-DD (defaults to today)
        start_date: Option<String>,
    },

    /// Find buses from one stop to another
    #[command(after_help = "EXAMPLE:\n  \
                           skt route -f \"Lund\" -t \"Malmö C\"\n\n\
                           Use a returned trip ID with `skt watch` to monitor that bus.")]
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
    #[command(after_help = "EXAMPLE:\n  \
                           skt add-key rest abc123 --label home\n  \
                           skt add-key gtfs abc123 --budget 100000\n  \
                           skt add-key rest abc123 -m 60")]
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

        /// Max requests per minute (upstream rate limit guard)
        #[arg(short = 'm', long)]
        per_minute: Option<u64>,
    },

    /// Update label or budgets of an existing key (see `skt keys` for ids).
    /// Pass 0 to a budget flag to remove that limit.
    #[command(after_help = "EXAMPLE:\n  \
                           skt set-key 2 --per-minute 60\n  \
                           skt set-key 1 -b 500000 --label home\n  \
                           skt set-key 3 -m 0")]
    SetKey {
        /// Key ID as listed by `skt keys`
        id: i64,

        /// New label (omit to keep the current one)
        #[arg(long)]
        label: Option<String>,

        /// Rolling 30-day request budget; 0 removes the limit
        #[arg(short = 'b', long)]
        budget: Option<u64>,

        /// Max requests per minute; 0 removes the limit
        #[arg(short = 'm', long)]
        per_minute: Option<u64>,
    },

    /// Remove an API key from the server's pool by id (see `skt keys`)
    #[command(after_help = "EXAMPLE:\n  \
                           skt rm-key 1")]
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
        Commands::Unwatch { trip_ids } => unwatch(&http, &base, &trip_ids).await,
        Commands::Departures { stop_id } => departures(&http, &base, stop_id).await,
        Commands::Search { query } => search(&http, &base, query).await,
        Commands::Trip {
            trip_id,
            start_date,
        } => {
            let date = start_date.clone().unwrap_or_else(today);
            trip_details(&http, &base, trip_id, &date).await
        }
        Commands::Route { from, to } => find_route(&http, &base, from, to).await,
        Commands::Keys => list_keys(&http, &base).await,
        Commands::AddKey {
            provider,
            key_value,
            label,
            budget,
            per_minute,
        } => {
            add_key(
                &http,
                &base,
                *provider,
                key_value.clone(),
                label.as_deref(),
                budget.clone().filter(|v| *v > 0),
                per_minute.clone().filter(|v| *v > 0),
            )
            .await
        }
        Commands::SetKey {
            id,
            label,
            budget,
            per_minute,
        } => set_key(&http, &base, *id, label.as_deref(), *budget, *per_minute).await,
        Commands::RmKey { id } => rm_key(&http, &base, *id).await,
    };

    if let Err(err) = result {
        eprintln!("{}", format!("error: {err}").red());
        std::process::exit(1);
    }
}

/// Local date in YYYY-MM-DD (used as the default trip start date).
fn today() -> String {
    chrono::Local::now().date_naive().to_string()
}

/// Stop watching trips: the server stops tracking them and reverts the feed
/// poll to idle cadence when nothing else is armed or late.
async fn unwatch(
    http: &Client,
    base: &str,
    trip_ids: &[String],
) -> Result<(), Box<dyn std::error::Error>> {
    for id in trip_ids {
        let url = format!("{base}/api/v1/trips/{id}/watch?date={}", today());
        let resp = send_with_hint(http.delete(&url), base).await?;
        if !resp.status().is_success() {
            return server_error(resp).await;
        }
        println!("unwatched {id}");
    }
    Ok(())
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
async fn search(http: &Client, base: &str, query: &str) -> Result<(), Box<dyn std::error::Error>> {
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
    // Resolve the origin to the first matching stop.
    let origin = match stop_search(http, base, from).await?.into_iter().next() {
        Some(stop) => stop,
        None => {
            println!("No stops found for '{from}'.");
            return Ok(());
        }
    };

    // Resolve the destination to a list of stop names for filtering.
    let dest_names: Vec<String> = stop_search(http, base, to)
        .await?
        .into_iter()
        .map(|s| s.name)
        .collect();
    if dest_names.is_empty() {
        println!("No stops found for '{to}'.");
        return Ok(());
    }

    // The Trafiklab API has no journey planner, so `route` matches
    // departures from the origin whose destination text points at the
    // requested place.
    let departures = departures_data(http, base, &origin.id).await?;
    let matching: Vec<&rest::Departure> = departures
        .iter()
        .filter(|d| {
            let dest = d
                .route
                .as_ref()
                .map(|r| r.destination_name.as_str())
                .unwrap_or_default();
            direction_matches(dest, to, &dest_names)
        })
        .collect();

    if matching.is_empty() {
        println!(
            "No departures from '{}' to '{to}' were found.\nRun `skt departures {}` to see what leaves from this stop.",
            origin.name, origin.id
        );
        return Ok(());
    }

    output::print_route(&origin.name, to, &matching);
    Ok(())
}

/// Heuristic destination match for `route`: the direction text must contain
/// the query, one of the destination stop names, or any "significant" query
/// word (three characters or more). Case-insensitive.
fn direction_matches(direction: &str, query: &str, dest_names: &[String]) -> bool {
    let dir = direction.to_lowercase();
    let q = query.trim().to_lowercase();

    if !q.is_empty() && dir.contains(&q) {
        return true;
    }
    if dest_names.iter().any(|n| dir.contains(&n.to_lowercase())) {
        return true;
    }
    q.split_whitespace()
        .filter(|w| w.chars().count() >= 3)
        .any(|w| dir.contains(w))
}

/// List the server's API keys with usage vs budget.
async fn list_keys(http: &Client, base: &str) -> Result<(), Box<dyn std::error::Error>> {
    let url = format!("{base}/api/v1/keys");
    let keys =
        fetch_json::<Vec<types::KeyInfo>>(send_with_hint(http.get(&url), base).await?).await?;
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
    per_minute: Option<u64>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut body = serde_json::json!({ "provider": provider.as_str(), "key": key_value });
    if let Some(label) = label.filter(|s| !s.trim().is_empty()) {
        body["label"] = serde_json::json!(label);
    }
    if let Some(budget) = budget {
        body["limit_30d"] = serde_json::json!(i64::try_from(budget)?);
    }
    if let Some(per_minute) = per_minute {
        body["limit_per_min"] = serde_json::json!(i64::try_from(per_minute)?);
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

/// Update label and/or budgets of an existing key. Budget flags take 0 to
/// remove that limit (the server stores JSON null).
async fn set_key(
    http: &Client,
    base: &str,
    id: i64,
    label: Option<&str>,
    budget: Option<u64>,
    per_minute: Option<u64>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut body = serde_json::json!({});
    let mut changed = false;
    if let Some(label) = label.filter(|s| !s.trim().is_empty()) {
        body["label"] = serde_json::json!(label);
        changed = true;
    }
    match budget {
        None => {}
        _ => {
            let limit_30d = if budget == Some(0) {
                serde_json::Value::Null
            } else {
                serde_json::json!(i64::try_from(budget.expect("checked"))?)
            };
            body["limit_30d"] = limit_30d;
            changed = true;
        }
    }
    match per_minute {
        None => {}
        _ => {
            let limit_per_min = if per_minute == Some(0) {
                serde_json::Value::Null
            } else {
                serde_json::json!(i64::try_from(per_minute.expect("checked"))?)
            };
            body["limit_per_min"] = limit_per_min;
            changed = true;
        }
    }

    if !changed {
        return Err(
            "nothing to update: pass --label, -b/--budget or -m/--per-minute (0 removes)"
                .into(),
        );
    }

    let url = format!("{base}/api/v1/keys/{id}");
    let resp = send_with_hint(http.patch(&url).json(&body), base).await?;
    if resp.status() == reqwest::StatusCode::NO_CONTENT {
        println!("Updated key #{id}.");
        return Ok(());
    }
    server_error(resp).await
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
        Err(err) => {
            Err(format!("cannot reach skt-api at {base} (is the server running?)\n{err}").into())
        }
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
