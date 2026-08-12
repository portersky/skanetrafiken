use clap::{Parser, Subcommand};
use colored::Colorize;

mod config;
mod gtfs_rt;
mod rest_api;
mod skill;

#[derive(Parser)]
#[command(name = "skt")]
#[command(about = "Track Skånetrafiken bus positions")]
#[command(version)]
struct Cli {
    /// Print the agent skill file and exit
    #[arg(long)]
    skills: bool,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Watch for a bus trip's GPS to become active
    Watch {
        /// Trip ID from GTFS data
        #[arg(short, long)]
        trip_id: String,

        /// Poll interval in seconds (default: 10)
        #[arg(short, long, default_value = "10")]
        interval: u64,

        /// Keep polling and show updates (default: exit on first match)
        #[arg(short, long)]
        follow: bool,
    },

    /// Show current departures at a stop
    Departures {
        /// Stop ID (e.g., 740020101)
        stop_id: String,
    },

    /// Search for a stop by name
    Search {
        /// Stop name to search for
        query: String,
    },

    /// Show trip details (all stops)
    Trip {
        /// Trip ID
        trip_id: String,

        /// Start date (yyyy-MM-dd)
        start_date: String,
    },

    /// Find buses from one stop to another
    Route {
        /// Origin stop name
        #[arg(short, long)]
        from: String,

        /// Destination stop name
        #[arg(short, long)]
        to: String,
    },
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();

    if cli.skills {
        skill::print_skill();
        return Ok(());
    }

    let command = match cli.command {
        Some(command) => command,
        None => {
            Cli::parse_from(["skt", "--help"]);
            unreachable!()
        }
    };

    let cfg = config::Config::load()?;

    match command {
        Command::Watch { trip_id, interval, follow } => {
            watch(&cfg.api_key_gtfs, &trip_id, interval, follow).await?;
        }
        Command::Departures { stop_id } => {
            rest_api::departures(&cfg.api_key_rest, &stop_id).await?;
        }
        Command::Search { query } => {
            rest_api::search_stops(&cfg.api_key_rest, &query).await?;
        }
        Command::Trip { trip_id, start_date } => {
            rest_api::trip_details(&cfg.api_key_rest, &trip_id, &start_date).await?;
        }
        Command::Route { from, to } => {
            rest_api::find_route(&cfg.api_key_rest, &from, &to).await?;
        }
    }

    Ok(())
}

async fn watch(
    api_key: &str,
    trip_id: &str,
    interval: u64,
    follow: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    println!(
        "Watching for trip {} ... (Ctrl+C to stop)",
        trip_id.cyan()
    );

    let trip_ids = vec![trip_id.to_string()];
    let mut found = false;

    loop {
        let positions = gtfs_rt::fetch_vehicle_positions(api_key, &trip_ids).await?;

        if let Some(pos) = positions.first() {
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

        tokio::time::sleep(tokio::time::Duration::from_secs(interval)).await;
    }
}
