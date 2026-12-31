-- GlassTube Milestone 6: Local Hi-Res Library, Offline Cache & Smart Playlists

CREATE TABLE IF NOT EXISTS local_tracks (
    path TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL,
    artist TEXT NOT NULL,
    album TEXT,
    duration_ms INTEGER NOT NULL DEFAULT 0,
    codec TEXT NOT NULL,
    sample_rate_hz INTEGER NOT NULL DEFAULT 44100,
    bit_depth INTEGER,
    bitrate_kbps INTEGER,
    channels INTEGER NOT NULL DEFAULT 2,
    file_size_bytes INTEGER NOT NULL DEFAULT 0,
    is_lossless INTEGER NOT NULL DEFAULT 0,
    modified_epoch INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_local_tracks_lossless
    ON local_tracks (is_lossless DESC, sample_rate_hz DESC);

CREATE TABLE IF NOT EXISTS offline_cache (
    video_id TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL,
    artist TEXT NOT NULL,
    file_path TEXT NOT NULL,
    codec TEXT NOT NULL,
    sample_rate_hz INTEGER NOT NULL DEFAULT 44100,
    bitrate_bps INTEGER NOT NULL DEFAULT 128000,
    size_bytes INTEGER NOT NULL DEFAULT 0,
    pinned INTEGER NOT NULL DEFAULT 0,
    last_accessed_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS smart_playlists (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    rules_json TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
