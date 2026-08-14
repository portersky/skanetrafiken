-- Per-minute rate limits on top of the rolling 30-day budgets: keys can be
-- capped against upstream (Trafiklab) rate windows, and usage is kept as a
-- per-minute series so remaining budget can be shown for the current minute.
ALTER TABLE api_keys ADD COLUMN limit_per_min INTEGER;

CREATE TABLE key_usage_series (
    key_id INTEGER NOT NULL,          -- references api_keys.id
    minute_ts INTEGER NOT NULL,       -- unix seconds, truncated to UTC minute
    count INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (key_id, minute_ts)
);
