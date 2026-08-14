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
