-- Milestone 11: Per-device AutoEq/Sound Lab profiles, podcast/DJ mix resume positions,
-- and cached BPM/Camelot musical analysis for instant Auto-DJ Harmonic Queue Sort.

CREATE TABLE IF NOT EXISTS device_sound_profiles (
    device_name TEXT PRIMARY KEY NOT NULL,
    profile_json TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS resume_positions (
    video_id TEXT PRIMARY KEY NOT NULL,
    position_ms INTEGER NOT NULL,
    duration_ms INTEGER NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS track_analyses (
    video_id TEXT PRIMARY KEY NOT NULL,
    bpm REAL,
    camelot_key TEXT,
    musical_key TEXT,
    energy REAL NOT NULL,
    updated_at TEXT NOT NULL
);
