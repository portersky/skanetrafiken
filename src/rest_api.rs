use colored::Colorize;
use reqwest::Client;
use serde::Deserialize;

/// Search result for a stop group.
#[derive(Debug, Deserialize)]
struct StopGroup {
    id: String,
    name: String,
    #[serde(default)]
    latitude: Option<f64>,
    #[serde(default)]
    longitude: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct StopSearchResponse {
    #[serde(rename = "stop_groups")]
    stop_groups: Vec<StopGroup>,
}

/// Departure entry.
#[derive(Debug, Deserialize)]
struct Departure {
    #[serde(rename = "scheduled")]
    departure_time: String,
    #[serde(rename = "realtime", default)]
    real_time_departure: Option<String>,
    #[serde(default)]
    delay: Option<i64>,
    #[serde(default)]
    route: Option<RouteInfo>,
    #[serde(default)]
    trip: Option<TripInfo>,
}

#[derive(Debug, Deserialize)]
struct RouteInfo {
    #[serde(rename = "designation")]
    line_name: String,
    #[serde(rename = "direction")]
    destination_name: String,
}

#[derive(Debug, Deserialize)]
struct TripInfo {
    #[serde(rename = "trip_id")]
    id: String,
}

#[derive(Debug, Deserialize)]
struct DepartureResponse {
    #[serde(default)]
    departures: Vec<Departure>,
}

/// Trip detail call entry.
#[derive(Debug, Deserialize)]
struct TripCall {
    #[serde(default)]
    stop: Option<TripStopInfo>,
    #[serde(rename = "scheduledDeparture", default)]
    scheduled_departure: Option<String>,
    #[serde(rename = "realtimeDeparture", default)]
    realtime_departure: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TripStopInfo {
    id: String,
    name: String,
}

#[derive(Debug, Deserialize)]
struct TripResponse {
    #[serde(default)]
    calls: Vec<TripCall>,
}

/// Search for stops by name.
pub async fn search_stops(
    api_key: &str,
    query: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let url = format!(
        "https://realtime-api.trafiklab.se/v1/stops/name/{}?key={}",
        urlencoding(query),
        api_key
    );

    let client = Client::new();
    let resp: StopSearchResponse = client.get(&url).send().await?.json().await?;

    if resp.stop_groups.is_empty() {
        println!("No stops found for '{}'.", query);
        return Ok(());
    }

    println!("\nStops matching '{}':\n", query);
    println!(
        "{:<10} {:<40} {:>10} {:>10}",
        "ID".bold(), "Name".bold(), "Lat".bold(), "Lon".bold()
    );
    println!("{}", "─".repeat(80));

    for stop in &resp.stop_groups {
        println!(
            "{:<10} {:<40} {:>10} {:>10}",
            stop.id,
            stop.name,
            stop.latitude.map_or("N/A".to_string(), |v| format!("{:.4}", v)),
            stop.longitude.map_or("N/A".to_string(), |v| format!("{:.4}", v)),
        );
    }

    Ok(())
}

/// Show current departures at a stop.
pub async fn departures(
    api_key: &str,
    stop_id: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let url = format!(
        "https://realtime-api.trafiklab.se/v1/departures/{}?key={}",
        stop_id, api_key
    );

    let client = Client::new();
    let resp: DepartureResponse = client.get(&url).send().await?.json().await?;

    if resp.departures.is_empty() {
        println!("No departures for stop {}.", stop_id);
        return Ok(());
    }

    println!("\nDepartures from stop {}:\n", stop_id);
    println!(
        "{:<8} {:<20} {:<15} {:<12} {:<8}",
        "Line".bold(),
        "Destination".bold(),
        "Scheduled".bold(),
        "Real-time".bold(),
        "Delay".bold(),
    );
    println!("{}", "─".repeat(70));

    for d in &resp.departures {
        let route = d.route.as_ref();
        let line = route.map_or("-".to_string(), |r| r.line_name.clone());
        let dest = route.map_or("-".to_string(), |r| r.destination_name.clone());
        let delay = match d.delay {
            Some(0) => "on time".to_string(),
            Some(d) if d > 0 => format!("+{}s", d).red().to_string(),
            Some(d) => format!("{}s", d).green().to_string(),
            None => "-".to_string(),
        };
        let rt = d
            .real_time_departure
            .clone()
            .unwrap_or_else(|| "N/A".to_string());

        println!(
            "{:<8} {:<20} {:<15} {:<12} {:<8}",
            line, dest, d.departure_time, rt, delay
        );
    }

    Ok(())
}

/// Show trip details (all stops for a trip).
pub async fn trip_details(
    api_key: &str,
    trip_id: &str,
    start_date: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let url = format!(
        "https://realtime-api.trafiklab.se/v1/trips/{}/{}/?key={}",
        trip_id, start_date, api_key
    );

    let client = Client::new();
    let resp: TripResponse = client.get(&url).send().await?.json().await?;

    if resp.calls.is_empty() {
        println!("No stops found for trip {}.", trip_id);
        return Ok(());
    }

    println!("\nTrip {} on {}:\n", trip_id, start_date);
    println!(
        "{:<10} {:<30} {:<20} {:<20}",
        "Stop ID".bold(),
        "Name".bold(),
        "Scheduled".bold(),
        "Real-time".bold(),
    );
    println!("{}", "─".repeat(85));

    for call in &resp.calls {
        let stop = call.stop.as_ref();
        let stop_id = stop.map_or("-".to_string(), |s| s.id.clone());
        let stop_name = stop.map_or("-".to_string(), |s| s.name.clone());
        let sched = call.scheduled_departure.clone().unwrap_or_default();
        let rt = call.realtime_departure.clone().unwrap_or_default();
        println!(
            "{:<10} {:<30} {:<20} {:<20}",
            stop_id, stop_name, sched, rt
        );
    }

    Ok(())
}

/// Find buses from one stop to another.
pub async fn find_route(
    api_key: &str,
    from: &str,
    to: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    // Search origin stop
    let origin = search_for_stop(api_key, from).await?;
    if origin.is_none() {
        println!("No stops found for '{}'.", from);
        return Ok(());
    }
    let origin = origin.unwrap();

    // Search destination stop to get the name for filtering
    let dest_results = search_stops_raw(api_key, to).await?;
    if dest_results.is_empty() {
        println!("No stops found for '{}'.", to);
        return Ok(());
    }
    let dest_names: Vec<String> = dest_results.iter().map(|s| s.name.clone()).collect();

    // Get departures from origin
    let departures = get_departures(api_key, &origin.id).await?;

    // Filter by destination
    let matching: Vec<&Departure> = departures
        .iter()
        .filter(|d| {
            let dest = d.route.as_ref().map(|r| r.destination_name.clone()).unwrap_or_default();
            dest_names.iter().any(|dn| dest.contains(dn))
        })
        .collect();

    if matching.is_empty() {
        println!("No departures from '{}' to '{}'.", from, to);
        return Ok(());
    }

    println!(
        "\nBuses from {} → {}:\n",
        origin.name.cyan(),
        to.cyan()
    );
    println!(
        "{:<8} {:<15} {:<12} {:<12} {:<8} {:<20}",
        "Line".bold(),
        "Destination".bold(),
        "Scheduled".bold(),
        "Real-time".bold(),
        "Delay".bold(),
        "Trip ID".bold(),
    );
    println!("{}", "─".repeat(85));

    for d in &matching {
        let route = d.route.as_ref();
        let line = route.map_or("-".to_string(), |r| r.line_name.clone());
        let dest = route.map_or("-".to_string(), |r| r.destination_name.clone());
        let delay = match d.delay {
            Some(0) => "on time".to_string(),
            Some(d) if d > 0 => format!("+{}s", d).red().to_string(),
            Some(d) => format!("{}s", d).green().to_string(),
            None => "-".to_string(),
        };
        let rt = d
            .real_time_departure
            .clone()
            .unwrap_or_else(|| "N/A".to_string());
        let trip_id = d
            .trip
            .as_ref()
            .map_or("N/A".to_string(), |t| t.id.clone());

        println!(
            "{:8} {:15} {:12} {:12} {:8} {:20}",
            line,
            dest,
            d.departure_time,
            rt,
            delay,
            trip_id,
        );
    }

    Ok(())
}

/// Search for a stop and return the best match.
async fn search_for_stop(
    api_key: &str,
    query: &str,
) -> Result<Option<StopGroup>, Box<dyn std::error::Error>> {
    let results = search_stops_raw(api_key, query).await?;
    Ok(results.into_iter().next())
}

/// Search for stops and return raw results.
async fn search_stops_raw(
    api_key: &str,
    query: &str,
) -> Result<Vec<StopGroup>, Box<dyn std::error::Error>> {
    let url = format!(
        "https://realtime-api.trafiklab.se/v1/stops/name/{}?key={}",
        urlencoding(query),
        api_key
    );

    let client = Client::new();
    let resp: StopSearchResponse = client.get(&url).send().await?.json().await?;
    Ok(resp.stop_groups)
}

/// Get departures for a stop.
async fn get_departures(
    api_key: &str,
    stop_id: &str,
) -> Result<Vec<Departure>, Box<dyn std::error::Error>> {
    let url = format!(
        "https://realtime-api.trafiklab.se/v1/departures/{}?key={}",
        stop_id, api_key
    );

    let client = Client::new();
    let resp: DepartureResponse = client.get(&url).send().await?.json().await?;
    Ok(resp.departures)
}

/// Trip watch data for the watch command.
pub struct TripWatch {
    pub route_designation: String,
    pub route_direction: String,
    pub is_realtime: bool,
    pub departure_delay: Option<i64>,
    pub realtime_departure: Option<String>,
    pub scheduled_departure: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TripWatchResponse {
    #[serde(default)]
    route: Option<RouteWatchInfo>,
    #[serde(default)]
    calls: Vec<TripWatchCall>,
}

#[derive(Debug, Deserialize)]
struct RouteWatchInfo {
    #[serde(rename = "designation")]
    line_name: String,
    #[serde(rename = "direction")]
    destination_name: String,
}

#[derive(Debug, Deserialize)]
struct TripWatchCall {
    #[serde(rename = "is_realtime")]
    is_realtime: bool,
    #[serde(rename = "departureDelay", default)]
    departure_delay: Option<i64>,
    #[serde(rename = "realtimeDeparture", default)]
    realtime_departure: Option<String>,
    #[serde(rename = "scheduledDeparture", default)]
    scheduled_departure: Option<String>,
}

/// Get trip watch data for a specific trip and date.
pub async fn get_trip(
    api_key: &str,
    trip_id: &str,
    start_date: &str,
) -> Result<Option<TripWatch>, Box<dyn std::error::Error>> {
    let url = format!(
        "https://realtime-api.trafiklab.se/v1/trips/{}/{}/?key={}",
        trip_id, start_date, api_key
    );

    let client = Client::new();
    let resp = client.get(&url).send().await?;

    if !resp.status().is_success() {
        return Ok(None);
    }

    let data: TripWatchResponse = resp.json().await?;

    // Use the first call (origin stop) for status
    if let Some(first_call) = data.calls.first() {
        let route = data.route.as_ref();
        return Ok(Some(TripWatch {
            route_designation: route
                .map(|r| r.line_name.clone())
                .unwrap_or_default(),
            route_direction: route
                .map(|r| r.destination_name.clone())
                .unwrap_or_default(),
            is_realtime: first_call.is_realtime,
            departure_delay: first_call.departure_delay,
            realtime_departure: first_call.realtime_departure.clone(),
            scheduled_departure: first_call.scheduled_departure.clone(),
        }));
    }

    Ok(None)
}

/// URL-encode a string (space → %20, non-ASCII → percent-encoded).
fn urlencoding(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                format!("{}", b as char)
            } else {
                format!("%{:02X}", b)
            }
        })
        .collect()
}
