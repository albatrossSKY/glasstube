use serde::{Deserialize, Serialize};

/// Preferred streaming quality target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AudioQuality {
    /// Opus 251 (~160 kbps VBR) or AAC 141 (~256 kbps Premium) — highest available from YTM.
    #[default]
    High,
    /// Medium bitrate for metered connections.
    Medium,
    /// Low bitrate data-saver mode.
    Low,
}

impl AudioQuality {
    pub fn label(self) -> &'static str {
        match self {
            AudioQuality::High => "High (Opus / 256k AAC)",
            AudioQuality::Medium => "Medium (128 kbps)",
            AudioQuality::Low => "Low (Data Saver)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistRef {
    pub name: String,
    pub browse_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumRef {
    pub title: String,
    pub browse_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub video_id: String,
    pub title: String,
    pub artists: Vec<ArtistRef>,
    pub album: Option<AlbumRef>,
    pub duration_ms: Option<u64>,
    pub thumbnail_url: Option<String>,
    pub is_explicit: bool,
    pub is_video: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistSummary {
    pub playlist_id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub track_count: Option<u32>,
    pub thumbnail_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PlaybackStatus {
    #[default]
    Idle,
    Buffering,
    Playing,
    Paused,
}

/// Real-time signal path info displayed in the player bar badge (expanded in Milestones 3 & 5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignalPathInfo {
    pub source_label: String,
    pub codec: String,
    pub sample_rate_hz: u32,
    pub bit_depth: Option<u16>,
    pub bitrate_kbps: Option<u32>,
    pub bit_perfect_intact: bool,
}

impl Default for SignalPathInfo {
    fn default() -> Self {
        Self {
            source_label: "Idle".to_string(),
            codec: "Ready".to_string(),
            sample_rate_hz: 48_000,
            bit_depth: None,
            bitrate_kbps: None,
            bit_perfect_intact: false,
        }
    }
}
