//! Live watch board: subscribes to the server SSE stream and prints a
//! scrolling log. In a terminal the rows are colored and `q`/`Esc`/`Ctrl+C`
//! quit instantly; when stdout is piped the output is plain text and only
//! `Ctrl+C` quits. There is no alternate screen, so normal scrollback and
//! text selection keep working.

use std::io::IsTerminal as _;
use std::time::Duration;

use colored::Colorize;
use crossterm::event::{self, Event, KeyCode, KeyModifiers};
use reqwest::{Client, StatusCode};
use tokio_stream::StreamExt;

use crate::output::display_width;
use crate::types::{FeedPosition, WatchStatus};

/// Poll interval for keyboard input (raw mode only).
const KEY_POLL: Duration = Duration::from_millis(100);

/// Column widths (BUS grows to fit the longest label).
const STATE_W: usize = 9;
const DEP_W: usize = 5;
const POS_W: usize = 17;
const KMH_W: usize = 4;
const AGE_W: usize = 4;

const INDENT: &str = "  ";
const GAP: &str = "  ";

/// Per-trip view model kept between updates.
struct Panel {
    trip_id: String,
    /// "line destination" label, or the raw trip id when no schedule loads.
    label: String,
    /// /status said no schedule is stored for this id (GPS-only watch).
    gps_only: bool,
    status: Option<WatchStatus>,
    pos: Option<FeedPosition>,
}

/// Run the board until the user quits or the stream dies.
pub async fn run(
    http: &Client,
    base: &str,
    trip_ids: &[String],
) -> Result<(), Box<dyn std::error::Error>> {
    let mut panels = Vec::with_capacity(trip_ids.len());
    for id in trip_ids {
        register_watch(http, base, id).await?;
        panels.push(load_panel(http, base, id).await?);
    }

    let resp = connect_stream(http, base, trip_ids).await?;

    let interactive = std::io::stdout().is_terminal() && std::io::stdin().is_terminal();
    if interactive {
        interactive_loop(panels, resp, base).await
    } else {
        plain_loop(panels, resp, base).await
    }
}

/// Register a trip for watching on the server (opt-in, persists across
/// restarts). A 409 here means the trip already finished today.
async fn register_watch(
    http: &Client,
    base: &str,
    trip_id: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let url = format!(
        "{base}/api/v1/trips/{trip_id}/watch?date={}",
        chrono::Local::now().date_naive()
    );
    match http.put(&url).send().await {
        Err(err) => Err(connect_err(base, &err)),
        Ok(resp) => {
            let status = resp.status();
            if !status.is_success() {
                let body = resp.text().await.unwrap_or_default();
                return Err(format!("server HTTP {}: {}", status, body).into());
            }
            Ok(())
        }
    }
}

/// Prepare one panel: fetch today's trip details for a friendly label (and
/// to store the schedule server-side), then read the watch state. A missing
/// schedule degrades to a GPS-only watch keyed by the raw trip id.
async fn load_panel(
    http: &Client,
    base: &str,
    trip_id: &str,
) -> Result<Panel, Box<dyn std::error::Error>> {
    let label = trip_label(http, base, trip_id)
        .await
        .unwrap_or_else(|| trip_id.to_string());

    let status = initial_status(http, base, trip_id).await?;
    // No schedule stored (or none returned): GPS-only watch on the raw id.
    let gps_only = status
        .as_ref()
        .and_then(|s| s.first_dep.clone())
        .is_none();

    Ok(Panel {
        trip_id: trip_id.to_string(),
        label,
        gps_only,
        status,
        pos: None,
    })
}

/// Friendly "line destination" label from today's trip details, or None.
/// Fetching also stores the schedule server-side (enables armed/late).
async fn trip_label(http: &Client, base: &str, trip_id: &str) -> Option<String> {
    let today = chrono::Local::now().date_naive().to_string();
    let url = format!("{base}/api/v1/trips/{trip_id}?date={today}");

    let resp = http.get(&url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }

    let trip: skt_core::rest_api::TripResponse = resp.json().await.ok()?;
    let route = trip.route?;
    let line = route.designation?;
    let destination = route.direction.unwrap_or_default();

    let label = if destination.is_empty() {
        line
    } else {
        format!("{line} {destination}")
    };
    if label.trim().is_empty() {
        None
    } else {
        Some(label)
    }
}

/// Fetch the initial watch state. Ok(None) means no schedule stored yet.
async fn initial_status(
    http: &Client,
    base: &str,
    trip_id: &str,
) -> Result<Option<WatchStatus>, Box<dyn std::error::Error>> {
    let url = format!("{base}/api/v1/trips/{trip_id}/status");

    match http.get(&url).send().await {
        Err(err) => Err(connect_err(base, &err)),
        Ok(resp) => {
            if resp.status() == StatusCode::NOT_FOUND {
                return Ok(None); // no stored schedule: GPS-only watch
            }
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            if !status.is_success() {
                return Err(format!("server HTTP {}: {}", status, body).into());
            }
            Ok(Some(serde_json::from_str(&body)?))
        }
    }
}

/// "No HTTP response at all" with a hint about the local server.
fn connect_err(base: &str, err: &reqwest::Error) -> Box<dyn std::error::Error> {
    format!("cannot reach skt-api at {base} (is the server running?)\n{err}").into()
}

/// Open the SSE stream for the given trips, checking the HTTP status first.
async fn connect_stream(
    http: &Client,
    base: &str,
    trip_ids: &[String],
) -> Result<reqwest::Response, Box<dyn std::error::Error>> {
    let trips = trip_ids.join(",");
    let url = format!("{base}/api/v1/stream?trips={trips}");

    let resp = match http.get(&url).send().await {
        Err(err) => return Err(connect_err(base, &err)),
        Ok(resp) => resp,
    };
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("server HTTP {}: {}", status, body).into());
    }
    Ok(resp)
}

/// Interactive mode: colored output, `q`/`Esc`/`Ctrl+C` quit instantly.
async fn interactive_loop(
    panels: Vec<Panel>,
    resp: reqwest::Response,
    base: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    crossterm::terminal::enable_raw_mode()?;

    // Read keys on a blocking thread and forward a quit signal.
    let (quit_tx, quit_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
    tokio::task::spawn_blocking(move || {
        loop {
            if event::poll(KEY_POLL).unwrap_or(false)
                && let Ok(Event::Key(key)) = event::read()
                && is_quit(key)
            {
                let _ = quit_tx.send(());
                return;
            }
        }
    });

    let result = run_loop(panels, resp, base, true, &mut Some(quit_rx)).await;

    // Restore the terminal even when the loop failed.
    let _ = crossterm::terminal::disable_raw_mode();
    result
}

/// Piped mode: plain text, Ctrl+C quits.
async fn plain_loop(
    panels: Vec<Panel>,
    resp: reqwest::Response,
    base: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    run_loop(panels, resp, base, false, &mut None).await
}

/// Shared event loop. `quit_rx` is None in piped mode (no key reading).
async fn run_loop(
    mut panels: Vec<Panel>,
    resp: reqwest::Response,
    base: &str,
    color: bool,
    quit_rx: &mut Option<tokio::sync::mpsc::UnboundedReceiver<()>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let bus_w = bus_width(&panels);
    print_header(base, bus_w, color);
    print_snapshot(&panels, bus_w, color);

    let mut rx = resp.bytes_stream();
    let mut buf = String::new();
    let mut dirty = false;

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            chunk = rx.next() => match chunk {
                Some(Ok(bytes)) => {
                    dirty = handle_chunk(bytes, &mut buf, &mut panels);
                }
                Some(Err(err)) => return Err(format!("lost SSE stream: {err}").into()),
                None => return Err("server closed the stream; re-run to reconnect".into()),
            },
            key = recv_quit(quit_rx) => {
                if key {
                    break;
                }
            }
        }

        if dirty {
            print_snapshot(&panels, bus_w, color);
            dirty = false;
        }
    }

    Ok(())
}

/// Awaits a quit signal when a receiver is present, else never resolves.
async fn recv_quit(quit_rx: &mut Option<tokio::sync::mpsc::UnboundedReceiver<()>>) -> bool {
    match quit_rx.as_mut() {
        Some(rx) => rx.recv().await.is_some(),
        None => std::future::pending().await,
    }
}

fn is_quit(key: event::KeyEvent) -> bool {
    matches!(
        key.code,
        KeyCode::Char('q') | KeyCode::Char('Q') | KeyCode::Esc
    ) || (key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL))
}

/// Fold one received byte chunk into the panels. Returns true when a
/// snapshot should be printed (a state or position changed).
fn handle_chunk(bytes: impl AsRef<[u8]>, buf: &mut String, panels: &mut [Panel]) -> bool {
    buf.push_str(&String::from_utf8_lossy(bytes.as_ref()));
    let mut dirty = false;
    drain(buf, |event, data| {
        if event == "key_switch" {
            if let Some(note) = key_switch_note(data) {
                println!();
                println!("  {note}");
            }
        } else if apply_frame(panels, event, data) {
            dirty = true;
        }
    });
    dirty
}

/// Apply one SSE frame. Returns true when a trip's state or position changed.
fn apply_frame(panels: &mut [Panel], event: &str, data: &str) -> bool {
    match event {
        "position" => {
            let Ok(batch) = serde_json::from_str::<Vec<FeedPosition>>(data) else {
                return false;
            };
            let mut changed = false;
            for p in batch {
                if let Some(panel) = panels.iter_mut().find(|x| x.trip_id == p.trip_id) {
                    panel.pos = Some(p);
                    changed = true;
                }
            }
            changed
        }
        "state" => {
            let Ok(mut s) = serde_json::from_str::<WatchStatus>(data) else {
                return false;
            };
            let Some(panel) = panels.iter_mut().find(|x| x.trip_id == s.trip_id) else {
                return false;
            };
            // SSE payloads lack date/message; keep the ones from /status.
            let prev = panel.status.clone();
            s.date = s
                .date
                .or_else(|| prev.as_ref().and_then(|o| o.date.clone()));
            s.message = s
                .message
                .or_else(|| prev.as_ref().and_then(|o| o.message.clone()));
            panel.gps_only = false; // schedule was stored in the meantime
            panel.status = Some(s);
            true
        }
        // gps_active and keepalive comments need no dedicated handling.
        _ => false,
    }
}

fn key_switch_note(data: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(data).ok()?;
    let provider = v.get("provider")?.as_str()?;
    let label = v
        .get("label")
        .and_then(|s| s.as_str())
        .unwrap_or("(unlabeled)");
    Some(format!("key failover: {provider} -> {label}"))
}

/// Pull one complete SSE frame out of the buffer, or None until a full
/// "\n\n"-delimited frame has arrived. axum sends `event:`/`data:` lines;
/// keepalive comments yield empty fields and are skipped by apply_frame().
fn next_frame(buf: &mut String) -> Option<(String, String)> {
    let end = buf.find("\n\n")?;
    let text = buf[..end].to_string();
    buf.drain(..=end + 1);

    let mut event = String::new();
    let mut data: Vec<String> = Vec::new();
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("event:") {
            event = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("data:") {
            data.push(v.trim().to_string());
        }
        // Comment lines (keepalives) and anything else: ignore.
    }
    Some((event, data.join("\n")))
}

/// Apply any complete frames waiting in the buffer.
fn drain(buf: &mut String, mut on: impl FnMut(&str, &str)) {
    if buf.contains('\r') {
        *buf = buf.replace("\r\n", "\n").replace('\r', "\n");
    }
    while let Some((event, data)) = next_frame(buf) {
        on(&event, &data);
    }
}

fn bus_width(panels: &[Panel]) -> usize {
    panels
        .iter()
        .map(|p| display_width(&p.label))
        .max()
        .unwrap_or(0)
        .max(3)
}

/// Print the title and column labels once.
fn print_header(base: &str, bus_w: usize, color: bool) {
    let title = if color {
        format!("{} skt watch", "●".green().bold())
    } else {
        "* skt watch".to_string()
    };
    println!("{title}  ·  {base}  ·  q to quit");
    println!();

    let labels: Vec<String> = ["STATE", "DEP", "BUS", "POSITION", "KM/H", "AGE"]
        .map(String::from)
        .to_vec();
    let widths = widths(bus_w);
    println!("{INDENT}{}", cells_line(&labels, &widths).trim_end());
    println!("{INDENT}{}", separator_line(&widths));
}

/// Print the current board rows.
fn print_snapshot(panels: &[Panel], bus_w: usize, color: bool) {
    let now = unix_now();
    let widths = widths(bus_w);
    for panel in panels {
        println!("{}", panel_line(panel, &widths, now, color));
    }
}

fn widths(bus_w: usize) -> [usize; 6] {
    [STATE_W, DEP_W, bus_w, POS_W, KMH_W, AGE_W]
}

/// One row for a trip: state dot, departure, label, position, speed, age.
fn panel_line(panel: &Panel, widths: &[usize; 6], now: i64, color: bool) -> String {
    let cells = [
        state_cell(panel, color),
        dep_cell(panel),
        panel.label.clone(),
        position_cell(panel),
        kmh_cell(panel),
        age_cell(panel, now),
    ];
    let line = format!("{INDENT}{}", cells_line(&cells, widths));
    line.trim_end().to_string()
}

/// Left-aligned cells padded to their column widths, joined by GAP.
fn cells_line(cells: &[String], widths: &[usize]) -> String {
    cells
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let pad = widths
                .get(i)
                .copied()
                .unwrap_or(0)
                .saturating_sub(display_width(c));
            format!("{c}{}", " ".repeat(pad))
        })
        .collect::<Vec<_>>()
        .join(GAP)
}

/// A run of dashes under each column header.
fn separator_line(widths: &[usize]) -> String {
    widths
        .iter()
        .map(|w| "-".repeat(*w))
        .collect::<Vec<_>>()
        .join(GAP)
}

/// "● ACTIVE" style badge, colored when on a terminal.
fn state_cell(panel: &Panel, color: bool) -> String {
    let name = state_name(panel);
    let (active_dot, waiting_dot) = if color { ("●", "○") } else { ("*", "o") };
    let (dot, word) = match name {
        "active" => (active_dot, "ACTIVE"),
        "late" => (active_dot, "LATE"),
        "armed" => (active_dot, "ARMED"),
        "completed" => (waiting_dot, "DONE"),
        _ => (waiting_dot, "WAITING"),
    };

    let text = format!("{dot} {word}");
    if !color {
        return text;
    }
    match name {
        "active" => text.green().bold().to_string(),
        "late" => text.red().bold().to_string(),
        "armed" => text.yellow().bold().to_string(),
        "completed" => text.dimmed().to_string(),
        _ => text.cyan().to_string(),
    }
}

/// "HH:MM" of the first departure, or "-".
fn dep_cell(panel: &Panel) -> String {
    panel
        .status
        .as_ref()
        .and_then(|s| s.first_dep.as_ref())
        .and_then(|d| d.get(11..16))
        .map(String::from)
        .unwrap_or_else(|| "-".to_string())
}

/// Coordinates, or a hint while the bus is absent from the feed.
fn position_cell(panel: &Panel) -> String {
    match &panel.pos {
        Some(pos) => format!("{:.4}, {:.4}", pos.latitude, pos.longitude),
        None if panel.gps_only || panel.status.is_none() => "waiting for GPS".to_string(),
        None => "not in feed yet".to_string(),
    }
}

fn kmh_cell(panel: &Panel) -> String {
    panel
        .pos
        .as_ref()
        .map(|p| format!("{:.0}", speed_kmh(p)))
        .unwrap_or_else(|| "-".to_string())
}

fn age_cell(panel: &Panel, now: i64) -> String {
    panel
        .pos
        .as_ref()
        .map(|p| format!("{}s", age_secs(p, now)))
        .unwrap_or_else(|| "-".to_string())
}

/// "active"/"late"/"armed"/"waiting" for a panel.
fn state_name(panel: &Panel) -> &str {
    match (&panel.status, &panel.pos) {
        (Some(s), _) => s.state.as_str(),
        (None, Some(_)) => "active", // GPS-only bus is in the feed
        (None, None) => "waiting",
    }
}

fn speed_kmh(pos: &FeedPosition) -> f64 {
    f64::from(pos.speed) * 3.6
}

fn age_secs(pos: &FeedPosition, now: i64) -> i64 {
    (now - i64::try_from(pos.received_at).unwrap_or(now)).max(0)
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
