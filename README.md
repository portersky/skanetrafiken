# skt

A CLI tool for tracking Skånetrafiken bus positions, written in Rust.

A local `skt-api` server polls the Trafiklab APIs once per interval and
serves all clients from that single upstream connection; `skt` renders
the results in your terminal. Alert when a bus's GPS becomes active
before its scheduled departure without keeping the Skånetrafiken app open.

## Features

- **Watch** : live board with watch state (waiting/armed/late/active) and position updates
- **Departures** : show live departure boards for any stop
- **Search** : find stops by name with coordinates
- **Trip details** : list all stops for a trip with real-time times
- **Route finder** : find buses from one stop to another with trip IDs

## Prerequisites

- [Rust](https://rustup.rs/) (stable) for building
- A running `skt-api` server (built with the same repo, see below)
- Two free API keys from [trafiklab.se](https://trafiklab.se), configured once on the server

## Install

```sh
cargo install --path cli
```

The binary is installed to `~/.cargo/bin/skt`. The `skt-api` server that
every command talks to builds with:

```sh
cargo build -p skt-api
```

## Usage

The server needs the API keys. Put them in `.env` or export them, then start it:

```sh
export SKANETRAFIK_API_KEY_REST="your-rest-key-here"
export SKANETRAFIK_API_KEY_GTFS="your-gtfs-key-here"
cargo run -p skt-api
```

The server reads `.env` automatically and listens on
`http://127.0.0.1:8080`, which is where `skt` looks by default.
Watch a bus trip (several trip IDs can be given at once):

```sh
skt watch 121120000307556479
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

## API Server

Since v0.5.0 every `skt` command goes through the `skt-api` server; there
is no direct Trafiklab communication left in the CLI. The server keeps:

- One GTFS-RT poll per interval, shared by all clients (adaptive: fast
  while trips are being watched, slow otherwise).
- Position history, trip details, and every proxied Trafiklab response
  persisted in SQLite for later retrieval (`GET /api/v1/history/rest`).
- A pool of API keys with rolling 30-day usage budgets, per-minute rate
  limits (usage kept as a per-minute series) and automatic failover;
  manage it from the CLI (`skt add-key`, `skt set-key`) or the `/api/v1/keys`
  control endpoints.

Point at a non-default server with `-u/--url` or `SKT_API_URL`. Endpoints
(v1):

| Endpoint                               | Purpose                    |
| -------------------------------------- | -------------------------- |
| `GET /version`                         | Server name and version    |
| `GET /api/v1/trips/{trip_id}/position` | Latest cached position     |
| `GET /api/v1/trips/{trip_id}/status`   | Watch state, scheduled departure, delay |
| `GET /api/v1/stream?trips=a,b,c`       | SSE: positions, watch state changes, key failover |
| `GET /api/v1/stops/search?q=`          | Stop search (proxied, TTL cached) |
| `GET /api/v1/stops/{stop_id}/departures` | Departure board (proxied, TTL cached) |
| `GET /api/v1/trips/{trip_id}?date=YYYY-MM-DD` | Trip details (proxied, stored for watching) |
| `GET /api/v1/history?start=&end=`      | Stored position history    |
| `GET /api/v1/history/rest?path=&start=&end=` | Stored Trafiklab responses for a path prefix, newest first |
| `GET/POST /api/v1/keys` (`?provider=`), `PATCH/DELETE /api/v1/keys/{id}`, `GET /api/v1/keys/{id}/usage?minutes=` | API key pool: list with usage vs budgets, add/update/remove keys, per-minute usage series |

## How It Works

The server fronts two Trafiklab APIs:

| Upstream API                                   | Feeds                    |
| ---------------------------------------------- | ------------------------ |
| GTFS-RT protobuf (Samtrafiken VehiclePositions) | Live GPS positions for `watch` |
| REST JSON at `realtime-api.trafiklab.se/v1`    | Stop search, departures, trip details |

Every upstream call is accounted against the 30-day usage window of the
API key that made it; when a key runs out of budget the server fails over
to the next key in the pool.

`watch` opens an SSE stream and draws one live panel per trip: scheduled
departure, watch state (waiting, armed, late, active), and position/speed
as soon as the bus is in the feed. The other commands (`departures`,
`search`, `trip`, `route`) render the server's v1 endpoints directly,
and `keys` / `add-key` / `rm-key` manage the key pool.

## API Keys

The server needs two API keys from [trafiklab.se](https://trafiklab.se).
Both products are free on the bronze tier.

- `SKANETRAFIK_API_KEY_REST` — for REST API calls. Enable the
  **Trafiklab Realtime APIs** product (Timetables).
- `SKANETRAFIK_API_KEY_GTFS` — for GTFS-RT real-time feed. Enable
  the **GTFS Sweden 3 Realtime** product. This gives access to the
  Samtrafiken VehiclePositions feed for live GPS tracking.

The server seeds its key pool from these environment variables on first
start; afterwards manage keys at runtime with `skt add-key`, `skt rm-key`
and `skt keys`. You can use the same physical key for both products, but
each product still needs an entry in the pool.

## License

MIT
