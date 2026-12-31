use serde::{Deserialize, Serialize};

/// Light or dark liquid-glass appearance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

/// One-click "Glass Studio" optical visual theme presets controlling backdrop atmosphere,
/// glass material tint, optical dispersion, and specular rim behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GlassThemePreset {
    /// Deep optical liquid glass with dynamic album-art aurora (default).
    #[default]
    FrostedObsidian,
    /// Rich espresso dark glass with warm amber/vinyl glow.
    WarmVinylAmber,
    /// Crisp sapphire/frost refractive glass with high specular clarity.
    CrystalIce,
    /// True `#000000` OLED canvas with razor-clean glass rims and minimal glow.
    OledPitchBlack,
    /// Deep midnight indigo glass with vibrant cyan/magenta neon dispersion.
    SynthwaveNeon,
}

impl GlassThemePreset {
    pub const ALL: [GlassThemePreset; 5] = [
        GlassThemePreset::FrostedObsidian,
        GlassThemePreset::WarmVinylAmber,
        GlassThemePreset::CrystalIce,
        GlassThemePreset::OledPitchBlack,
        GlassThemePreset::SynthwaveNeon,
    ];

    pub fn label(self) -> &'static str {
        match self {
            GlassThemePreset::FrostedObsidian => "Frosted Obsidian",
            GlassThemePreset::WarmVinylAmber => "Warm Vinyl Amber",
            GlassThemePreset::CrystalIce => "Crystal Ice",
            GlassThemePreset::OledPitchBlack => "OLED Pitch Black",
            GlassThemePreset::SynthwaveNeon => "Synthwave Neon",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            GlassThemePreset::FrostedObsidian => {
                "Deep optical frosted glass with adaptive album aurora."
            }
            GlassThemePreset::WarmVinylAmber => {
                "Warm studio walnut & vacuum-tube amber glass glow."
            }
            GlassThemePreset::CrystalIce => {
                "Translucent arctic frost with bright prismatic refraction."
            }
            GlassThemePreset::OledPitchBlack => {
                "Pure #000000 OLED canvas with crisp minimal glass borders."
            }
            GlassThemePreset::SynthwaveNeon => {
                "Midnight indigo glass with electric cyan & magenta edges."
            }
        }
    }

    /// Signature primary & secondary RGB fallback colors when not using dynamic album colors
    /// (or blended softly with album colors to preserve theme identity).
    pub fn palette_rgb(self) -> ([f32; 3], [f32; 3]) {
        match self {
            GlassThemePreset::FrostedObsidian => ([0.95, 0.22, 0.30], [0.58, 0.12, 0.42]),
            GlassThemePreset::WarmVinylAmber => ([0.96, 0.58, 0.18], [0.64, 0.24, 0.10]),
            GlassThemePreset::CrystalIce => ([0.26, 0.72, 0.99], [0.16, 0.38, 0.78]),
            GlassThemePreset::OledPitchBlack => ([0.90, 0.92, 0.96], [0.22, 0.24, 0.30]),
            GlassThemePreset::SynthwaveNeon => ([0.98, 0.20, 0.78], [0.10, 0.84, 0.96]),
        }
    }

    /// Recommended matching accent preset when clicking a Glass Studio preset.
    pub fn recommended_accent(self) -> AccentPreset {
        match self {
            GlassThemePreset::FrostedObsidian => AccentPreset::TubeCrimson,
            GlassThemePreset::WarmVinylAmber => AccentPreset::VacuumAmber,
            GlassThemePreset::CrystalIce => AccentPreset::OceanBlue,
            GlassThemePreset::OledPitchBlack => AccentPreset::TubeCrimson,
            GlassThemePreset::SynthwaveNeon => AccentPreset::SynthViolet,
        }
    }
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
