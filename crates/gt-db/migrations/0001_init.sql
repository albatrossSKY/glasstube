-- GlassTube initial SQLite schema (Milestone 1)

CREATE TABLE IF NOT EXISTS kv_store (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS accounts (
    stable_id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    handle TEXT,
    email TEXT,
    avatar_url TEXT,
    auth_user TEXT NOT NULL,
    page_id TEXT,
    is_brand_account INTEGER NOT NULL DEFAULT 0,
    is_selected INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS search_history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    query TEXT NOT NULL UNIQUE,
    searched_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS track_overrides (
    video_id TEXT PRIMARY KEY NOT NULL,
    custom_title TEXT,
    custom_artist TEXT,
    custom_cover_path TEXT,
    trim_start_ms INTEGER,
    trim_end_ms INTEGER,
    volume_db REAL,
    eq_preset TEXT,
    speed REAL,
    reverb REAL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS listening_history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    video_id TEXT NOT NULL,
    title TEXT NOT NULL,
    artist TEXT NOT NULL,
    album TEXT,
    duration_ms INTEGER,
    played_ms INTEGER NOT NULL DEFAULT 0,
    played_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_listening_history_played_at
    ON listening_history (played_at DESC);

CREATE TABLE IF NOT EXISTS artwork_cache (
    url TEXT PRIMARY KEY NOT NULL,
    local_path TEXT NOT NULL,
    dominant_rgba INTEGER,
    secondary_rgba INTEGER,
    fetched_at TEXT NOT NULL,
    last_accessed_at TEXT NOT NULL
);
