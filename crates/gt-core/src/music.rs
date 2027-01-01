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

/// Real-time signal path info displayed in the player bar badge and verified end-to-end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignalPathInfo {
    pub source_label: String,
    pub codec: String,
    pub sample_rate_hz: u32,
    pub bit_depth: Option<u16>,
    pub bitrate_kbps: Option<u32>,
    pub bit_perfect_intact: bool,
    /// Actual negotiated hardware output sample rate in Hz.
    #[serde(default)]
    pub output_sample_rate_hz: Option<u32>,
    /// Actual hardware output sample format label (e.g. `"F32"`, `"I32"`, `"I16"`).
    #[serde(default)]
    pub output_sample_format: Option<String>,
    /// Actual negotiated hardware output channel count (e.g. `2` for stereo, `1` for mono).
    #[serde(default)]
    pub output_channels: Option<u16>,
    /// True whenever sample-rate conversion or speed resampling is active (`step != 1.0`).
    #[serde(default)]
    pub resampling_active: bool,
    /// True whenever the Studio DSP chain is bypassed bit-for-bit.
    #[serde(default)]
    pub dsp_bypassed: bool,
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
            output_sample_rate_hz: None,
            output_sample_format: None,
            output_channels: None,
            resampling_active: false,
            dsp_bypassed: false,
        }
    }
}
