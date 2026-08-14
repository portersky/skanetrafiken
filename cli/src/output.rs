use colored::Colorize;
use skt_core::rest_api::{Departure, StopGroup, TripCall};

use crate::types::KeyInfo;

/// Stop search results.
pub fn print_stop_search(query: &str, stops: &[StopGroup]) {
    if stops.is_empty() {
        println!("No stops found for '{query}'.");
        return;
    }

    println!("\nStops matching '{query}':\n");
    println!(
        "{:<10} {:<40} {:>10} {:>10}",
        "ID".bold(),
        "Name".bold(),
        "Lat".bold(),
        "Lon".bold()
    );
    println!("{}", "─".repeat(80));

    for stop in stops {
        println!(
            "{:<10} {:<40} {:>10} {:>10}",
            stop.id,
            stop.name,
            stop.latitude.map_or("N/A".to_string(), |v| format!("{:.4}", v)),
            stop.longitude.map_or("N/A".to_string(), |v| format!("{:.4}", v)),
        );
    }
}

/// Current departures at a stop.
pub fn print_departures(stop_id: &str, items: &[Departure]) {
    if items.is_empty() {
        println!("No departures for stop {stop_id}.");
        return;
    }

    println!("\nDepartures from stop {stop_id}:\n");
    println!(
        "{:<8} {:<20} {:<15} {:<12} {:<8}",
        "Line".bold(),
        "Destination".bold(),
        "Scheduled".bold(),
        "Real-time".bold(),
        "Delay".bold()
    );
    println!("{}", "─".repeat(70));

    for d in items {
        let route = d.route.as_ref();
        let line = route.map_or("-".to_string(), |r| r.line_name.clone());
        let dest = route.map_or("-".to_string(), |r| r.destination_name.clone());
        let rt = d.real_time_departure.clone().unwrap_or_else(|| "N/A".to_string());

        println!(
            "{:<8} {:<20} {:<15} {:<12} {:<8}",
            line, dest, d.departure_time, rt, delay_str(d.delay)
        );
    }
}

/// All stops and schedule for a trip.
pub fn print_trip(trip_id: &str, start_date: &str, calls: &[TripCall]) {
    if calls.is_empty() {
        println!("No stops found for trip {trip_id}.");
        return;
    }

    println!("\nTrip {trip_id} on {start_date}:\n");
    println!(
        "{:<10} {:<30} {:<20} {:<20}",
        "Stop ID".bold(),
        "Name".bold(),
        "Scheduled".bold(),
        "Real-time".bold()
    );
    println!("{}", "─".repeat(85));

    for call in calls {
        let stop = call.stop.as_ref();
        let stop_id = stop.map_or("-".to_string(), |s| s.id.clone());
        let stop_name = stop.map_or("-".to_string(), |s| s.name.clone());
        let sched = call.scheduled_departure.clone().unwrap_or_default();
        let rt = call.realtime_departure.clone().unwrap_or_default();

        println!("{:<10} {:<30} {:<20} {:<20}", stop_id, stop_name, sched, rt);
    }
}

/// Departures filtered by destination (route finder).
pub fn print_route(origin_name: &str, dest_query: &str, items: &[&Departure]) {
    println!("\nBuses from {} → {dest_query}:\n", origin_name.cyan());
    println!(
        "{:<8} {:<15} {:<12} {:<12} {:<8} {:<20}",
        "Line".bold(),
        "Destination".bold(),
        "Scheduled".bold(),
        "Real-time".bold(),
        "Delay".bold(),
        "Trip ID".bold()
    );
    println!("{}", "─".repeat(85));

    for d in items {
        let route = d.route.as_ref();
        let line = route.map_or("-".to_string(), |r| r.line_name.clone());
        let dest = route.map_or("-".to_string(), |r| r.destination_name.clone());
        let rt = d.real_time_departure.clone().unwrap_or_else(|| "N/A".to_string());
        let trip_id = d.trip.as_ref().map_or("N/A".to_string(), |t| t.id.clone());

        println!(
            "{:8} {:15} {:12} {:12} {} {:20}",
            line, dest, d.departure_time, rt, delay_str(d.delay), trip_id
        );
    }
}

/// The server's API key pool: masked values, rolling 30-day usage vs
/// budget, and which key is in use right now.
pub fn print_keys(keys: &[KeyInfo]) {
    if keys.is_empty() {
        println!("No API keys configured. Add one with `skt add-key <gtfs|rest> <value>`.");
        return;
    }

    println!("\nAPI keys (rolling 30-day usage):\n");
    println!(
        "{:<4} {:<9} {:<12} {:<12} {:>8} {:>8} {:>9}  {}",
        "ID".bold(),
        "Provider".bold(),
        "Label".bold(),
        "Key".bold(),
        "Used".bold(),
        "Limit".bold(),
        "Left".bold(),
        "Active".bold()
    );
    println!("{}", "─".repeat(76));

    for k in keys {
        let label = k.label.clone().unwrap_or_else(|| "-".into());
        let limit = k.limit_30d.map_or("-".to_string(), |v| v.to_string());
        let left = k.remaining_30d.map_or("-".to_string(), |v| v.to_string());
        let active = if k.active {
            "yes".green().bold()
        } else {
            "-".dimmed()
        };

        println!(
            "{:<4} {:<9} {:<12} {:<12} {:>8} {:>8} {:>9}  {}",
            k.id, k.provider, label, k.value, k.usage_30d, limit, left, active
        );
    }
}

/// Format a delay in seconds for display.
fn delay_str(delay: Option<i64>) -> String {
    match delay {
        Some(0) => "on time".to_string(),
        Some(d) if d > 0 => format!("+{d}s").red().to_string(),
        Some(d) => format!("{d}s").green().to_string(),
        None => "-".to_string(),
    }
}
