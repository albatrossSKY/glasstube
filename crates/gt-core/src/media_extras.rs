use serde::{Deserialize, Serialize};

/// A single timed word inside a karaoke/enhanced LRC lyric line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricWord {
    pub text: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

/// A timed or untimed lyric line, optionally enriched with word-level timing and romanization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricLine {
    pub start_ms: u64,
    pub end_ms: Option<u64>,
    pub text: String,
    pub words: Vec<LyricWord>,
    /// Live Romaji (Japanese) or Revised Romanization (Korean) when non-Latin text is detected.
    pub romanized: Option<String>,
    pub translated: Option<String>,
}

/// Complete lyrics payload for a track from Custom SQLite, LRCLIB, or official YouTube Music.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricsDocument {
    pub video_id: String,
    pub source: String,
    pub synced: bool,
    pub is_instrumental: bool,
    pub lines: Vec<LyricLine>,
    pub raw_lrc: Option<String>,
}

impl LyricsDocument {
    /// Returns the index of the active lyric line for `position_ms`.
    pub fn active_line_index(&self, position_ms: u64) -> Option<usize> {
        if !self.synced || self.lines.is_empty() {
            return None;
        }
        let mut active = None;
        for (idx, line) in self.lines.iter().enumerate() {
            if position_ms >= line.start_ms {
                active = Some(idx);
            } else {
                break;
            }
        }
        active
    }
}

/// SponsorBlock segment categories relevant to YouTube Music & music videos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SponsorCategory {
    MusicOfftopic,
    Intro,
    Outro,
    Sponsor,
    SelfPromo,
    Interaction,
    Preview,
    Filler,
}

impl SponsorCategory {
    pub fn label(self) -> &'static str {
        match self {
            SponsorCategory::MusicOfftopic => "Non-Music Section",
            SponsorCategory::Intro => "Intro / Intermission",
            SponsorCategory::Outro => "Endcards / Credits",
            SponsorCategory::Sponsor => "Sponsor",
            SponsorCategory::SelfPromo => "Self-Promotion",
            SponsorCategory::Interaction => "Interaction Reminder",
            SponsorCategory::Preview => "Preview / Recap",
            SponsorCategory::Filler => "Filler",
        }
    }

    /// Signature SponsorBlock scrub-bar overlay RGB color (`0.0..=1.0`).
    pub fn color_rgb(self) -> [f32; 3] {
        match self {
            SponsorCategory::MusicOfftopic => [1.0, 0.60, 0.0],
            SponsorCategory::Intro => [0.0, 1.0, 1.0],
            SponsorCategory::Outro => [0.01, 0.01, 0.93],
            SponsorCategory::Sponsor => [0.0, 0.83, 0.0],
            SponsorCategory::SelfPromo => [1.0, 1.0, 0.0],
            SponsorCategory::Interaction => [0.80, 0.0, 1.0],
            SponsorCategory::Preview => [0.0, 0.56, 0.84],
            SponsorCategory::Filler => [0.45, 0.0, 1.0],
        }
    }

    pub fn from_api_str(s: &str) -> Option<Self> {
        match s {
            "music_offtopic" => Some(Self::MusicOfftopic),
            "intro" => Some(Self::Intro),
            "outro" => Some(Self::Outro),
            "sponsor" => Some(Self::Sponsor),
            "selfpromo" => Some(Self::SelfPromo),
            "interaction" => Some(Self::Interaction),
            "preview" => Some(Self::Preview),
            "filler" => Some(Self::Filler),
            _ => None,
        }
    }
}

/// A single SponsorBlock skip segment on a track/video timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SponsorSegment {
    pub uuid: String,
    pub category: SponsorCategory,
    pub start_ms: u64,
    pub end_ms: u64,
}

/// Chapter timestamp parsed from a YouTube DJ mix, live set, or podcast description.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackChapter {
    pub title: String,
    pub start_ms: u64,
    pub end_ms: Option<u64>,
}

/// A YouTube community comment displayed in the optional Comments drawer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackComment {
    pub author: String,
    pub text: String,
    pub published: String,
    pub likes: String,
}

/// Return YouTube Dislike engagement metrics for a track/video.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DislikeStats {
    pub likes: u64,
    pub dislikes: u64,
    pub rating: f32,
    pub view_count: u64,
}

/// Toggle between studio Audio artwork view and synced Music Video playback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MediaMode {
    #[default]
    Audio,
    Video,
}

/// Selectable progressive or video-only stream variant for Music Video mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoVariant {
    pub itag: u32,
    pub url: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub quality_label: String,
    pub mime_type: String,
}

/// A decoded RGBA video frame ready for direct upload into a `rust-glass` GPU texture.
#[derive(Clone)]
pub struct VideoFramePayload {
    pub video_id: String,
    pub width: u32,
    pub height: u32,
    pub pts_ms: u64,
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for VideoFramePayload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoFramePayload")
            .field("video_id", &self.video_id)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("pts_ms", &self.pts_ms)
            .finish()
    }
}

/// Real-time FFT frequency spectrum, waveform, beat detector, and live BPM emitted by `gt-audio`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AudioTelemetry {
    /// 32 perceptually spaced logarithmic FFT frequency bands (`0.0..=1.0`).
    pub bands: [f32; 32],
    /// High-resolution 64 perceptually spaced logarithmic FFT bands (`0.0..=1.0`).
    pub bands_64: [f32; 64],
    /// 64 downsampled time-domain waveform points (`-1.0..=1.0`).
    pub waveform: [f32; 64],
    /// High-resolution 256 time-domain waveform points (`-1.0..=1.0`).
    pub waveform_256: [f32; 256],
    pub rms_left: f32,
    pub rms_right: f32,
    pub peak_energy: f32,
    /// Smoothed sub-bass / low frequency energy (`0.0..=1.0`).
    pub bass: f32,
    /// Smoothed midrange energy (`0.0..=1.0`).
    pub mids: f32,
    /// Smoothed high frequency energy (`0.0..=1.0`).
    pub treble: f32,
    /// Real-time spectral-flux beat transient pulse (`0.0..=1.0`, peaks sharply on kick/snare hits).
    pub beat_energy: f32,
    /// Live rolling BPM estimate (`60.0..=200.0`, or `0.0` when idle/not yet locked).
    pub estimated_bpm: f32,
}

impl Default for AudioTelemetry {
    fn default() -> Self {
        Self {
            bands: [0.0; 32],
            bands_64: [0.0; 64],
            waveform: [0.0; 64],
            waveform_256: [0.0; 256],
            rms_left: 0.0,
            rms_right: 0.0,
            peak_energy: 0.0,
            bass: 0.0,
            mids: 0.0,
            treble: 0.0,
            beat_energy: 0.0,
            estimated_bpm: 0.0,
        }
    }
}

/// Selectable inline GPU visualizer preset in the Immersive Now Playing view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum VisualizerMode {
    #[default]
    SpectrumBars,
    Oscilloscope,
    CircularHalo,
    AuroraRibbons,
    AmbientPulse,
    Off,
}

impl VisualizerMode {
    pub const ALL: [VisualizerMode; 6] = [
        VisualizerMode::SpectrumBars,
        VisualizerMode::Oscilloscope,
        VisualizerMode::CircularHalo,
        VisualizerMode::AuroraRibbons,
        VisualizerMode::AmbientPulse,
        VisualizerMode::Off,
    ];

    pub fn label(self) -> &'static str {
        match self {
            VisualizerMode::SpectrumBars => "Spectrum",
            VisualizerMode::Oscilloscope => "Waveform",
            VisualizerMode::CircularHalo => "Album Halo",
            VisualizerMode::AuroraRibbons => "Aurora",
            VisualizerMode::AmbientPulse => "Ambient",
            VisualizerMode::Off => "Off",
        }
    }
}

/// Color harmonization mode for the full-screen Visualizer Studio shaders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VisualizerColorMode {
    /// Each preset's signature hand-crafted palette.
    #[default]
    PresetDefault,
    /// Dynamically synchronized to the active album cover's extracted palette.
    AlbumArtSync,
    /// High-contrast cyan / magenta / electric violet neon spectrum.
    NeonCyber,
    /// Molten amber / crimson / solar gold spectrum.
    SolarGold,
    /// Deep sapphire / arctic cyan / frost white spectrum.
    ArcticIce,
}

impl VisualizerColorMode {
    pub const ALL: [VisualizerColorMode; 5] = [
        VisualizerColorMode::PresetDefault,
        VisualizerColorMode::AlbumArtSync,
        VisualizerColorMode::NeonCyber,
        VisualizerColorMode::SolarGold,
        VisualizerColorMode::ArcticIce,
    ];

    pub fn label(self) -> &'static str {
        match self {
            VisualizerColorMode::PresetDefault => "Preset",
            VisualizerColorMode::AlbumArtSync => "Album Art",
            VisualizerColorMode::NeonCyber => "Neon",
            VisualizerColorMode::SolarGold => "Solar",
            VisualizerColorMode::ArcticIce => "Arctic",
        }
    }
}

/// Live real-time parameter controls driving every preset in Visualizer Studio (`gt-visualizer`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VisualizerParams {
    /// Optical ping-pong trail persistence (`0.0` crisp .. `0.97` deep dream trails).
    pub feedback_decay: f32,
    /// Vortex core pinch / 3D corridor depth taper (`0.0..=1.0`).
    pub vortex_taper: f32,
    /// Rotational symmetry folds / fractal complexity (`1.0..=12.0`).
    pub folds: f32,
    /// Live audio waveform & spectrum displacement height (`0.0..=2.0`).
    pub waveform_displacement: f32,
    /// Spatial ring count, history span, or ribbon spread (`0.2..=2.0`).
    pub spread: f32,
    /// Filament, trace, or contour thickness (`0.25..=2.5`).
    pub line_width: f32,
    /// Optical bloom / halo glow intensity (`0.0..=2.0`).
    pub halo: f32,
    /// Temporal flow / travel speed (`0.1..=2.5`).
    pub speed: f32,
    /// Spectral-flux beat zoom & shockwave reactivity (`0.0..=2.0`).
    pub beat_reactivity: f32,
    pub color_mode: VisualizerColorMode,
}

impl Default for VisualizerParams {
    fn default() -> Self {
        Self {
            feedback_decay: 0.86,
            vortex_taper: 0.55,
            folds: 5.0,
            waveform_displacement: 1.0,
            spread: 1.0,
            line_width: 1.0,
            halo: 1.15,
            speed: 1.0,
            beat_reactivity: 1.1,
            color_mode: VisualizerColorMode::PresetDefault,
        }
    }
}

/// A user-saved custom preset in Visualizer Studio persisted in `config.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedVisualizerPreset {
    pub name: String,
    pub base_preset_id: String,
    pub params: VisualizerParams,
}
