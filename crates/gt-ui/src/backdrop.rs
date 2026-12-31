use gt_core::{AccentPreset, DynamicPalette, ThemeMode};
use rust_glass::prelude::*;

pub fn rgb(c: [f32; 3], a: f32) -> Color {
    Color {
        r: c[0],
        g: c[1],
        b: c[2],
        a,
    }
}

/// Paints a rich, multi-stop ambient backdrop behind the liquid-glass panels,
/// adapting to either the active artwork's dynamic palette or the user's accent preset.
pub fn paint_backdrop(
    ctx: &mut Context,
    theme: ThemeMode,
    accent: AccentPreset,
    dynamic_palette: Option<DynamicPalette>,
) {
    // Extend past window edges so glass panels near borders refract smoothly.
    let area = ctx.screen.expand(64.0);
    let (primary, secondary) = match dynamic_palette {
        Some(p) => (p.primary, p.secondary),
        None => (accent.primary_rgb(), accent.secondary_rgb()),
    };

    let (top_color, bottom_color, orb_a, orb_b) = match theme {
        ThemeMode::Dark => (
            Color {
                r: 0.05 + primary[0] * 0.16,
                g: 0.05 + primary[1] * 0.12,
                b: 0.08 + primary[2] * 0.16,
                a: 1.0,
            },
            Color {
                r: 0.03 + secondary[0] * 0.12,
                g: 0.03 + secondary[1] * 0.10,
                b: 0.06 + secondary[2] * 0.14,
                a: 1.0,
            },
            rgb(primary, 0.28),
            rgb(secondary, 0.24),
        ),
        ThemeMode::Light => (
            Color {
                r: 0.91 + primary[0] * 0.07,
                g: 0.91 + primary[1] * 0.06,
                b: 0.94 + primary[2] * 0.05,
                a: 1.0,
            },
            Color {
                r: 0.86 + secondary[0] * 0.09,
                g: 0.87 + secondary[1] * 0.07,
                b: 0.92 + secondary[2] * 0.06,
                a: 1.0,
            },
            rgb(primary, 0.22),
            rgb(secondary, 0.18),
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
    bg.blur(area, 0.0, 64.0);
}
