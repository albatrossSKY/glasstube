use serde::{Deserialize, Serialize};

use crate::AutoMixMode;

/// Target energy progression contour used by the Advanced Playlist Intelligence engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EnergyCurvePreset {
    /// Gradual build from mellow opener to high-energy closer.
    WarmUpRamp,
    /// Classic DJ arc: smooth warm-up → main-room peak (~65%) → gentle landing.
    #[default]
    PeakArc,
    /// Start bright & lively, gradually unwind into relaxed ambient chill.
    ChillCooldown,
    /// Dynamic twin-peak wave alternating high-energy peaks with breathers.
    Rollercoaster,
    /// Cohesive steady plateau keeping energy level consistent end-to-end.
    SteadyFlow,
}

impl EnergyCurvePreset {
    pub const ALL: [EnergyCurvePreset; 5] = [
        EnergyCurvePreset::PeakArc,
        EnergyCurvePreset::WarmUpRamp,
        EnergyCurvePreset::ChillCooldown,
        EnergyCurvePreset::Rollercoaster,
        EnergyCurvePreset::SteadyFlow,
    ];

    pub fn label(self) -> &'static str {
        match self {
            EnergyCurvePreset::WarmUpRamp => "Warm-Up Ramp",
            EnergyCurvePreset::PeakArc => "Peak Arc",
            EnergyCurvePreset::ChillCooldown => "Chill Cooldown",
            EnergyCurvePreset::Rollercoaster => "Rollercoaster",
            EnergyCurvePreset::SteadyFlow => "Steady Flow",
        }
    }

    pub fn short_desc(self) -> &'static str {
        match self {
            EnergyCurvePreset::WarmUpRamp => {
                "Builds steadily from calm opener to high-energy finish"
            }
            EnergyCurvePreset::PeakArc => "Classic DJ set: warm-up → peak climax → soft landing",
            EnergyCurvePreset::ChillCooldown => "Starts vibrant and unwinds into deep chill",
            EnergyCurvePreset::Rollercoaster => {
                "Twin-peak waves with deliberate breathers between highs"
            }
            EnergyCurvePreset::SteadyFlow => "Locks into a consistent, cohesive groove plateau",
        }
    }
}

/// Camelot Wheel harmonic compatibility classification between consecutive tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum KeyCompatibility {
    /// Identical Camelot key (e.g., `8A → 8A`).
    Exact,
    /// Adjacent ±1 Camelot step, same mode (e.g., `8A → 9A`).
    Adjacent,
    /// Relative major/minor swap (e.g., `8A ↔ 8B`).
    Relative,
    /// Classic +2 semitone / Camelot energy boost (e.g., `8A → 10A`).
    EnergyBoost,
    /// Distant keys that benefit from a shorter crossfade rather than harmonic overlay.
    Clash,
    #[default]
    Unknown,
}

impl KeyCompatibility {
    pub fn label(self) -> &'static str {
        match self {
            KeyCompatibility::Exact => "Exact Key",
            KeyCompatibility::Adjacent => "Harmonic ±1",
            KeyCompatibility::Relative => "Relative Maj/Min",
            KeyCompatibility::EnergyBoost => "Energy Boost +2",
            KeyCompatibility::Clash => "Key Shift",
            KeyCompatibility::Unknown => "Unanalyzed",
        }
    }

    pub fn is_harmonic(self) -> bool {
        matches!(
            self,
            KeyCompatibility::Exact
                | KeyCompatibility::Adjacent
                | KeyCompatibility::Relative
                | KeyCompatibility::EnergyBoost
        )
    }
}

/// Musical mood classification derived from energy, BPM, and track characteristics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MoodCategory {
    Ambient,
    Chill,
    #[default]
    Groove,
    Melodic,
    Upbeat,
    PeakEnergy,
}

impl MoodCategory {
    pub fn label(self) -> &'static str {
        match self {
            MoodCategory::Ambient => "Ambient",
            MoodCategory::Chill => "Chill",
            MoodCategory::Groove => "Deep Groove",
            MoodCategory::Melodic => "Melodic",
            MoodCategory::Upbeat => "Upbeat",
            MoodCategory::PeakEnergy => "Peak Energy",
        }
    }

    /// Numeric intensity index (`0..=5`) for smooth mood transition scoring.
    pub fn intensity_rank(self) -> i32 {
        match self {
            MoodCategory::Ambient => 0,
            MoodCategory::Chill => 1,
            MoodCategory::Melodic => 2,
            MoodCategory::Groove => 3,
            MoodCategory::Upbeat => 4,
            MoodCategory::PeakEnergy => 5,
        }
    }
}

/// User-tunable configuration for the Advanced Playlist Intelligence planner.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaylistIntelligenceConfig {
    pub curve: EnergyCurvePreset,
    /// Relative priority (`0.0..=1.0`) for following the target energy curve.
    pub energy_weight: f32,
    /// Relative priority (`0.0..=1.0`) for smooth BPM / half-time / double-time continuity.
    pub bpm_weight: f32,
    /// Relative priority (`0.0..=1.0`) for Camelot Wheel harmonic key locking.
    pub key_weight: f32,
    /// Relative priority (`0.0..=1.0`) for gradual mood transitions.
    pub mood_weight: f32,
    /// Minimum number of tracks separating repeats of the same artist (`0..=6`).
    pub min_artist_gap: usize,
    /// Automatically remove exact ID and normalized title+artist duplicates.
    pub deduplicate: bool,
    /// Automatically compute & apply optimal per-track AutoMix transitions during playback.
    pub auto_transitions: bool,
}

impl Default for PlaylistIntelligenceConfig {
    fn default() -> Self {
        Self {
            curve: EnergyCurvePreset::PeakArc,
            energy_weight: 0.85,
            bpm_weight: 0.80,
            key_weight: 0.85,
            mood_weight: 0.70,
            min_artist_gap: 2,
            deduplicate: true,
            auto_transitions: true,
        }
    }
}

/// One track node inside a generated Playlist Intelligence progression preview.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IntelligenceTrackNode {
    pub queue_id: u64,
    pub video_id: Option<String>,
    pub title: String,
    pub artist: String,
    /// Normalized track energy (`0.0..=1.0`).
    pub energy: f32,
    /// Estimated or measured tempo in BPM.
    pub bpm: f32,
    pub camelot_key: Option<String>,
    pub musical_key: Option<String>,
    pub mood: MoodCategory,
    /// `true` when backed by real decoded PCM audio analysis from SQLite; `false` when estimated.
    pub analyzed: bool,
    /// `true` for the currently playing anchor track (slot 0).
    pub is_anchor: bool,
}

/// Planned transition between track `i` and track `i + 1` in the optimized sequence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackTransitionPlan {
    pub from_queue_id: u64,
    pub to_queue_id: u64,
    pub bpm_delta: f32,
    pub key_compat: KeyCompatibility,
    pub energy_delta: f32,
    pub mood_step: i32,
    pub recommended_mode: AutoMixMode,
    pub recommended_secs: u8,
    /// Transition smoothness score (`0..=100`).
    pub compatibility_score: u8,
    pub reason: String,
}

/// Complete visual & actionable preview generated by the Advanced Playlist Intelligence engine.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PlaylistIntelligencePreview {
    pub config: PlaylistIntelligenceConfig,
    /// Queue ID of the currently playing track when this preview was computed.
    pub anchor_queue_id: Option<u64>,
    /// Ordered sequence of tracks (including optional anchor at index 0, followed by upcoming tracks).
    pub tracks: Vec<IntelligenceTrackNode>,
    /// Planned transitions between adjacent `tracks[i]` → `tracks[i + 1]`.
    pub transitions: Vec<TrackTransitionPlan>,
    /// Target energy values sampled at each track slot (`0.0..=1.0`) for visual curve overlay.
    pub target_curve: Vec<f32>,
    /// Queue IDs of upcoming tracks ordered for application (excludes anchor & removed duplicates).
    pub ordered_upcoming_queue_ids: Vec<u64>,
    /// Queue IDs flagged as duplicates and scheduled for removal when applied.
    pub removed_duplicate_queue_ids: Vec<u64>,
    pub removed_duplicate_titles: Vec<String>,
    /// Overall playlist progression quality (`0..=100`).
    pub overall_flow_score: u8,
    /// Harmonic + BPM transition lock score (`0..=100`).
    pub harmonic_score: u8,
    /// Artist diversity spacing score (`0..=100`).
    pub artist_diversity_score: u8,
    pub analyzed_count: usize,
    pub total_count: usize,
}
