use gt_core::{DynamicPalette, VisualizerColorMode, VisualizerParams};

/// High-level preset category filter in the Visualizer Studio browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PresetCategory {
    #[default]
    All,
    Feedback,
    Vector3D,
    Organic,
    Studio,
}

impl PresetCategory {
    pub const ALL: [PresetCategory; 5] = [
        PresetCategory::All,
        PresetCategory::Feedback,
        PresetCategory::Vector3D,
        PresetCategory::Organic,
        PresetCategory::Studio,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PresetCategory::All => "All",
            PresetCategory::Feedback => "Feedback",
            PresetCategory::Vector3D => "3D Vector",
            PresetCategory::Organic => "Organic",
            PresetCategory::Studio => "Studio",
        }
    }
}

/// Static definition of a built-in generative shader preset.
#[derive(Debug, Clone, Copy)]
pub struct VisualizerPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub subtitle: &'static str,
    pub category: PresetCategory,
    pub shader_mode: u32,
    pub default_params: VisualizerParams,
    /// Signature 3-stop palette (`primary`, `secondary`, `accent`) in normalized linear-ish RGB.
    pub palette: [[f32; 3]; 3],
}

/// 10 hand-crafted, mathematically distinct generative visualizer presets inspired by projectM,
/// Feedback Dream, Vector Echoes, and modern audiophile studio art.
pub const BUILTIN_PRESETS: &[VisualizerPreset] = &[
    VisualizerPreset {
        id: "feedback_dream",
        name: "Feedback Dream",
        subtitle: "3D luminous vortex web filaments around a dark core",
        category: PresetCategory::Feedback,
        shader_mode: 1,
        default_params: VisualizerParams {
            feedback_decay: 0.90,
            vortex_taper: 0.62,
            folds: 6.0,
            waveform_displacement: 1.15,
            spread: 1.05,
            line_width: 0.95,
            halo: 1.35,
            speed: 0.95,
            beat_reactivity: 1.20,
            color_mode: VisualizerColorMode::PresetDefault,
        },
        palette: [
            [0.98, 0.22, 0.72], // electric magenta
            [0.98, 0.74, 0.18], // warm solar gold
            [0.52, 0.18, 0.96], // deep violet
        ],
    },
    VisualizerPreset {
        id: "smashing_acid_fractals",
        name: "Smashing Acid Fractals",
        subtitle: "projectM-style cellular liquid fractal feedback plasma",
        category: PresetCategory::Feedback,
        shader_mode: 0,
        default_params: VisualizerParams {
            feedback_decay: 0.88,
            vortex_taper: 0.45,
            folds: 5.0,
            waveform_displacement: 1.25,
            spread: 1.10,
            line_width: 1.15,
            halo: 1.20,
            speed: 1.05,
            beat_reactivity: 1.30,
            color_mode: VisualizerColorMode::PresetDefault,
        },
        palette: [
            [0.74, 0.16, 0.96], // acid violet
            [0.98, 0.82, 0.12], // electric yellow
            [0.14, 0.88, 0.92], // cyan plasma
        ],
    },
    VisualizerPreset {
        id: "vector_echoes",
        name: "Vector Echoes",
        subtitle: "3D neon rainbow waveform corridor rushing through space",
        category: PresetCategory::Vector3D,
        shader_mode: 2,
        default_params: VisualizerParams {
            feedback_decay: 0.76,
            vortex_taper: 0.68,
            folds: 4.0,
            waveform_displacement: 1.35,
            spread: 1.25,
            line_width: 1.05,
            halo: 1.25,
            speed: 1.15,
            beat_reactivity: 1.15,
            color_mode: VisualizerColorMode::PresetDefault,
        },
        palette: [
            [0.12, 0.94, 0.88], // neon cyan
            [0.98, 0.24, 0.68], // neon magenta
            [0.98, 0.86, 0.18], // laser yellow
        ],
    },
    VisualizerPreset {
        id: "circular_album_halo",
        name: "Circular Album Halo",
        subtitle: "Radiant 360° orbital frequency ring & beat shockwaves",
        category: PresetCategory::Organic,
        shader_mode: 3,
        default_params: VisualizerParams {
            feedback_decay: 0.82,
            vortex_taper: 0.40,
            folds: 8.0,
            waveform_displacement: 1.10,
            spread: 1.00,
            line_width: 1.10,
            halo: 1.40,
            speed: 0.90,
            beat_reactivity: 1.35,
            color_mode: VisualizerColorMode::AlbumArtSync,
        },
        palette: [[0.96, 0.28, 0.42], [0.24, 0.68, 0.98], [0.98, 0.78, 0.30]],
    },
    VisualizerPreset {
        id: "aurora_ribbons",
        name: "Aurora Ribbons",
        subtitle: "Layered flowing silk waveform curtains by frequency band",
        category: PresetCategory::Organic,
        shader_mode: 4,
        default_params: VisualizerParams {
            feedback_decay: 0.80,
            vortex_taper: 0.35,
            folds: 3.0,
            waveform_displacement: 1.15,
            spread: 1.20,
            line_width: 1.20,
            halo: 1.30,
            speed: 0.85,
            beat_reactivity: 0.95,
            color_mode: VisualizerColorMode::PresetDefault,
        },
        palette: [
            [0.14, 0.92, 0.64], // aurora emerald
            [0.20, 0.56, 0.98], // polar sapphire
            [0.72, 0.28, 0.98], // zenith violet
        ],
    },
    VisualizerPreset {
        id: "spiral_bloom",
        name: "Spiral Bloom",
        subtitle: "Golden-angle luminous fractal petals blooming on beats",
        category: PresetCategory::Feedback,
        shader_mode: 5,
        default_params: VisualizerParams {
            feedback_decay: 0.91,
            vortex_taper: 0.55,
            folds: 7.0,
            waveform_displacement: 1.05,
            spread: 1.10,
            line_width: 0.95,
            halo: 1.35,
            speed: 0.90,
            beat_reactivity: 1.30,
            color_mode: VisualizerColorMode::PresetDefault,
        },
        palette: [
            [0.98, 0.44, 0.22], // coral ember
            [0.96, 0.18, 0.62], // orchid
            [0.26, 0.82, 0.98], // sky cyan
        ],
    },
    VisualizerPreset {
        id: "spectrum_starburst",
        name: "Spectrum Starburst",
        subtitle: "Warp-speed 3D radial starfield & harmonic frequency rays",
        category: PresetCategory::Vector3D,
        shader_mode: 6,
        default_params: VisualizerParams {
            feedback_decay: 0.84,
            vortex_taper: 0.72,
            folds: 9.0,
            waveform_displacement: 1.20,
            spread: 1.15,
            line_width: 1.00,
            halo: 1.30,
            speed: 1.35,
            beat_reactivity: 1.40,
            color_mode: VisualizerColorMode::PresetDefault,
        },
        palette: [[0.28, 0.76, 0.99], [0.98, 0.62, 0.22], [0.86, 0.30, 0.98]],
    },
    VisualizerPreset {
        id: "prism_cathedral",
        name: "Prism Cathedral",
        subtitle: "Kaleidoscopic stained-glass crystal geometry & refraction",
        category: PresetCategory::Feedback,
        shader_mode: 7,
        default_params: VisualizerParams {
            feedback_decay: 0.87,
            vortex_taper: 0.50,
            folds: 8.0,
            waveform_displacement: 1.00,
            spread: 1.00,
            line_width: 1.00,
            halo: 1.25,
            speed: 0.85,
            beat_reactivity: 1.15,
            color_mode: VisualizerColorMode::PresetDefault,
        },
        palette: [[0.54, 0.34, 0.98], [0.14, 0.86, 0.88], [0.98, 0.42, 0.70]],
    },
    VisualizerPreset {
        id: "liquid_drift",
        name: "Liquid Drift",
        subtitle: "Domain-warped iridescent fluid marble synced to music",
        category: PresetCategory::Organic,
        shader_mode: 8,
        default_params: VisualizerParams {
            feedback_decay: 0.85,
            vortex_taper: 0.45,
            folds: 4.0,
            waveform_displacement: 1.10,
            spread: 1.05,
            line_width: 1.10,
            halo: 1.15,
            speed: 0.75,
            beat_reactivity: 1.05,
            color_mode: VisualizerColorMode::AlbumArtSync,
        },
        palette: [[0.18, 0.52, 0.96], [0.92, 0.26, 0.54], [0.96, 0.76, 0.26]],
    },
    VisualizerPreset {
        id: "matrix_led",
        name: "Matrix LED",
        subtitle: "Precision 32-column studio spectrum wall with bloom",
        category: PresetCategory::Studio,
        shader_mode: 9,
        default_params: VisualizerParams {
            feedback_decay: 0.65,
            vortex_taper: 0.30,
            folds: 2.0,
            waveform_displacement: 1.15,
            spread: 1.00,
            line_width: 1.10,
            halo: 1.15,
            speed: 1.00,
            beat_reactivity: 1.00,
            color_mode: VisualizerColorMode::PresetDefault,
        },
        palette: [[0.16, 0.92, 0.56], [0.96, 0.78, 0.16], [0.98, 0.22, 0.34]],
    },
];

pub fn find_preset_index(id: &str) -> usize {
    BUILTIN_PRESETS.iter().position(|p| p.id == id).unwrap_or(0)
}

/// Resolves the 3 active RGB colors given the preset's signature palette, user color mode,
/// and optional active album art `DynamicPalette`.
pub fn resolve_palette(
    preset: &VisualizerPreset,
    color_mode: VisualizerColorMode,
    album_palette: Option<DynamicPalette>,
) -> [[f32; 3]; 3] {
    match color_mode {
        VisualizerColorMode::PresetDefault => preset.palette,
        VisualizerColorMode::AlbumArtSync => {
            if let Some(p) = album_palette {
                let c0 = p.primary;
                let c1 = p.secondary;
                let c2 = [
                    (c0[0] * 0.4 + c1[0] * 0.4 + 0.35).min(1.0),
                    (c0[1] * 0.4 + c1[1] * 0.4 + 0.35).min(1.0),
                    (c0[2] * 0.4 + c1[2] * 0.4 + 0.35).min(1.0),
                ];
                [c0, c1, c2]
            } else {
                preset.palette
            }
        }
        VisualizerColorMode::NeonCyber => {
            [[0.08, 0.94, 0.96], [0.98, 0.16, 0.74], [0.54, 0.22, 0.98]]
        }
        VisualizerColorMode::SolarGold => {
            [[0.98, 0.76, 0.16], [0.96, 0.28, 0.18], [0.98, 0.48, 0.62]]
        }
        VisualizerColorMode::ArcticIce => {
            [[0.24, 0.78, 0.99], [0.14, 0.38, 0.94], [0.78, 0.94, 1.00]]
        }
    }
}
