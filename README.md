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
cargo install --path cli
```

The binary is installed to `~/.cargo/bin/skt`. The optional API server
binary (`skt-api`) builds with:

```sh
cargo build -p skt-api
```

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

## API Server (optional)

Since v0.4.0, `skt` can proxy through an optional `skt-api` server that
caches the GTFS-RT feed in memory: one background task polls the
Samtrafiken VehiclePositions feed and every client shares that single
upstream request per poll interval.

```sh
cargo run -p skt-api
```

The server reads the same environment variables (a `.env` file is also
loaded) and listens on `http://127.0.0.1:8080` by default. Point any `skt`
command at it with the global `-u/--url` flag or the `SKT_API_URL`
environment variable:

```sh
skt -u http://localhost:8080 watch --trip-id 121120000307556479
```

Without `--url`, `skt` talks directly to Trafiklab / Samtrafiken as before.
Server endpoints (v1):

| Endpoint                               | Purpose                    |
| -------------------------------------- | -------------------------- |
| `/version`                             | Server name and version    |
| `/api/v1/trips/{trip_id}/position`     | Latest cached position     |
| `/api/v1/stream?trips=a,b,c`           | SSE stream of positions + GPS-active events |
| `/api/v1/stops/search?q=`              | Stop search (proxied, TTL cached) |
| `/api/v1/stops/{stop_id}/departures`   | Departure board (proxied, TTL cached) |
| `/api/v1/trips/{trip_id}?date=YYYY-MM-DD` | Trip details (proxied, TTL cached) |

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
