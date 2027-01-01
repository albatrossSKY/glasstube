use serde::{Deserialize, Serialize};

/// Center frequencies (Hz) for the standard 10-band studio Graphic Equalizer.
pub const GRAPHIC_10_FREQS_HZ: [f32; 10] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];

/// Biquad filter shape for free Parametric Equalizer bands (up to 24 bands).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FilterKind {
    #[default]
    Peaking,
    LowShelf,
    HighShelf,
    LowPass,
    HighPass,
}

impl FilterKind {
    pub fn label(self) -> &'static str {
        match self {
            FilterKind::Peaking => "PK",
            FilterKind::LowShelf => "LSC",
            FilterKind::HighShelf => "HSC",
            FilterKind::LowPass => "LP",
            FilterKind::HighPass => "HP",
        }
    }

    pub fn cycle(self) -> Self {
        match self {
            FilterKind::Peaking => FilterKind::LowShelf,
            FilterKind::LowShelf => FilterKind::HighShelf,
            FilterKind::HighShelf => FilterKind::LowPass,
            FilterKind::LowPass => FilterKind::HighPass,
            FilterKind::HighPass => FilterKind::Peaking,
        }
    }
}

/// A single Parametric EQ filter band compatible with Equalizer APO, Peace, and AutoEq.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParametricBand {
    pub enabled: bool,
    pub kind: FilterKind,
    pub freq_hz: f32,
    pub gain_db: f32,
    pub q: f32,
}

impl Default for ParametricBand {
    fn default() -> Self {
        Self {
            enabled: true,
            kind: FilterKind::Peaking,
            freq_hz: 1000.0,
            gain_db: 0.0,
            q: 1.41,
        }
    }
}

/// Named Equalizer profile (Graphic, Parametric, APO import, or AutoEq headphone correction).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EqPreset {
    pub name: String,
    pub preamp_db: f32,
    pub bands: Vec<ParametricBand>,
}

/// Track-to-track transition mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AutoMixMode {
    Off,
    #[default]
    Crossfade,
    DjBassSwap,
}

impl AutoMixMode {
    pub const ALL: [AutoMixMode; 3] = [
        AutoMixMode::Off,
        AutoMixMode::Crossfade,
        AutoMixMode::DjBassSwap,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AutoMixMode::Off => "Gapless (Off)",
            AutoMixMode::Crossfade => "Smooth Crossfade",
            AutoMixMode::DjBassSwap => "DJ AutoMix (Bass Swap)",
        }
    }
}

/// Complete real-time Sound Lab DSP & Audio Engine state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundLabState {
    pub eq_enabled: bool,
    pub eq_preamp_db: f32,
    pub use_parametric: bool,
    pub graphic_10_gains: [f32; 10],
    pub parametric_bands: Vec<ParametricBand>,
    pub active_eq_preset: Option<String>,

    /// Playback speed multiplier (`0.50` slowed .. `2.00` sped up / nightcore).
    pub speed: f32,
    /// Independent pitch shift in semitones (`-6.0..=+6.0`, `0.0` = original pitch).
    pub pitch_semitones: f32,
    /// When `true`, tempo changes (`speed`) preserve original vocal/instrument pitch via WSOLA.
    pub preserve_pitch: bool,
    /// Real-time podcast/spoken-word silence compression/skipping.
    pub skip_silence: bool,
    /// RMS silence detection threshold in dBFS (`-60.0..=-20.0`, default `-38.0`).
    pub skip_silence_threshold_db: f32,
    /// Stereo reverb wet mix (`0.0` dry .. `1.0` full wet).
    pub reverb_mix: f32,
    /// Reverb room decay (`0.1` tight .. `0.98` hall).
    pub reverb_room: f32,
    /// Dedicated 100 Hz low-shelf bass boost (`0.0..=12.0` dB).
    pub bass_boost_db: f32,
    /// Headphone stereophonic crossfeed (`0.0..=1.0`).
    pub crossfeed: f32,
    /// Mid/Side center-channel vocal cut (`0.0..=1.0` Karaoke mode).
    pub vocal_remover: f32,

    pub automix_mode: AutoMixMode,
    /// Transition window in seconds (`4..=30`).
    pub automix_seconds: u8,
    pub bit_perfect: bool,
}

impl Default for SoundLabState {
    fn default() -> Self {
        Self {
            eq_enabled: false,
            eq_preamp_db: 0.0,
            use_parametric: false,
            graphic_10_gains: [0.0; 10],
            parametric_bands: vec![
                ParametricBand {
                    enabled: true,
                    kind: FilterKind::LowShelf,
                    freq_hz: 105.0,
                    gain_db: 0.0,
                    q: 0.71,
                },
                ParametricBand {
                    enabled: true,
                    kind: FilterKind::Peaking,
                    freq_hz: 1000.0,
                    gain_db: 0.0,
                    q: 1.41,
                },
                ParametricBand {
                    enabled: true,
                    kind: FilterKind::HighShelf,
                    freq_hz: 10_000.0,
                    gain_db: 0.0,
                    q: 0.71,
                },
            ],
            active_eq_preset: Some("Flat".into()),
            speed: 1.0,
            pitch_semitones: 0.0,
            preserve_pitch: false,
            skip_silence: false,
            skip_silence_threshold_db: -38.0,
            reverb_mix: 0.0,
            reverb_room: 0.76,
            bass_boost_db: 0.0,
            crossfeed: 0.0,
            vocal_remover: 0.0,
            automix_mode: AutoMixMode::Crossfade,
            automix_seconds: 8,
            bit_perfect: false,
        }
    }
}

impl SoundLabState {
    pub fn sanitize(&mut self) {
        self.eq_preamp_db = self.eq_preamp_db.clamp(-18.0, 12.0);
        for g in &mut self.graphic_10_gains {
            *g = g.clamp(-15.0, 15.0);
        }
        self.parametric_bands.truncate(24);
        for b in &mut self.parametric_bands {
            b.freq_hz = b.freq_hz.clamp(20.0, 20_000.0);
            b.gain_db = b.gain_db.clamp(-18.0, 18.0);
            b.q = b.q.clamp(0.1, 18.0);
        }
        self.speed = self.speed.clamp(0.50, 2.00);
        self.pitch_semitones = self.pitch_semitones.clamp(-6.0, 6.0);
        self.skip_silence_threshold_db = self.skip_silence_threshold_db.clamp(-60.0, -20.0);
        self.reverb_mix = self.reverb_mix.clamp(0.0, 1.0);
        self.reverb_room = self.reverb_room.clamp(0.10, 0.98);
        self.bass_boost_db = self.bass_boost_db.clamp(0.0, 12.0);
        self.crossfeed = self.crossfeed.clamp(0.0, 1.0);
        self.vocal_remover = self.vocal_remover.clamp(0.0, 1.0);
        self.automix_seconds = self.automix_seconds.clamp(4, 30);
    }

    /// Returns true if any audio-modifying effect is active (which Bit-Perfect mode bypasses).
    pub fn has_active_dsp(&self) -> bool {
        self.eq_enabled
            || (self.speed - 1.0).abs() > 0.005
            || self.pitch_semitones.abs() > 0.05
            || self.skip_silence
            || self.reverb_mix > 0.005
            || self.bass_boost_db > 0.05
            || self.crossfeed > 0.005
            || self.vocal_remover > 0.005
    }
}

/// Live Bit-Perfect Exclusive Output diagnostic status shown in Settings & Sound Lab.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BitPerfectStatus {
    pub requested: bool,
    pub intact: bool,
    pub reason: String,
}

/// Musical analysis metadata computed in the background for AutoMix & track badges.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackAnalysis {
    pub bpm: Option<f32>,
    pub camelot_key: Option<String>,
    pub musical_key: Option<String>,
    pub energy: f32,
}

/// Per-track persisted customization (trim points, volume offset, EQ/speed/reverb overrides).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackOverride {
    pub video_id: String,
    pub custom_title: Option<String>,
    pub custom_artist: Option<String>,
    pub trim_start_ms: Option<u64>,
    pub trim_end_ms: Option<u64>,
    pub volume_db: Option<f32>,
    pub eq_preset: Option<String>,
    pub speed: Option<f32>,
    pub reverb: Option<f32>,
}

impl TrackOverride {
    pub fn empty(video_id: impl Into<String>) -> Self {
        Self {
            video_id: video_id.into(),
            custom_title: None,
            custom_artist: None,
            trim_start_ms: None,
            trim_end_ms: None,
            volume_db: None,
            eq_preset: None,
            speed: None,
            reverb: None,
        }
    }
}
