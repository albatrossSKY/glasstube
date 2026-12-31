use serde::{Deserialize, Serialize};

use crate::{AudioCodec, MediaItem, MediaKind};

/// A locally indexed audio file (FLAC, ALAC, WAV, AIFF, MP3, M4A, OGG, Opus).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalTrack {
    pub path: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_ms: u64,
    pub codec: AudioCodec,
    pub sample_rate_hz: u32,
    pub bit_depth: Option<u16>,
    pub bitrate_kbps: Option<u32>,
    pub channels: u16,
    pub file_size_bytes: u64,
    pub is_lossless: bool,
    pub modified_epoch: i64,
}

impl LocalTrack {
    /// Converts a local file into a unified `MediaItem` for playback, queue, and Library UI.
    pub fn to_media_item(&self) -> MediaItem {
        let dur_secs = self.duration_ms / 1000;
        let dur_text =
            (self.duration_ms > 0).then(|| format!("{}:{:02}", dur_secs / 60, dur_secs % 60));
        let fmt_tag = match (self.is_lossless, self.bit_depth) {
            (true, Some(bd)) => format!(
                "{} {bd}-bit/{:.1}kHz",
                self.codec.label(),
                self.sample_rate_hz as f32 / 1000.0
            ),
            _ => format!(
                "{} {:.1}kHz",
                self.codec.label(),
                self.sample_rate_hz as f32 / 1000.0
            ),
        };
        let subtitle = match &self.album {
            Some(alb) if !alb.is_empty() => format!("{} • {} • {fmt_tag}", self.artist, alb),
            _ => format!("{} • {fmt_tag}", self.artist),
        };
        MediaItem {
            kind: MediaKind::Song,
            title: self.title.clone(),
            subtitle,
            video_id: Some(format!("local:{}", self.path)),
            duration_text: dur_text,
            ..Default::default()
        }
    }
}

/// A cached/downloaded YouTube Music audio stream stored locally for zero-latency & offline playback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfflineCacheEntry {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub file_path: String,
    pub codec: AudioCodec,
    pub sample_rate_hz: u32,
    pub bitrate_bps: u32,
    pub size_bytes: u64,
    /// Pinned entries are explicit offline downloads exempt from automatic LRU eviction.
    pub pinned: bool,
    pub last_accessed_at: String,
}

impl OfflineCacheEntry {
    pub fn to_media_item(&self) -> MediaItem {
        MediaItem {
            kind: MediaKind::Song,
            title: self.title.clone(),
            subtitle: format!(
                "{} • Offline ({} {:.0}k)",
                self.artist,
                self.codec.label(),
                self.bitrate_bps as f32 / 1000.0
            ),
            video_id: Some(self.video_id.clone()),
            thumbnail_url: (!self.video_id.starts_with("local:"))
                .then(|| format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", self.video_id)),
            ..Default::default()
        }
    }
}

/// Aggregate disk usage metrics for the Offline Cache tab.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfflineCacheStats {
    pub total_entries: usize,
    pub pinned_entries: usize,
    pub total_bytes: u64,
    pub quota_bytes: u64,
}

/// Rule predicates supported by local SQLite-backed Smart Playlists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value")]
pub enum SmartPlaylistRule {
    LosslessOnly,
    MinSampleRateHz(u32),
    ArtistContains(String),
    TitleContains(String),
    PlayedWithinDays(u32),
    MinPlayCount(u32),
}

impl SmartPlaylistRule {
    pub fn describe(&self) -> String {
        match self {
            SmartPlaylistRule::LosslessOnly => "Lossless (FLAC/ALAC/WAV)".into(),
            SmartPlaylistRule::MinSampleRateHz(sr) => {
                format!("Sample Rate >= {:.1} kHz", *sr as f32 / 1000.0)
            }
            SmartPlaylistRule::ArtistContains(q) => format!("Artist contains \"{q}\""),
            SmartPlaylistRule::TitleContains(q) => format!("Title contains \"{q}\""),
            SmartPlaylistRule::PlayedWithinDays(d) => format!("Played in last {d} days"),
            SmartPlaylistRule::MinPlayCount(n) => format!("Played >= {n} times"),
        }
    }
}

/// A dynamic Smart Playlist evaluated live against local SQLite tables.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmartPlaylist {
    pub id: String,
    pub name: String,
    pub rules: Vec<SmartPlaylistRule>,
    pub matched_items: Vec<MediaItem>,
}

/// Built-in default Smart Playlists available out of the box.
pub fn default_smart_playlists() -> Vec<SmartPlaylist> {
    vec![
        SmartPlaylist {
            id: "builtin_hires".into(),
            name: "Hi-Res Lossless Collection".into(),
            rules: vec![
                SmartPlaylistRule::LosslessOnly,
                SmartPlaylistRule::MinSampleRateHz(48_000),
            ],
            matched_items: Vec::new(),
        },
        SmartPlaylist {
            id: "builtin_lossless".into(),
            name: "All Lossless Files".into(),
            rules: vec![SmartPlaylistRule::LosslessOnly],
            matched_items: Vec::new(),
        },
        SmartPlaylist {
            id: "builtin_recent_30d".into(),
            name: "Recently Played (30 Days)".into(),
            rules: vec![SmartPlaylistRule::PlayedWithinDays(30)],
            matched_items: Vec::new(),
        },
        SmartPlaylist {
            id: "builtin_most_played".into(),
            name: "Heavy Rotation (3+ Plays)".into(),
            rules: vec![SmartPlaylistRule::MinPlayCount(3)],
            matched_items: Vec::new(),
        },
    ]
}
