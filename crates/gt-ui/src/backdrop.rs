use gt_core::{AccentPreset, DynamicPalette, GlassThemePreset, ThemeMode};
use rust_glass::material::Material;
use rust_glass::prelude::*;

pub fn rgb(c: [f32; 3], a: f32) -> Color {
    Color {
        r: c[0],
        g: c[1],
        b: c[2],
        a,
    }
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// Applies optical `rust-glass` material characteristics (tint, dispersion, rim glow, haze)
/// for the active Glass Studio preset and user `rim_glow` scalar.
pub fn apply_glass_studio_materials(
    ctx: &mut Context,
    preset: GlassThemePreset,
    rim_glow: f32,
    dark: bool,
) {
    let rim_scale = rim_glow.clamp(0.0, 1.8);

    let mut reg = Material::REGULAR;
    let mut thick = Material::THICK;
    let mut clear = Material::CLEAR;

    match preset {
        GlassThemePreset::FrostedObsidian => {
            ctx.theme.increase_contrast = false;
        }
        GlassThemePreset::WarmVinylAmber => {
            ctx.theme.increase_contrast = false;
            let warm_tint = if dark {
                Color::rgba(0.18, 0.10, 0.05, 0.14)
            } else {
                Color::rgba(0.98, 0.90, 0.78, 0.18)
            };
            reg.tint = Some(warm_tint);
            thick.tint = Some(warm_tint);
            reg.saturation = 1.12;
            thick.saturation = 1.10;
            reg.inner_glow *= 1.25;
            thick.inner_glow *= 1.20;
        }
        GlassThemePreset::CrystalIce => {
            ctx.theme.increase_contrast = false;
            let ice_tint = if dark {
                Color::rgba(0.12, 0.28, 0.48, 0.12)
            } else {
                Color::rgba(0.84, 0.94, 1.0, 0.20)
            };
            reg.tint = Some(ice_tint);
            thick.tint = Some(ice_tint);
            reg.dispersion = (reg.dispersion + 0.22).min(1.0);
            thick.dispersion = (thick.dispersion + 0.18).min(1.0);
            reg.rim *= 1.28;
            thick.rim *= 1.22;
            reg.blur = (reg.blur * 0.85).max(0.2);
        }
        GlassThemePreset::OledPitchBlack => {
            ctx.theme.increase_contrast = true;
            if dark {
                reg.tint = Some(Color::rgba(0.0, 0.0, 0.0, 0.45));
                thick.tint = Some(Color::rgba(0.0, 0.0, 0.0, 0.62));
                clear.tint = Some(Color::rgba(0.0, 0.0, 0.0, 0.35));
            }
            reg.shadow = 0.0;
            thick.shadow = 0.0;
            reg.rim *= 0.92;
            thick.rim *= 0.95;
        }
        GlassThemePreset::SynthwaveNeon => {
            ctx.theme.increase_contrast = false;
            let neon_tint = if dark {
                Color::rgba(0.24, 0.06, 0.36, 0.16)
            } else {
                Color::rgba(0.92, 0.82, 1.0, 0.18)
            };
            reg.tint = Some(neon_tint);
            thick.tint = Some(neon_tint);
            reg.dispersion = (reg.dispersion + 0.35).min(1.0);
            thick.dispersion = (thick.dispersion + 0.28).min(1.0);
            reg.saturation = 1.22;
            thick.saturation = 1.18;
            reg.rim *= 1.35;
            thick.rim *= 1.30;
            reg.inner_glow *= 1.40;
        }
    }

    // Apply user's Rim Glow tuning smoothly across all materials.
    reg.rim *= rim_scale;
    reg.rim_base *= rim_scale;
    reg.inner_glow *= rim_scale;
    thick.rim *= rim_scale;
    thick.rim_base *= rim_scale;
    thick.inner_glow *= rim_scale;
    clear.rim *= rim_scale;

    ctx.theme.regular = reg;
    ctx.theme.thick = thick;
    ctx.theme.clear = clear;
}

/// Paints a rich, multi-stop ambient backdrop behind the liquid-glass panels,
/// adapting to the active Glass Studio preset, artwork palette, and intensity setting.
pub fn paint_backdrop(
    ctx: &mut Context,
    theme: ThemeMode,
    glass_theme: GlassThemePreset,
    accent: AccentPreset,
    dynamic_palette: Option<DynamicPalette>,
    backdrop_intensity: f32,
) {
    // Extend past window edges so glass panels near borders refract smoothly.
    let area = ctx.screen.expand(64.0);
    let intensity = backdrop_intensity.clamp(0.0, 1.5);

    let (preset_p, preset_s) = glass_theme.palette_rgb();
    let (primary, secondary) = match (glass_theme, dynamic_palette) {
        // Frosted Obsidian yields 100% to dynamic artwork colors or user accent.
        (GlassThemePreset::FrostedObsidian, Some(p)) => (p.primary, p.secondary),
        (GlassThemePreset::FrostedObsidian, None) => (accent.primary_rgb(), accent.secondary_rgb()),
        // Specialized Glass Studio presets softly blend album colors (35%) while preserving signature look.
        (_, Some(p)) => (
            lerp3(preset_p, p.primary, 0.35),
            lerp3(preset_s, p.secondary, 0.35),
        ),
        (_, None) => (preset_p, preset_s),
    };

    // OLED Pitch Black in Dark mode renders true #000000 with optional whisper-quiet rim aurora.
    if glass_theme == GlassThemePreset::OledPitchBlack && theme == ThemeMode::Dark {
        let mut bg = ctx.background();
        bg.fill(area, 0.0, Color::rgba(0.0, 0.0, 0.0, 1.0));
        if intensity > 0.15 {
            let w = area.width();
            let h = area.height();
            let orb = Rect::from_center_size(
                vec2(area.min.x + w * 0.50, area.min.y + h * 0.12),
                vec2(w * 0.60, h * 0.24),
            );
            bg.fill(orb, Corner::Capsule, rgb(primary, 0.045 * intensity));
            bg.blur(area, 0.0, 72.0);
        }
        return;
    }

    let (top_color, bottom_color, orb_a, orb_b, third_orb) = match (theme, glass_theme) {
        (ThemeMode::Dark, GlassThemePreset::WarmVinylAmber) => (
            Color {
                r: 0.07 + primary[0] * 0.14 * intensity,
                g: 0.04 + primary[1] * 0.09 * intensity,
                b: 0.025 + primary[2] * 0.04 * intensity,
                a: 1.0,
            },
            Color {
                r: 0.04 + secondary[0] * 0.10 * intensity,
                g: 0.025 + secondary[1] * 0.06 * intensity,
                b: 0.02 + secondary[2] * 0.03 * intensity,
                a: 1.0,
            },
            rgb(primary, (0.30 * intensity).min(0.65)),
            rgb(secondary, (0.24 * intensity).min(0.55)),
            Some(rgb([0.98, 0.72, 0.28], (0.14 * intensity).min(0.40))),
        ),
        (ThemeMode::Dark, GlassThemePreset::CrystalIce) => (
            Color {
                r: 0.02 + primary[0] * 0.10 * intensity,
                g: 0.05 + primary[1] * 0.14 * intensity,
                b: 0.10 + primary[2] * 0.20 * intensity,
                a: 1.0,
            },
            Color {
                r: 0.015 + secondary[0] * 0.08 * intensity,
                g: 0.035 + secondary[1] * 0.11 * intensity,
                b: 0.08 + secondary[2] * 0.16 * intensity,
                a: 1.0,
            },
            rgb(primary, (0.32 * intensity).min(0.68)),
            rgb(secondary, (0.26 * intensity).min(0.58)),
            Some(rgb([0.74, 0.92, 1.0], (0.14 * intensity).min(0.38))),
        ),
        (ThemeMode::Dark, GlassThemePreset::SynthwaveNeon) => (
            Color {
                r: 0.06 + primary[0] * 0.16 * intensity,
                g: 0.02 + primary[1] * 0.07 * intensity,
                b: 0.11 + primary[2] * 0.18 * intensity,
                a: 1.0,
            },
            Color {
                r: 0.02 + secondary[0] * 0.10 * intensity,
                g: 0.04 + secondary[1] * 0.12 * intensity,
                b: 0.10 + secondary[2] * 0.18 * intensity,
                a: 1.0,
            },
            rgb(primary, (0.36 * intensity).min(0.72)),
            rgb(secondary, (0.32 * intensity).min(0.68)),
            Some(rgb([0.55, 0.20, 0.98], (0.22 * intensity).min(0.52))),
        ),
        (ThemeMode::Dark, _) => (
            Color {
                r: 0.05 + primary[0] * 0.16 * intensity,
                g: 0.05 + primary[1] * 0.12 * intensity,
                b: 0.08 + primary[2] * 0.16 * intensity,
                a: 1.0,
            },
            Color {
                r: 0.03 + secondary[0] * 0.12 * intensity,
                g: 0.03 + secondary[1] * 0.10 * intensity,
                b: 0.06 + secondary[2] * 0.14 * intensity,
                a: 1.0,
            },
            rgb(primary, (0.28 * intensity).min(0.65)),
            rgb(secondary, (0.24 * intensity).min(0.58)),
            None,
        ),
        (ThemeMode::Light, _) => (
            Color {
                r: (0.91 + primary[0] * 0.07 * intensity).min(1.0),
                g: (0.91 + primary[1] * 0.06 * intensity).min(1.0),
                b: (0.94 + primary[2] * 0.05 * intensity).min(1.0),
                a: 1.0,
            },
            Color {
                r: (0.86 + secondary[0] * 0.09 * intensity).min(1.0),
                g: (0.87 + secondary[1] * 0.07 * intensity).min(1.0),
                b: (0.92 + secondary[2] * 0.06 * intensity).min(1.0),
                a: 1.0,
            },
            rgb(primary, (0.22 * intensity).min(0.50)),
            rgb(secondary, (0.18 * intensity).min(0.45)),
            None,
        ),
    };

    let mut bg = ctx.background();
    bg.gradient(area, 0.0, top_color, bottom_color, vec2(0.35, 1.0));

    let w = area.width();
    let h = area.height();
    let left_orb = Rect::from_center_size(
        vec2(area.min.x + w * 0.22, area.min.y + h * 0.24),
        vec2(w * 0.52, h * 0.52),
    );
    let right_orb = Rect::from_center_size(
        vec2(area.min.x + w * 0.80, area.min.y + h * 0.78),
        vec2(w * 0.56, h * 0.56),
    );
    bg.fill(left_orb, Corner::Capsule, orb_a);
    bg.fill(right_orb, Corner::Capsule, orb_b);
    if let Some(orb_c) = third_orb {
        let mid_orb = Rect::from_center_size(
            vec2(area.min.x + w * 0.62, area.min.y + h * 0.22),
            vec2(w * 0.42, h * 0.36),
        );
        bg.fill(mid_orb, Corner::Capsule, orb_c);
    }
    bg.blur(area, 0.0, 64.0);
}
