-- GlassTube Milestone 4: custom user-authored synced LRC lyrics

CREATE TABLE IF NOT EXISTS custom_lyrics (
    video_id TEXT PRIMARY KEY NOT NULL,
    lrc_text TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
