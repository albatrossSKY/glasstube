-- Milestone 12: Cached Artist Release Radar shelf (6-hour TTL for instant Home/Explore startup).

CREATE TABLE IF NOT EXISTS release_radar_cache (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    payload_json TEXT NOT NULL,
    fetched_at_epoch INTEGER NOT NULL
);
