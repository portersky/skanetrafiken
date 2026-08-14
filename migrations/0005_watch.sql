-- Opt-in watching: a stored trip is only evaluated by the schedule watcher
-- while watched = 1. Existing rows start unwatched (clean slate).
ALTER TABLE trips ADD COLUMN watched INTEGER NOT NULL DEFAULT 0;

-- Last scheduled departure of the day, used to auto-complete a watch after
-- the trip has finished (plus grace). NULL for rows predating this column.
ALTER TABLE trips ADD COLUMN last_dep TEXT;
