pub mod analysis;
pub mod apo;
pub mod biquad;
pub mod chain;
pub mod playlist_intelligence;
pub mod presets;
pub mod reverb;
pub mod silence;
pub mod time_pitch;

pub use analysis::{
    AutoMixBlender, analyze_pcm_stereo, camelot_distance, harmonic_transition_cost,
    sort_harmonic_indices,
};
pub use apo::{export_apo_profile, parse_apo_profile};
pub use biquad::StereoBiquad;
pub use chain::DspChain;
pub use playlist_intelligence::{
    IntelligenceTrackInput, classify_key_compatibility, classify_mood, effective_bpm_delta,
    normalize_artist_key, normalize_track_dedup_key, plan_playlist_intelligence, plan_transition,
    target_energy_for_curve,
};
pub use presets::{
    AutoEqProfile, GraphicEqPreset, STUDIO_GRAPHIC_PRESETS, auto_eq_database, search_auto_eq,
};
pub use reverb::StereoReverb;
pub use silence::SilenceSkipper;
pub use time_pitch::TimePitchProcessor;
