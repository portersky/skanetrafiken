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
            stop.latitude
                .map_or("N/A".to_string(), |v| format!("{:.4}", v)),
            stop.longitude
                .map_or("N/A".to_string(), |v| format!("{:.4}", v)),
        );
    }

    println!(
        "\nNext: {} or {}",
        "skt departures <id>".cyan(),
        "skt route -f \"<name>\" -t \"<destination>\"".cyan()
    );
}

/// Current departures at a stop.
pub fn print_departures(stop_id: &str, items: &[Departure]) {
    if items.is_empty() {
        println!("No departures for stop {stop_id}.");
        return;
    }

    println!("\nDepartures from stop {stop_id}:\n");

    let mut rows = departure_rows(items.iter());
    for (row, d) in rows.iter_mut().zip(items) {
        row.push(d.trip.as_ref().map_or("N/A".to_string(), |t| t.id.clone()));
    }

    print_left_table(
        &[
            "Line",
            "Destination",
            "Scheduled",
            "Real-time",
            "Delay",
            "Trip ID",
        ],
        &[8, 20, 15, 12, 8, 18],
        85,
        &rows,
    );

    println!(
        "\nNext: {} or {}",
        "skt watch <trip-id>".cyan(),
        "skt trip <trip-id>".cyan()
    );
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

    println!("\nNext: {}", "skt watch {trip_id}".cyan());
}

/// Departures filtered by destination (route finder).
pub fn print_route(origin_name: &str, dest_query: &str, items: &[&Departure]) {
    println!("\nBuses from {} → {dest_query}:\n", origin_name.cyan());

    let items: Vec<&Departure> = items.to_vec();
    let mut rows = departure_rows(items.iter().copied());
    for (row, d) in rows.iter_mut().zip(&items) {
        row.push(d.trip.as_ref().map_or("N/A".to_string(), |t| t.id.clone()));
    }

    print_left_table(
        &[
            "Line",
            "Destination",
            "Scheduled",
            "Real-time",
            "Delay",
            "Trip ID",
        ],
        &[8, 15, 12, 12, 8, 20],
        85,
        &rows,
    );

    println!("\nNext: {}", "skt watch <trip-id>".cyan());
}

/// The server's API key pool: masked values, rolling 30-day usage vs
/// budget, and which key is in use right now.
pub fn print_keys(keys: &[KeyInfo]) {
    if keys.is_empty() {
        println!("No API keys configured. Add one with `skt add-key <gtfs|rest> <value>`.");
        return;
    }

    println!("\nAPI keys (30-day budget + per-minute rate limits):\n");
    println!(
        "{:<4} {:<9} {:<12} {:<12} {:>8} {:>8} {:>9} {:>5} {:>7}  {}",
        "ID".bold(),
        "Provider".bold(),
        "Label".bold(),
        "Key".bold(),
        "Used30d".bold(),
        "30d cap".bold(),
        "Left30d".bold(),
        "/min".bold(),
        "min cap".bold(),
        "Active".bold()
    );
    println!("{}", "─".repeat(96));

    for k in keys {
        let label = k.label.clone().unwrap_or_else(|| "-".into());
        let limit = k.limit_30d.map_or("-".to_string(), |v| v.to_string());
        let left = k.remaining_30d.map_or("-".to_string(), |v| v.to_string());
        let min_limit = k.limit_per_min.map_or("-".to_string(), |v| v.to_string());
        let active = if k.active {
            "yes".green().bold()
        } else {
            "-".dimmed()
        };

        println!(
            "{:<4} {:<9} {:<12} {:<12} {:>8} {:>8} {:>9} {:>5} {:>7}  {}",
            k.id,
            k.provider,
            label,
            k.value,
            k.usage_30d,
            limit,
            left,
            k.usage_1min,
            min_limit,
            active
        );
    }
}

/// One table row per departure (line through delay columns).
fn departure_rows<'a>(items: impl Iterator<Item = &'a Departure>) -> Vec<Vec<String>> {
    items
        .map(|d| {
            let route = d.route.as_ref();
            vec![
                route.map_or("-".to_string(), |r| r.line_name.clone()),
                route.map_or("-".to_string(), |r| r.destination_name.clone()),
                d.departure_time.clone(),
                d.real_time_departure
                    .clone()
                    .unwrap_or_else(|| "N/A".to_string()),
                delay_str(d.delay),
            ]
        })
        .collect()
}

/// Left-aligned table: a bold header, a dash line, then one row per cell.
/// Each column keeps `min_widths[i]` unless some visible cell is wider, in
/// which case the whole column (and only that column) grows; the dash line
/// follows suit. Colored cells are measured by their visible text only.
fn print_left_table(headers: &[&str], min_widths: &[usize], sep_len: usize, rows: &[Vec<String>]) {
    let header: Vec<String> = headers.iter().map(|h| h.bold().to_string()).collect();

    // Column widths grow to fit the header and every cell, measured by
    // visible text only (ANSI escape sequences are not counted).
    let mut widths = min_widths.to_vec();
    for cells in std::iter::once(&header).chain(rows.iter()) {
        for (width, cell) in widths.iter_mut().zip(cells.iter()) {
            *width = (*width).max(display_width(cell));
        }
    }

    let render = |cells: &[String]| -> String {
        cells
            .iter()
            .enumerate()
            .map(|(i, c)| {
                format!(
                    "{}{}",
                    c,
                    " ".repeat(widths[i].saturating_sub(display_width(c)))
                )
            })
            .collect::<Vec<_>>()
            .join(" ")
    };

    println!("{}", render(&header));

    let total = widths.iter().sum::<usize>() + widths.len() - 1;
    println!("{}", "─".repeat(sep_len.max(total)));

    for row in rows {
        println!("{}", render(row));
    }
}

/// Visible length of a string after removing ANSI escape sequences.
pub(crate) fn display_width(s: &str) -> usize {
    let mut width = 0;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // Skip a full ANSI escape sequence (ESC [ ... final letter).
            if chars.peek() == Some(&'[') {
                chars.next();
                for c2 in chars.by_ref() {
                    if c2.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else {
            width += 1;
        }
    }
    width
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
