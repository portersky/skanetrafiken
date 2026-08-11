---
name: skanetrafik
version: 0.2.0
description: >-
  Track Skånetrafiken bus positions via the skt CLI. Use for monitoring
  when a bus GPS becomes active, checking departures at stops, searching
  stops by name, and viewing trip details. Powered by Trafiklab REST API.
---

# Skånetrafiken Bus Tracking (skt)

Use `skt` to track Skånetrafiken bus positions from the terminal. If
`skt` is not available on your `PATH`, tell the user to install it with
`cargo install --path .` from the project directory.

## Prerequisites

One API key from [trafiklab.se](https://trafiklab.se) is required.
Enable **Trafiklab Realtime APIs** (Timetables). Set the environment
variable before running commands:

```sh
export SKANETRAFIK_API_KEY="your-key-here"
```

## Watch Bus GPS

Watch for a specific bus trip's GPS to become active. Polls the REST
API trip endpoint every 10 seconds (default) and alerts when
`is_realtime` becomes true.

```sh
skt watch --trip-id 121120000307556479
```

Custom poll interval (seconds):

```sh
skt watch --trip-id 121120000307556479 --interval 5
```

The trip ID is found from a departures query via `skt departures
<stop-id>` or `skt route --from <origin> --to <destination>`.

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
