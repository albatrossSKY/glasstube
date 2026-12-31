use serde::{Deserialize, Serialize};

use crate::{BitPerfectStatus, MediaItem, PlaybackStatus, SignalPathInfo};

/// Repeat mode for the playback queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

impl RepeatMode {
    pub fn cycle(self) -> Self {
        match self {
            RepeatMode::Off => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::Off,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            RepeatMode::Off => "Repeat Off",
            RepeatMode::All => "Repeat All",
            RepeatMode::One => "Repeat One",
        }
    }
}

/// YouTube Music "Up Next" queue radio tuning chip (`All`, `Familiar`, `Discover`, `Deep Cuts`, etc.).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RadioChip {
    pub label: String,
    pub params: Option<String>,
    pub is_selected: bool,
}

/// A unique entry inside the active playback queue (supports duplicate tracks cleanly).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueItem {
    pub queue_id: u64,
    pub item: MediaItem,
}

/// Complete playback queue snapshot pushed from the backend runtime to the UI.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueState {
    pub items: Vec<QueueItem>,
    pub current_index: Option<usize>,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub autoplay: bool,
    pub radio_chips: Vec<RadioChip>,
    pub active_radio_params: Option<String>,
    pub sleep_timer_remaining_secs: Option<u64>,
}

impl QueueState {
    pub fn current_item(&self) -> Option<&QueueItem> {
        self.current_index.and_then(|idx| self.items.get(idx))
    }

    pub fn next_index(&self) -> Option<usize> {
        let cur = self.current_index?;
        if self.items.is_empty() {
            return None;
        }
        match self.repeat {
            RepeatMode::One => Some(cur),
            RepeatMode::All => Some((cur + 1) % self.items.len()),
            RepeatMode::Off => {
                if cur + 1 < self.items.len() {
                    Some(cur + 1)
                } else {
                    None
                }
            }
        }
    }
}

/// Audio codec detected by the resolver / decoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AudioCodec {
    Aac,
    Opus,
    Flac,
    Alac,
    Mp3,
    Vorbis,
    Pcm,
    #[default]
    Unknown,
}

impl AudioCodec {
    pub fn label(self) -> &'static str {
        match self {
            AudioCodec::Aac => "AAC",
            AudioCodec::Opus => "Opus",
            AudioCodec::Flac => "FLAC",
            AudioCodec::Alac => "ALAC",
            AudioCodec::Mp3 => "MP3",
            AudioCodec::Vorbis => "Vorbis",
            AudioCodec::Pcm => "PCM",
            AudioCodec::Unknown => "Audio",
        }
    }

    /// Container extension hint for `symphonia` probing.
    pub fn container_hint(self) -> &'static str {
        match self {
            AudioCodec::Aac | AudioCodec::Alac => "m4a",
            AudioCodec::Opus => "webm",
            AudioCodec::Flac => "flac",
            AudioCodec::Mp3 => "mp3",
            AudioCodec::Vorbis => "ogg",
            AudioCodec::Pcm => "wav",
            AudioCodec::Unknown => "m4a",
        }
    }
}

/// Direct playable audio stream resolved from YouTube Music.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResolvedStream {
    pub video_id: String,
    pub url: String,
    pub mime_type: String,
    pub codec: AudioCodec,
    pub itag: u32,
    pub bitrate_bps: u32,
    pub sample_rate_hz: u32,
    pub bit_depth: Option<u16>,
    pub channels: u16,
    pub content_length: Option<u64>,
    pub duration_ms: Option<u64>,
    /// Optional local file path (for Local Library, Smart Hybrid FLAC Match, or Offline Cache).
    pub local_file_path: Option<String>,
    /// YouTube loudness normalization offset (`playerConfig.audioConfig.loudnessDb`).
    pub loudness_db: Option<f32>,
    /// Unix timestamp (seconds) when the signed media URL expires.
    pub expires_at_epoch: Option<i64>,
    pub playback_tracking_url: Option<String>,
    pub watchtime_tracking_url: Option<String>,
    /// Name of the resolver backend that succeeded (e.g. `InnerTube/ANDROID_VR`, `yt-dlp`).
    pub resolver_source: String,
}

impl ResolvedStream {
    /// Returns true if the resolved URL is expired or within 5 minutes of expiry.
    pub fn is_near_expiry(&self, now_epoch_secs: i64) -> bool {
        self.expires_at_epoch
            .is_some_and(|exp| exp.saturating_sub(now_epoch_secs) < 300)
    }

    /// Computes linear gain factor for loudness normalization (target ~`-14 LUFS`, `0 dB` in YTM scale).
    pub fn loudness_gain(&self) -> f32 {
        match self.loudness_db {
            Some(db) if db.is_finite() => {
                // YTM reports positive loudnessDb when a track is louder than target; attenuate gently.
                let gain_db = (-db).clamp(-12.0, 6.0);
                10.0_f32.powf(gain_db / 20.0)
            }
            _ => 1.0,
        }
    }
}

/// Real-time playback state snapshot reported from the audio engine to the UI.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PlaybackSnapshot {
    pub status: PlaybackStatus,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub buffered_fraction: f32,
    pub muted: bool,
    pub loudness_db: Option<f32>,
    pub output_device: Option<String>,
    pub resolver_source: Option<String>,
    pub bit_perfect_status: BitPerfectStatus,
    pub signal_path: SignalPathInfo,
    /// Optional A–B section loop start marker (ms).
    pub ab_loop_start_ms: Option<u64>,
    /// Optional A–B section loop end marker (ms).
    pub ab_loop_end_ms: Option<u64>,
    /// Last actionable stream/playback error message (cleared automatically when playback recovers).
    pub last_error: Option<String>,
}

/// Result of querying YouTube Music's `/next` endpoint for an Up Next / Radio queue.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchPlaylist {
    pub tracks: Vec<MediaItem>,
    pub chips: Vec<RadioChip>,
    pub playlist_id: Option<String>,
    pub continuation: Option<String>,
}
