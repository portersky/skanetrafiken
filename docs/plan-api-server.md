# Plan: skt CLI to API server

## Goals

1. Add an `skt-api` binary that runs a persistent HTTP API server
   (axum, like `../chatui/api`).
2. Cache GTFS-RT vehicle positions in memory so any number of clients and
   trips share a single upstream poll of the Samtrafiken feed.
3. Watch multiple buses at once; alert when a trip's GPS becomes active.
4. Arm watching against each trip's scheduled departure: stay quiet until
   close to the first stop time and flag buses that are late.
5. Persist position history and trip details in SQLite so past movement
   can be replayed, keeping all data indefinitely.
6. Manage one or more API keys per provider via a control API; account
   every upstream request per key per month and fail over to another key
   when its budget runs out.
7. Lay the groundwork for a later web frontend that shows buses on a map.

## Layout (mirrors ../chatui)

```text
skanetrafiken/
  Cargo.toml          [workspace] members = ["core", "api", "cli"]
  migrations/       0001_init.sql, run at startup via sqlx migrate
  core/               skt-core: shared data + client crate (no axum)
    src/gtfs_rt.rs    feed parsing: whole feed to Vec<VehiclePosition>
    src/rest_api.rs   Trafiklab REST client (plain data structs, no colors)
  api/                skt-api: axum server crate
    src/main.rs       bind, print URLs, graceful shutdown (chatui pattern)
    src/config.rs     env config via dotenvy (.env supported)
    src/state.rs      AppState { http, cache, cfg }
    src/error.rs      AppError -> IntoResponse (chatui pattern)
    src/cache.rs      PositionCache + background poller task
    src/watcher.rs    schedule-aware trip states, late detection, events
    src/db.rs         SQLite pool init (chatui pattern)
    src/routes/       /api/v1 router
      trips.rs        position lookup + SSE stream
      stops.rs        stop search, departures (proxied, TTL cached)
      control.rs      api keys + usage
  cli/                skt: terminal UI over the api server (proxy-only)
    src/output.rs     colored terminal rendering (cli only)
  web/                last milestone: Vite + React map UI (see Milestone M5)
```

Two binaries: `skt-api` (the server) and `skt` (the CLI). Both depend on
the shared `core` crate, so neither embeds the other's runtime; the CLI
keeps no axum dependency.

Notes on the layout:

- `gtfs_rt.rs` and `rest_api.rs` move into `core/` unchanged in spirit.
  The hand-written protobuf parser stays; only its entry point changes from
  "filter by requested trip IDs" to "return all vehicles" so a single poll
  serves every watcher and the future map. The CLI filters locally.
- Terminal coloring (`colored`) lives in `cli/src/output.rs` only.
- AGENTS.md says keep modules flat in `src/`; this refactor is the growth
  point that justifies the small `routes/` subdirectory, same as chatui.

## Core design

### Poller + cache (the key win)

Today each `skt watch` call hits the GTFS-RT feed itself every N seconds.
With a server:

1. On startup, spawn one tokio task. Every poll interval (adaptive, see
   Request accounting and adaptive polling below; default 10 s when a trip
   is armed/active), fetch `VehiclePositionsSweden.pb` once, gunzip,
   parse all vehicles.
2. Store results in `Arc<PositionCache>` =
   `RwLock<HashMap<trip_id, CachedPosition>>`, where `CachedPosition` holds
   the position plus a server-side `received_at` timestamp so clients can
   tell how stale an answer is.
3. Track GPS activation: when a trip transitions from absent to present in
   the feed, record `first_active_at` and emit an event on a
   `tokio::sync::broadcast` channel. This is the core use case (knowing
   when the bus's GPS wakes up before departure).
4. N watchers + a web map now cost exactly one upstream request per poll
   interval instead of N.

The feed covers all modes in the region: from November 12 it also carries
trains (route types 101-106) and rail replacement buses (714). We store
everything without mode filtering; bus-only views can be derived at query
time via trip_id.

### Persistence and replay

The in-memory cache is the live view; SQLite (sqlx, chatui pattern) is the
history. The poller batch-inserts every vehicle from each feed poll into a
`positions` table in one transaction, so history costs nothing extra beyond
the single upstream request per interval.

Schema (`migrations/0001_init.sql`, run at startup via sqlx migrate):

```sql
CREATE TABLE positions (
    ts INTEGER NOT NULL,          -- unix seconds, server receive time
    trip_id TEXT,                 -- NULL if entity has no trip descriptor
    vehicle_id TEXT,
    lat REAL NOT NULL,
    lon REAL NOT NULL,
    speed REAL NOT NULL,          -- m/s as in the feed
    bearing REAL NOT NULL,        -- degrees
    feed_ts INTEGER               -- GTFS-RT timestamp of the entity itself
);
CREATE INDEX idx_positions_trip ON positions (trip_id, ts);
CREATE INDEX idx_positions_time ON positions (ts);

CREATE TABLE trips (
    trip_id TEXT NOT NULL,
    date TEXT NOT NULL,           -- schedule date used for lookup
    route_name TEXT,              -- e.g. "12"
    direction TEXT,               -- destination name
    stops_json TEXT NOT NULL,     -- full stop list with scheduled times
    first_dep TEXT,               -- scheduled departure from first stop;
                                   -- NULL disables late detection
    fetched_at INTEGER NOT NULL,
    PRIMARY KEY (trip_id, date)
);
```

Storage policy:

- **All vehicles, every poll** go into `positions`; that is what replay
  needs. Measured volume: ~1000+ vehicles per poll (all transport modes in
  Skåne) x 6 polls/min is roughly 9 million rows/day, on the order of a
  few hundred MB to 1 GB per day.
  Data is kept indefinitely; there is no retention or pruning.
- **Trip details are stored when fetched**, not auto-fetched for every new
  trip ID in the feed: requesting `/api/v1/trips/{id}` (or the CLI `trip`
  command in proxy mode) upserts route name, direction and stop list into
  `trips`. Auto-fetching all daily trip IDs would burn Trafiklab quota for
  little gain; position history works either way, and saved trips just get
  their route label in replay and map views.

Replay is a client-side animation: the API returns stored positions for a
time window (capped per request), and the CLI or web frontend plays them
back at a speed multiplier. No streaming endpoint needed for history.

### Schedule-aware watching (late detection)

Each saved trip row carries `first_dep`, the scheduled departure from its
first stop, taken from Trafiklab trip details when the trip is fetched. A
watcher task compares that against the clock and the live position cache,
giving each trip-day a small state machine:

- **waiting**: more than `WATCH_WINDOW` minutes before `first_dep`. No
  alerting; in direct-mode CLI no polling either.
- **armed**: within `WATCH_WINDOW` of `first_dep`, actively watching for
  GPS activation.
- **late**: `first_dep` has passed by `LATE_GRACE` seconds and the trip is
  still absent from the feed. Emitted once per trip-day.
- **active**: first sight in the feed; records the activation time and the
  delay (`activation - first_dep`).

Two consequences:

- The server keeps polling the feed continuously (one request serves every
  trip and keeps replay history complete); what is gated by schedule is
  per-trip alerting, not the upstream fetch.
- Direct-mode `skt watch` becomes cheap to leave running: it fetches the
  trip details once, sleeps until arm time with a countdown, then polls as
  today. `-n/--no-wait` skips the sleep and behaves exactly like the old
  command.

### Control API (keys and budgets)

Keys are runtime data in an `api_keys` table; env vars only seed the first
key on initial startup:

```sql
CREATE TABLE api_keys (
    id INTEGER PRIMARY KEY,
    provider TEXT NOT NULL,        -- 'rest' | 'gtfs'
    label TEXT,                    -- e.g. "miku", "friend"
    key TEXT NOT NULL,             -- the Trafiklab key value
    limit_30d INTEGER              -- max requests in rolling last 30 days;
                                   -- NULL = no local limit (track only)
);
```

- `GET /keys` lists keys per provider (values masked as `ab12...ef34`) with
  monthly usage vs budget and which one is currently active.
- `POST /keys` adds a key (`{provider, label?, key, limit_30d?}`);
  `DELETE /keys/{id}` removes one. Deleting the last key of a provider
  disables that upstream until a new key is added.

Key selection (failover): each upstream call uses the first key in list
order whose rolling 30-day window is not full; keys without a local limit
never fill up locally. When the active key fills its window, the next call
switches to the following key and announces it with one log line + SSE
event. Only when all keys of a provider are full do calls suspend until
requests age out of the window. This lets a friend's Trafiklab account
absorb overflow automatically.

### Future: self-service user tokens (beyond M1)

Direction recorded for later milestones: users generate their own access
tokens on the `skt-api` server and consume data from it, instead of holding
Trafiklab credentials directly. The server then owns all upstream keys and
budgets; clients only ever talk to our API.

- Token issuance lives in the control API (M3 era), guarded by auth.
- Tokens are per user, revocable via `DELETE /tokens/{id}`.
- Every token-authenticated request flows through the same key pool, so
  usage accounting and failover apply unchanged.
- User authentication itself is deferred beyond M1; until then the server
  assumes a trusted LAN (like chatui).

### Request accounting and adaptive polling

Every outbound upstream request (REST call or feed fetch) bumps that key's
daily counter through one shared helper, so no code path forgets to count.
Trafiklab measures usage over the rolling last 30 days, so the effective
figure per key is a sum over its last 30 daily rows:

```sql
CREATE TABLE usage (
    key_id INTEGER NOT NULL,  -- references api_keys.id
    day TEXT NOT NULL,        -- 'YYYY-MM-DD', local time
    count INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (key_id, day)
);
```

- Usage is shown per key in `GET /keys` as rolling last-30-days vs limit;
  no separate usage endpoint.
- Trafiklab's own dashboard counters update slowly; our local count is the
  authoritative one for failover and suspension. If we have made N
  requests, N has really happened regardless of what their counter shows.
- When all keys of a provider are full, upstream calls for that provider
  suspend (poller stops, proxy answers with an error) until requests age out
  of the window or a new key is added.

Adaptive polling keeps the monthly count low without dropping history:
while any saved trip is armed/active poll every `POLL_INTERVAL` (10 s),
otherwise every `POLL_INTERVAL_IDLE` (300 s). A flat 10 s poll would be
about 2.6 million feed requests per month, far beyond a free tier; idle
polling cuts that by a large factor during quiet hours at the cost of
coarser history then.

Rate limits: Bronze allows 25 calls per minute on Trafiklab Realtime APIs,
so the same shared helper also enforces a per-provider sliding-window
cap of `RATE_LIMIT_*_PER_MIN` (default 25 each). A poll cycle that cannot
fit inside the cap is simply skipped; REST proxy requests wait briefly for
a slot and fail with a clear error if none frees up.

Budget math at Bronze GTFS Sweden 3 Realtime (30,000 per rolling 30 days,
about 1,000/day): idle polling at 300 s costs ~288 requests/day; each
watched trip's armed window (~35 min at 10 s) costs ~210. One key therefore
sustains roughly one to two actively watched trips per day; more keys, a
larger active interval, or a longer idle interval buy more capacity.
REST (100,000/30d) is user-initiated and TTL cached, so it has plenty of
headroom.

### API surface (v1)

| Endpoint                                      | Description                                                   |
| --------------------------------------------- | ------------------------------------------------------------- |
| `GET /version`                                | Version info (chatui pattern)                                 |
| `GET /api/v1/trips/{trip_id}/position`        | Latest cached position, 404 if not in feed                    |
| `GET /api/v1/trips/{trip_id}/status`          | Watch state (waiting/armed/late/active), scheduled departure, delay |
| `GET /api/v1/stream?trips=a,b,c`              | SSE: position updates + state events (armed, late, active)    |
| `GET /api/v1/stops/search?q=...`              | Trafiklab stop search (TTL cached)                            |
| `GET /api/v1/stops/{stop_id}/departures`      | Departure board (TTL cached)                                  |
| `GET /api/v1/trips/{trip_id}?date=yyyy-MM-dd` | Trip details, all stops (upserts into trips table)           |
| `GET /api/v1/keys[?provider=rest\|gtfs]`    | Keys (masked) with monthly usage, budget, active flag       |
| `POST /api/v1/keys`                         | Add a key {provider, label?, key, budget_monthly?}          |
| `DELETE /api/v1/keys/{id}`                  | Remove a key                                                |
| `GET /api/v1/trips/{trip_id}/history?start=&end=` | Stored position history for one trip            |
| `GET /api/v1/history?start=&end=[&trips=a,b]`      | All stored positions in a window (map replay)   |

- SSE via the axum `sse` feature. Each handler subscribes to the broadcast
  channel and filters events down to the requested trip IDs.
- REST endpoints proxy Trafiklab with a short in-memory TTL cache (30-60 s)
  so multiple clients share one upstream call; this also protects the
  bronze tier rate limit.

### CLI changes (proxy-only)

From `skt` 0.5.0 every command talks to a running `skt-api` server; the
CLI no longer communicates with Trafiklab / Samtrafiken directly. The API
key env vars are read by the server only (first-start seeding of the key
pool); the CLI needs just `-u/--url` or `SKT_API_URL`
(default `http://127.0.0.1:8080`).

- `watch` becomes a live board. It subscribes to
  `/api/v1/stream?trips=...`, keeps one panel per trip and redraws on SSE
  events plus a 1 s tick: watch state (waiting/armed/late/active), the
  scheduled departure, position/speed of a moving bus, and delay vs
  schedule. Accepts several trip IDs (`skt watch 1234... 5678...`). The
  old `-i/--interval` flag goes away; the server drives cadence via SSE.
- New management commands against `/api/v1/keys`: `skt keys` lists all
  keys with usage vs budget and the active flag; `skt add-key <gtfs|rest>
  <value> [--label name] [--budget n]`; `skt rm-key <id>`.
- `departures`, `search`, `trip`, `route`: unchanged UX, now calling the
  matching v1 endpoints unconditionally (what proxy mode already did).
- Deferred: a `replay` command that fetches stored positions for a trip
  and time window and plays them back at a speed multiplier; history
  endpoints are exercised with curl in the meantime.

Breaking note: dropping direct mode means `skt` requires a running server
and ignores the API key env vars. Per this project's tag convention,
breaking CLI changes on 0.x get a minor bump, so `skt` moves from 0.4.x
to 0.5.0.

Implementation note: fetch/render split stays as built (plain data
structs in `skt-core`, colored rendering in the CLI). The watch board is
a terminal redraw over SSE events; no extra TUI dependency.

### Config (environment / .env)

| Variable                   | Default     | Purpose                       |
| -------------------------- | ----------- | ----------------------------- |
| `SKANETRAFIK_API_KEY_GTFS` | (optional)  | GTFS key bootstrap; DB and control API override |
| `SKANETRAFIK_API_KEY_REST` | (optional)  | REST key bootstrap; DB and control API override |
| `HOST`                     | `127.0.0.1` | Bind address                  |
| `PORT`                     | `8080`      | Bind port                     |
| `HOST_ALL`                 | `false`     | Bind 0.0.0.0 (chatui pattern) |
| `POLL_INTERVAL`            | `10`        | Feed poll seconds while trips are being watched (armed/late) |
| `POLL_INTERVAL_IDLE`       | `300`       | Feed poll seconds when nothing is armed or late |
| `RATE_LIMIT_GTFS_PER_MIN`  | planned     | Max GTFS requests/min (Bronze cap); not enforced yet |
| `RATE_LIMIT_REST_PER_MIN`  | planned     | Max REST requests/min (Bronze cap); not enforced yet |
| (WATCH_WINDOW)             | `30`        | Minutes before departure to arm watching; constant in watcher.rs |
| (LATE_GRACE)               | `60`        | Seconds after scheduled dep before late alert; constant in watcher.rs |
| `SKT_API_URL`              | 127.0.0.1:8080 | Base URL of skt-api for the CLI   |
| `DATABASE_URL`             | next to exe | SQLite file (chatui pattern)  |

`SKANETRAFIK_API_KEY_*` seeds the key pool when the server starts for
the first time; all other variables are `skt-api` configuration. Only
`SKT_API_URL` is read by the CLI.

## Dependencies

Add to `api`:

- `axum = "0.8"` (SSE is built in, no extra feature)
- `tower-http = { version = "0.6", features = ["cors", "fs"] }` (cors now,
  fs for serving the built web frontend later)
- `thiserror = "2"`, `tracing` + `tracing-subscriber`, `dotenvy`
- `sqlx = { version = "0.8", features = ["runtime-tokio", "sqlite",
  "migrate", "chrono"] }`

Keep: `reqwest`, `serde`, `serde_json`, `chrono`, `flate2`, `tokio`.

`cli` keeps `clap`, `colored` and its direct-API code; proxy mode adds HTTP
calls to the server (still uses `reqwest`). No database dependency in the
CLI: history is only reachable through the API.

SQLite lives in `api/` only. The DB file defaults to next to the
executable, overridable via `DATABASE_URL`, same pattern as chatui.

## Milestones

- **M1: Server core.** Workspace restructure (`core/` + `api/` +
  `cli/`), axum app with graceful shutdown, poller + cache, `/version`,
  position endpoint, SSE stream, REST proxy endpoints (stop search,
  departures, trip details) with TTL caching, and proxy mode for all CLI
  commands. Done: `skt` bumped to 0.4.0; `skt-api` and `skt-core` start at
  0.1.0.
- **M2: Persistence and replay.** SQLite pool + migrations,
  positions history writes per poll (kept indefinitely), trips upsert with
  first_dep via the trip details endpoint, `/trips/{id}/history` and
  `/history` endpoints. Done in `skt-api` 0.1.1 / `skt-core` 0.1.1; the
  `skt replay` command is deferred (see CLI changes). Validated live: ~10k
  rows across 10 polls, trip upsert with route and first_dep.
- **M3: Watching and control.** Schedule-aware watcher with status endpoint
  and SSE state events, adaptive polling, api_keys + usage tables with
  multi-key failover, key management endpoints, CLI key commands. Done in
  `skt-api` 0.1.2: waiting/armed/late/active machine over stored trips,
  `/trips/{id}/status`, SSE `state` events, adaptive poll (hot while armed or
  late), key pool with rolling-30-day usage and failover, GET/POST/DELETE
  `/keys`. Validated live: late/armed/active states via `/status`, SSE state
  event captured, failover exercised on a scratch DB (a key at its limit was
  switched out for the overflow key). Per-minute rate limiting is not
  implemented yet
  (the current poll cadence stays well under 25/min).
- Note: WATCH_WINDOW and LATE_GRACE are constants in `api/src/watcher.rs`
  (30 min / 60 s), not env vars for now.
- **M4: CLI management and live watch.** Proxy-only CLI (direct Trafiklab
  mode removed), key management commands (`keys`, `add-key`, `rm-key`),
  and `watch` rewritten as a multi-trip, SSE-driven live board. Bumps
  `skt` to 0.5.0; the server is unchanged unless a fix turns up. Done in
  `skt` 0.5.0: direct Trafiklab mode removed from the CLI (every command
  hits the running server), URL via `-u` / `SKT_API_URL`, watch board shows
  state, departure and live position per trip over SSE with a one-second
  tick, key CRUD against `/api/v1/keys`. Validated live: waiting/late/active
  panels, positions with speed and vehicle id, add/list/remove on a scratch
  instance.
- **M5: Web frontend.** `web/` Vite + React + TS scaffold mirroring
  chatui/web. Map page using Leaflet with OpenStreetMap tiles (no API key
  needed), live bus markers fed by the SSE stream, trip list sidebar, and a
  replay mode that animates stored positions at a speed multiplier.

## Open questions

1. Resolved: three-crate workspace `core/` + `api/` + `cli/`, shared
   protocol/client code in `skt-core`.
2. Version bump 0.3.0 to 0.4.0 for M1, since the CLI gains a new mode and
   a new companion binary.
3. Schedule gating scope: server keeps polling the feed at all times (10 s
   while a trip is armed/active, 300 s otherwise) so replay history stays
   complete; direct-mode CLI waits until arm time. Defaults: arm 30 minutes
   before, declare late 60 seconds after scheduled departure.
4. Bronze numbers confirmed: REST 100,000/30d at 25/min; GTFS Sweden 3
   Realtime 30,000/30d (its per-minute cap is not stated, assumed 25/min).
   Does the feed have its own per-minute limit?
5. Control endpoints have no auth, like chatui (personal LAN tool). Add an
   optional ADMIN_TOKEN bearer guard if you ever expose it beyond that?
