//! Live watch board: subscribes to the server SSE stream and redraws one
//! panel per trip on every event and a 1-second tick (to refresh ages).

use std::io::Write as _;
use std::time::{Duration, Instant};

use colored::Colorize;
use reqwest::{Client, StatusCode};
use tokio_stream::StreamExt;

use crate::types::{FeedPosition, WatchStatus};

const TICK: Duration = Duration::from_secs(1);
/// Key-failover footer note lifetime.
const NOTE_SECS: u64 = 20;

/// Per-trip view model kept between redraws.
struct Panel {
    trip_id: String,
    /// /status said no schedule is stored for this id (GPS-only watch).
    gps_only: bool,
    status: Option<WatchStatus>,
    pos: Option<FeedPosition>,
}

/// Run the board until Ctrl+C or the stream dies.
pub async fn run(
    http: &Client,
    base: &str,
    trip_ids: &[String],
) -> Result<(), Box<dyn std::error::Error>> {
    let mut panels = Vec::with_capacity(trip_ids.len());

    for id in trip_ids {
        match initial_status(http, base, id).await? {
            Some(status) => panels.push(Panel {
                trip_id: id.clone(),
                gps_only: false,
                status: Some(status),
                pos: None,
            }),
            None => panels.push(Panel {
                trip_id: id.clone(),
                gps_only: true,
                status: None,
                pos: None,
            }),
        }
    }

    let trips = trip_ids.join(",");
    let url = format!("{base}/api/v1/stream?trips={trips}");

    let stream_resp = match http.get(&url).send().await {
        Err(err) => return Err(connect_err(base, &err)),
        Ok(resp) => resp,
    };
    if !stream_resp.status().is_success() {
        let status = stream_resp.status();
        let body = stream_resp.text().await.unwrap_or_default();
        return Err(format!("server HTTP {}: {}", status, body).into());
    }
    // Consume the stream as raw byte chunks; frames are parsed below.
    let mut rx = stream_resp.bytes_stream();

    draw(&panels, base, None, true);
    let mut buf = String::new();
    let mut key_note: Option<(String, Instant)> = None;

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            chunk = rx.next() => match chunk {
                Some(Ok(bytes)) => {
                    buf.push_str(&String::from_utf8_lossy(&bytes));
                    if buf.contains('\r') {
                        let cleaned: String = buf.replace("\r\n", "\n").replace('\r', "\n");
                        buf = cleaned;
                    }
                    while let Some((event, data)) = next_frame(&mut buf) {
                        apply(&mut panels, &mut key_note, &event, &data);
                    }
                }
                Some(Err(err)) => return Err(format!("lost SSE stream: {err}").into()),
                None => return Err("server closed the stream; re-run to reconnect".into()),
            },
            _ = tokio::time::sleep(TICK) => {}
        }

        if let Some((_, at)) = &key_note {
            if at.elapsed().as_secs() > NOTE_SECS {
                key_note = None;
            }
        }
        let note = key_note.as_ref().map(|(n, _)| n);
        draw(&panels, base, note, false);
    }

    println!("\n{}", "stopped".dimmed());
    Ok(())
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

/// Pull one complete SSE frame out of the buffer, or None until a full
/// "\n\n"-delimited frame has arrived. axum sends `event:`/`data:` lines;
/// keepalive comments yield empty fields and are skipped by apply().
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

/// Fold one SSE frame into the panels or the key-failover note.
fn apply(panels: &mut [Panel], key_note: &mut Option<(String, Instant)>, event: &str, data: &str) {
    match event {
        "position" => {
            if let Ok(batch) = serde_json::from_str::<Vec<FeedPosition>>(data) {
                for p in batch {
                    if let Some(panel) = panels.iter_mut().find(|x| x.trip_id == p.trip_id) {
                        panel.pos = Some(p);
                    }
                }
            }
        }
        "state" => {
            if let Ok(mut s) = serde_json::from_str::<WatchStatus>(data) {
                if let Some(panel) = panels.iter_mut().find(|x| x.trip_id == s.trip_id) {
                    // SSE payloads lack date/message; keep the ones from /status.
                    let prev = panel.status.clone();
                    s.date = s.date.or_else(|| prev.as_ref().and_then(|o| o.date.clone()));
                    s.message = s.message.or_else(|| prev.as_ref().and_then(|o| o.message.clone()));
                    panel.gps_only = false; // schedule was stored in the meantime
                    panel.status = Some(s);
                }
            }
        }
        "key_switch" => {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(data) {
                let provider = v.get("provider").and_then(|s| s.as_str()).unwrap_or("?");
                let label = v
                    .get("label")
                    .and_then(|s| s.as_str())
                    .unwrap_or("(unlabeled)");
                *key_note = Some((format!("key failover: {provider} -> {label}"), Instant::now()));
            }
        }
        // gps_active and keepalive comments need no dedicated handling.
        _ => {}
    }
}

/// Redraw the whole board in place (ANSI home + clear-below).
fn draw(panels: &[Panel], base: &str, key_note: Option<&String>, first: bool) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let mut out = String::new();
    if first {
        out.push_str("\x1b[2J\x1b[H"); // full clear once, then clear-below only
    } else {
        out.push_str("\x1b[H\x1b[J");
    }

    out.push_str(&format!("{} {}\n\n", "skt watch".bold(), base.dimmed()));

    for panel in panels {
        render_panel(&mut out, panel, now);
    }

    let mut footer = format!("  {}", "Ctrl+C to stop".dimmed());
    if let Some(note) = key_note {
        footer.push_str(&format!("  {}", note.yellow()));
    }
    out.push_str("\n");
    out.push_str(&footer);

    print!("{out}");
    let _ = std::io::stdout().flush();
}

fn render_panel(out: &mut String, panel: &Panel, now_unix: i64) {
    out.push_str(&format!("  {}\n", panel.trip_id.cyan()));

    match (&panel.status.as_ref(), &panel.pos) {
        (Some(status), _) => {
            let state = paint_state(&status.state);
            let message = status.message.clone().unwrap_or_default();
            out.push_str(&format!("      {} {}\n", "state".dimmed(), state));
            if !message.is_empty() {
                out.push_str(&format!("            {}\n", message.dimmed()));
            }

            let departs = match (&status.date, &status.first_dep) {
                (Some(date), Some(dep)) if dep.len() >= 16 => {
                    format!("{date} {}", &dep[11..16])
                }
                _ => "-".to_string(),
            };
            out.push_str(&format!("      {} {}\n", "departs".dimmed(), departs));

            match render_position(panel.pos.as_ref(), now_unix) {
                Some(line) => out.push_str(&format!(
                    "      {} {}\n",
                    "position".dimmed(),
                    line
                )),
                None => {
                    if !panel.gps_only || status.state != "active" {
                        out.push_str(&format!(
                            "      {} {}\n",
                            "position".dimmed(),
                            "not in feed yet".dimmed()
                        ));
                    }
                }
            }

        }
        (None, Some(pos)) => {
            // GPS-only watch: no schedule stored, but the bus is in the feed.
            out.push_str(&format!(
                "      {} {}\n",
                "state".dimmed(),
                paint_state("active")
            ));
            if let Some(line) = render_position(Some(pos), now_unix) {
                out.push_str(&format!("      {} {}\n", "position".dimmed(), line));
            }
            out.push_str(&format!(
                "      {} {}\n",
                "hint".dimmed(),
                format!("skt trip {} <date>", panel.trip_id).yellow()
            ));
        }
        (None, None) => {
            out.push_str(&format!(
                "      {} {}\n",
                "state".dimmed(),
                paint_state("waiting")
            ));
            out.push_str(&format!(
                "      {} {}\n",
                "hint".dimmed(),
                format!("skt trip {} <date>", panel.trip_id).yellow()
            ));
        }
    }
}

/// Position line with speed in km/h and how old the data is, or None.
fn render_position(pos: Option<&FeedPosition>, now_unix: i64) -> Option<String> {
    let p = pos?;
    let kmh = f64::from(p.speed) * 3.6;
    let age = (now_unix - i64::try_from(p.received_at).unwrap_or(now_unix)).max(0);
    let vehicle = p
        .vehicle_id
        .clone()
        .map(|v| format!("  {} {v}", "vehicle".dimmed()))
        .unwrap_or_default();

    Some(format!(
        "{:.4}, {:.4}   {:>5.1} km/h  {:>3.0}{}  {}",
        p.latitude,
        p.longitude,
        kmh,
        p.bearing,
        vehicle,
        format!("updated {age}s ago").dimmed()
    ))
}

fn paint_state(state: &str) -> colored::ColoredString {
    match state {
        "active" => "ACTIVE".green().bold(),
        "late" => "LATE".red().bold(),
        "armed" => "ARMED".yellow().bold(),
        _ => "WAITING".cyan(),
    }
}
