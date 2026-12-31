-- Milestone 18: Wake-Up Alarm schedules with smooth volume fade-in.
CREATE TABLE IF NOT EXISTS wake_alarms (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    label TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    hour INTEGER NOT NULL,
    minute INTEGER NOT NULL,
    days_mask INTEGER NOT NULL DEFAULT 31,
    source_kind TEXT NOT NULL DEFAULT 'playlist',
    source_id TEXT NOT NULL DEFAULT '',
    source_title TEXT NOT NULL DEFAULT '',
    fade_in_secs INTEGER NOT NULL DEFAULT 45,
    target_volume REAL NOT NULL DEFAULT 0.80,
    shuffle INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL
);
