---
name: skanetrafik
version: 0.3.0
description: >-
  Track Skånetrafiken bus positions via the skt CLI. Use for monitoring
  when a bus GPS becomes active, checking departures at stops, searching
  stops by name, and viewing trip details. Backed by a local skt-api
  server that fronts the Trafiklab APIs.
---

# Skånetrafiken Bus Tracking (skt)

Use `skt` to track Skånetrafiken bus positions from the terminal. If
`skt` is not available on your `PATH`, tell the user to install it with
`cargo install --path cli` from the project directory.

## Prerequisites

A running `skt-api` server is required: all data flows through it and
the API keys are configured there, not in the CLI. Start it once (it
loads `.env` automatically) before any command:

```sh
cargo run -p skt-api
```

It listens on `http://127.0.0.1:8080`, which is where `skt` looks by
default; point at another instance with `-u/--url` or `SKT_API_URL`.
Keys are managed via `skt keys`, `skt add-key <gtfs|rest> <value>` and
`skt rm-key <id>`.

## Watch Bus GPS

Live board: one panel per trip showing the watch state (waiting,
armed, late, active, done), scheduled departure, delay vs schedule, and
position/speed once the bus appears in the feed. Updates over SSE as
they happen; stop with Ctrl+C.

Watching is opt-in: `skt watch` registers each trip with the server,
which persists across restarts and stops querying it when nothing is
armed or late. A trip completes itself (and can no longer be armed)
once its last scheduled stop has passed.

```sh
skt watch 121120000307556479
```

Several trips at once:

```sh
skt watch 121120000307556479 121120000307561122
```

The trip ID is found from a departures query via `skt departures
<stop-id>` or `skt route --from <origin> --to <destination>`. Fetching
the details for a trip (`skt trip <id> <date>`) stores its schedule on
the server; the watch board uses it to arm and detect late buses.

Stop watching one or more trips (the server stops tracking them):

```sh
skt unwatch 121120000307556479
```

A trip that has already finished today cannot be watched again; the
server rejects it.

## Departures

Show current departures at a stop:

```sh
skt departures 740020101
```

Output includes line name, destination, scheduled time, real-time time,
and delay.

## Search Stops

Search for stops by name:

```sh
skt search "Centralstation"
```

Returns matching stop groups with ID, name, and coordinates. Use the
stop ID with `departures`.

## Trip Details

Show all stops for a trip:

```sh
skt trip 121120000307556479 2025-01-15
```

Requires a trip ID (from departures) and a start date in `yyyy-MM-dd`
format.

## Find Route

Find buses from one stop to another, showing trip IDs:

```sh
skt route --from "Trafikplats Lund norra" --to "Malmö Södervärn"
```

Output includes line number, destination, scheduled time, real-time
time, delay, and trip ID. Use the trip ID with `watch` to monitor
the bus GPS.
