use serde::{Deserialize, Serialize};

/// Light or dark liquid-glass appearance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

/// Visual spacing and typography density for track grids and lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ListDensity {
    /// Generous 56px artwork, 15px titles, and 3-line track cards (default).
    #[default]
    Comfortable,
    /// Tighter 46px artwork and denser vertical rhythm to fit more tracks on screen.
    Compact,
}

impl ListDensity {
    pub const ALL: [ListDensity; 2] = [ListDensity::Comfortable, ListDensity::Compact];

    pub fn label(self) -> &'static str {
        match self {
            ListDensity::Comfortable => "Comfortable",
            ListDensity::Compact => "Compact",
        }
    }
}

/// Signature GlassTube accent palette presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AccentPreset {
    /// Warm YouTube-inspired crimson glow.
    #[default]
    TubeCrimson,
    /// Glowing vacuum-tube amber.
    VacuumAmber,
    /// Crisp sapphire blue.
    OceanBlue,
    /// Studio emerald.
    Emerald,
    /// Deep synth violet.
    SynthViolet,
}

impl AccentPreset {
    pub const ALL: [AccentPreset; 5] = [
        AccentPreset::TubeCrimson,
        AccentPreset::VacuumAmber,
        AccentPreset::OceanBlue,
        AccentPreset::Emerald,
        AccentPreset::SynthViolet,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AccentPreset::TubeCrimson => "Tube Crimson",
            AccentPreset::VacuumAmber => "Vacuum Amber",
            AccentPreset::OceanBlue => "Ocean Blue",
            AccentPreset::Emerald => "Studio Emerald",
            AccentPreset::SynthViolet => "Synth Violet",
        }
    }

    /// Primary accent RGB in normalized `0.0..=1.0`.
    pub fn primary_rgb(self) -> [f32; 3] {
        match self {
            AccentPreset::TubeCrimson => [0.95, 0.22, 0.30],
            AccentPreset::VacuumAmber => [0.96, 0.62, 0.18],
            AccentPreset::OceanBlue => [0.20, 0.56, 0.98],
            AccentPreset::Emerald => [0.16, 0.80, 0.52],
            AccentPreset::SynthViolet => [0.64, 0.38, 0.96],
        }
    }

    /// Secondary companion RGB for ambient liquid-glass backdrop gradients.
    pub fn secondary_rgb(self) -> [f32; 3] {
        match self {
            AccentPreset::TubeCrimson => [0.58, 0.12, 0.42],
            AccentPreset::VacuumAmber => [0.76, 0.26, 0.14],
            AccentPreset::OceanBlue => [0.14, 0.24, 0.66],
            AccentPreset::Emerald => [0.08, 0.42, 0.54],
            AccentPreset::SynthViolet => [0.26, 0.16, 0.62],
        }
    }
}
