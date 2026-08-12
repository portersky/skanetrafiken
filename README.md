# skt

A CLI tool for tracking Skånetrafiken bus positions, written in Rust.

Poll live trip data from the Trafiklab REST API and alert when a bus's
GPS becomes active before its scheduled departure. No need to keep the
Skånetrafiken app open.

## Features

- **Watch** : poll for a trip's GPS activation and alert on first sighting
- **Departures** : show live departure boards for any stop
- **Search** : find stops by name with coordinates
- **Trip details** : list all stops for a trip with real-time times
- **Route finder** : find buses from one stop to another with trip IDs

## Prerequisites

- [Rust](https://rustup.rs/) (stable) for building
- Two free API keys from [trafiklab.se](https://trafiklab.se)

## Install

```sh
cargo install --path .
```

The binary is installed to `~/.cargo/bin/skt`.

## Usage

Set the API keys:

```sh
export SKANETRAFIK_API_KEY_REST="your-rest-key-here"
export SKANETRAFIK_API_KEY_GTFS="your-gtfs-key-here"
```

Or source the `.env` file:

```sh
source .env
```

Watch for a bus trip's GPS to become active:

```sh
skt watch --trip-id 121120000307556479
```

Show departures at a stop:

```sh
skt departures 740020101
```

Search for stops by name:

```sh
skt search "Centralstation"
```

View all stops for a trip:

```sh
skt trip 121120000307556479 2025-01-15
```

Find buses from one stop to another:

```sh
skt route --from "Trafikplats Lund norra" --to "Malmö Södervärn"
```

This shows matching departures with trip IDs. Use a trip ID with
`watch` to monitor when the bus GPS becomes active.

## How It Works

`skt` uses two Trafiklab APIs:

| Command      | API            | Endpoint                         |
| ------------ | -------------- | -------------------------------- |
| `watch`      | GTFS-RT        | Samtrafiken VehiclePositions feed |
| `departures` | REST           | `/departures/{stopId}`           |
| `search`     | REST           | `/stops/name/{query}`            |
| `trip`       | REST           | `/trips/{tripId}/{startDate}`    |
| `route`      | REST           | `/stops/name/` + `/departures/`  |

The `watch` subcommand polls the GTFS-RT protobuf feed every N
seconds. When the trip appears in the feed, `skt` prints the bus's
GPS position, speed, bearing, and vehicle ID. Use `--follow` to
keep monitoring until you Ctrl+C.

The REST API commands (`departures`, `search`, `trip`, `route`) use
the JSON endpoint at `realtime-api.trafiklab.se/v1`.

## API Keys

Sign up at [trafiklab.se](https://trafiklab.se) and create API keys.
Both are free on the bronze tier.

- `SKANETRAFIK_API_KEY_REST` — for REST API calls. Enable the
  **Trafiklab Realtime APIs** product (Timetables).
- `SKANETRAFIK_API_KEY_GTFS` — for GTFS-RT real-time feed. Enable
  the **GTFS Sweden 3 Realtime** product. This gives access to the
  Samtrafiken VehiclePositions feed for live GPS tracking.

Each key is scoped to specific products. You need both products
enabled for full functionality. You can use the same key for both
if you enable both products on it, but `skt` expects two separate
environment variables.

## License

MIT
