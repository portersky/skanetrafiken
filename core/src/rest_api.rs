use reqwest::Client;
use serde::{Deserialize, Serialize};

/// Stop group from Trafiklab stop search.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StopGroup {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub latitude: Option<f64>,
    #[serde(default)]
    pub longitude: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StopSearchResponse {
    #[serde(rename = "stop_groups", default)]
    pub stop_groups: Vec<StopGroup>,
}

/// Departure entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Departure {
    #[serde(rename = "scheduled")]
    pub departure_time: String,
    #[serde(rename = "realtime", default)]
    pub real_time_departure: Option<String>,
    #[serde(default)]
    pub delay: Option<i64>,
    #[serde(default)]
    pub route: Option<RouteInfo>,
    #[serde(default)]
    pub trip: Option<TripInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteInfo {
    #[serde(rename = "designation")]
    pub line_name: String,
    #[serde(rename = "direction")]
    pub destination_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TripInfo {
    #[serde(rename = "trip_id")]
    pub id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DepartureResponse {
    #[serde(default)]
    pub departures: Vec<Departure>,
}

/// Trip detail call entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TripCall {
    #[serde(default)]
    pub stop: Option<TripStopInfo>,
    #[serde(rename = "scheduledDeparture", default)]
    pub scheduled_departure: Option<String>,
    #[serde(rename = "realtimeDeparture", default)]
    pub realtime_departure: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TripStopInfo {
    pub id: String,
    pub name: String,
}

/// Route summary from the trip details response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TripRoute {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub designation: Option<String>,
    #[serde(rename = "transport_mode", default)]
    pub transport_mode: Option<String>,
    #[serde(default)]
    pub direction: Option<String>,
}

/// Trip metadata from the trip details response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TripMeta {
    #[serde(rename = "trip_id", default)]
    pub trip_id: Option<String>,
    #[serde(rename = "start_date", default)]
    pub start_date: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TripResponse {
    #[serde(default)]
    pub route: Option<TripRoute>,
    #[serde(default)]
    pub trip: Option<TripMeta>,
    #[serde(default)]
    pub calls: Vec<TripCall>,
}

const REST_BASE: &str = "https://realtime-api.trafiklab.se/v1";

/// Search for stops by name.
pub async fn search_stops(
    client: &Client,
    api_key: &str,
    query: &str,
) -> Result<StopSearchResponse, Box<dyn std::error::Error>> {
    let url = format!(
        "{REST_BASE}/stops/name/{}?key={}",
        urlencoding(query),
        api_key
    );
    get_json(client, &url).await
}

/// Get current departures at a stop.
pub async fn departures(
    client: &Client,
    api_key: &str,
    stop_id: &str,
) -> Result<DepartureResponse, Box<dyn std::error::Error>> {
    let url = format!("{REST_BASE}/departures/{stop_id}?key={api_key}");
    get_json(client, &url).await
}

/// Get trip details (all stops for a trip on a date).
pub async fn trip_details(
    client: &Client,
    api_key: &str,
    trip_id: &str,
    start_date: &str,
) -> Result<TripResponse, Box<dyn std::error::Error>> {
    let url = format!("{REST_BASE}/trips/{trip_id}/{start_date}/?key={api_key}");
    get_json(client, &url).await
}

/// GET a Trafiklab endpoint and parse the JSON body.
async fn get_json<T: for<'de> serde::Deserialize<'de>>(
    client: &Client,
    url: &str,
) -> Result<T, Box<dyn std::error::Error>> {
    let resp = client.get(url).send().await?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await?;
        return Err(format!("HTTP {}: {}", status, body).into());
    }

    Ok(resp.json().await?)
}

/// URL-encode a string (space to %20, non-ASCII to percent-encoded).
pub fn urlencoding(s: &str) -> String {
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
