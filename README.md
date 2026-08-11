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
- A free API key from [trafiklab.se](https://trafiklab.se)

## Install

```sh
cargo install --path .
```

The binary is installed to `~/.cargo/bin/skt`.

## Usage

Set the API key:

```sh
export SKANETRAFIK_API_KEY="your-key-here"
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

The Trafiklab REST API (`realtime-api.trafiklab.se/v1`) provides all
functionality:

| Command      | Endpoint                         | Description                    |
| ------------ | -------------------------------- | ------------------------------ |
| `watch`      | `/trips/{tripId}/{startDate}`    | Poll trip status, check GPS    |
| `departures` | `/departures/{stopId}`           | Live departure board           |
| `search`     | `/stops/name/{query}`            | Find stops by name             |
| `trip`       | `/trips/{tripId}/{startDate}`    | All stops with real-time times |
| `route`      | `/stops/name/` + `/departures/`  | Find buses between two stops   |

The `watch` subcommand polls `/trips/{tripId}/{startDate}` every N
seconds. When `is_realtime` becomes `true`, the bus GPS is live and
`skt` prints route, delay, and departure times.

## API Key

Sign up at [trafiklab.se](https://trafiklab.se) and create an API key.
Enable the **Trafiklab Realtime APIs** product (Timetables). Free on
the bronze tier. Set the key via environment variable:

- `SKANETRAFIK_API_KEY` — for all REST API calls

## License

MIT
