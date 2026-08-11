use clap::{Parser, Subcommand};
use colored::Colorize;

mod config;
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
        Command::Watch { trip_id, interval } => {
            watch(&cfg.api_key, &trip_id, interval).await?;
        }
        Command::Departures { stop_id } => {
            rest_api::departures(&cfg.api_key, &stop_id).await?;
        }
        Command::Search { query } => {
            rest_api::search_stops(&cfg.api_key, &query).await?;
        }
        Command::Trip { trip_id, start_date } => {
            rest_api::trip_details(&cfg.api_key, &trip_id, &start_date).await?;
        }
        Command::Route { from, to } => {
            rest_api::find_route(&cfg.api_key, &from, &to).await?;
        }
    }

    Ok(())
}

async fn watch(
    api_key: &str,
    trip_id: &str,
    interval: u64,
) -> Result<(), Box<dyn std::error::Error>> {
    println!(
        "Watching for trip {} ... (Ctrl+C to stop)",
        trip_id.cyan()
    );

    let today = chrono::Local::now().format("%Y-%m-%d").to_string();

    loop {
        let trip = rest_api::get_trip(api_key, trip_id, &today).await?;

        match trip {
            Some(t) => {
                if t.is_realtime {
                    println!("\n{} Trip {} is now live!", "🚌".bold(), trip_id.cyan());
                    println!("  Route: {} {}", t.route_designation, t.route_direction);
                    if let Some(delay) = t.departure_delay {
                        println!("  Delay: {}s", delay);
                    }
                    if let Some(rt_time) = &t.realtime_departure {
                        println!("  Realtime departure: {}", rt_time);
                    }
                    if let Some(sched_time) = &t.scheduled_departure {
                        println!("  Scheduled departure: {}", sched_time);
                    }
                    return Ok(());
                } else {
                    let now = chrono::Local::now().format("%H:%M:%S");
                    print!("\r[{}] trip found, GPS not active   \x1b[K", now.to_string().dimmed());
                }
            }
            None => {
                let now = chrono::Local::now().format("%H:%M:%S");
                print!("\r[{}] polling...   \x1b[K", now.to_string().dimmed());
            }
        }

        tokio::time::sleep(tokio::time::Duration::from_secs(interval)).await;
    }
}
