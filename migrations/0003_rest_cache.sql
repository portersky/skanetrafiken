-- Full upstream responses from the Trafiklab REST proxy, one row per fetch.
-- Every successful proxied call (trip details, stop search, departures)
-- lands here so historical data can be retrieved after the fact. Kept
-- indefinitely, same as positions; there is no pruning.
CREATE TABLE rest_cache (
    path TEXT NOT NULL,            -- Trafiklab v1 path incl. query string
    fetched_at INTEGER NOT NULL,   -- unix seconds of the upstream fetch
    body TEXT NOT NULL             -- raw upstream JSON response
);

CREATE INDEX idx_rest_cache_path_time ON rest_cache (path, fetched_at);
CREATE INDEX idx_rest_cache_time ON rest_cache (fetched_at);
