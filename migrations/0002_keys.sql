CREATE TABLE IF NOT EXISTS api_keys (
    id INTEGER PRIMARY KEY,
    provider TEXT NOT NULL,          -- 'rest' | 'gtfs'
    label TEXT,                      -- e.g. "miku", "friend"
    key TEXT NOT NULL,               -- the Trafiklab key value
    limit_30d INTEGER                -- max requests in rolling 30 days;
                                     -- NULL = no local limit (track only)
);

CREATE INDEX IF NOT EXISTS idx_api_keys_provider ON api_keys (provider);

CREATE TABLE IF NOT EXISTS usage (
    key_id INTEGER NOT NULL,         -- references api_keys.id
    day TEXT NOT NULL,               -- 'YYYY-MM-DD', local time
    count INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (key_id, day)
);
