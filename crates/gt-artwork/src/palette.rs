use gt_core::DynamicPalette;

/// Extracts a vibrant primary and companion secondary RGB color from an RGBA image
/// to dynamically tint GlassTube's optical liquid-glass backdrop.
pub fn extract_palette(rgba: &[u8], width: u32, height: u32) -> DynamicPalette {
    let pixel_count = (width as usize).saturating_mul(height as usize);
    if pixel_count == 0 || rgba.len() < pixel_count * 4 {
        return default_palette();
    }

    // 4x4x4 quantized RGB buckets (64 total buckets) accumulating weighted RGB sums.
    let mut counts = [0.0f32; 64];
    let mut sum_r = [0.0f32; 64];
    let mut sum_g = [0.0f32; 64];
    let mut sum_b = [0.0f32; 64];

    // Stride across pixels so even large artwork analyzes in <0.5ms.
    let step = (pixel_count / 2048).max(1);
    for idx in (0..pixel_count).step_by(step) {
        let base = idx * 4;
        let a = rgba[base + 3];
        if a < 128 {
            continue;
        }
        let r = rgba[base] as f32 / 255.0;
        let g = rgba[base + 1] as f32 / 255.0;
        let b = rgba[base + 2] as f32 / 255.0;

        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let sat = if max_c > 0.001 {
            (max_c - min_c) / max_c
        } else {
            0.0
        };

        // Favor rich mid-tone colors over pure black, pure white, or washed-out gray.
        let luma_weight = 1.0 - (luma - 0.52).abs() * 1.65;
        let weight = (0.12 + sat * sat * 2.8) * luma_weight.clamp(0.08, 1.0);

        let br = ((r * 3.99) as usize).min(3);
        let bg = ((g * 3.99) as usize).min(3);
        let bb = ((b * 3.99) as usize).min(3);
        let bucket = (br << 4) | (bg << 2) | bb;

        counts[bucket] += weight;
        sum_r[bucket] += r * weight;
        sum_g[bucket] += g * weight;
        sum_b[bucket] += b * weight;
    }

    let mut ranked: Vec<(usize, f32)> = counts
        .iter()
        .copied()
        .enumerate()
        .filter(|&(_, w)| w > 0.0)
        .collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));

    let Some(&(best_bucket, _)) = ranked.first() else {
        return default_palette();
    };
    let primary = normalize_accent([
        sum_r[best_bucket] / counts[best_bucket],
        sum_g[best_bucket] / counts[best_bucket],
        sum_b[best_bucket] / counts[best_bucket],
    ]);

    // Pick a distinct secondary color that contrasts nicely with primary.
    let secondary = ranked
        .iter()
        .skip(1)
        .find_map(|&(bucket, _)| {
            let candidate = [
                sum_r[bucket] / counts[bucket],
                sum_g[bucket] / counts[bucket],
                sum_b[bucket] / counts[bucket],
            ];
            let dist_sq = (candidate[0] - primary[0]).powi(2)
                + (candidate[1] - primary[1]).powi(2)
                + (candidate[2] - primary[2]).powi(2);
            (dist_sq > 0.08).then(|| normalize_accent(candidate))
        })
        .unwrap_or_else(|| [primary[0] * 0.55, primary[1] * 0.55, primary[2] * 0.72]);

    DynamicPalette { primary, secondary }
}

/// Keeps extracted palette colors bright enough for liquid-glass accents without clipping neon white.
fn normalize_accent(rgb: [f32; 3]) -> [f32; 3] {
    let max_c = rgb[0].max(rgb[1]).max(rgb[2]);
    let boost = if max_c < 0.35 && max_c > 0.01 {
        0.50 / max_c
    } else {
        1.0
    };
    [
        (rgb[0] * boost).clamp(0.08, 0.96),
        (rgb[1] * boost).clamp(0.08, 0.96),
        (rgb[2] * boost).clamp(0.08, 0.96),
    ]
}

fn default_palette() -> DynamicPalette {
    DynamicPalette {
        primary: [0.95, 0.22, 0.30],
        secondary: [0.58, 0.12, 0.42],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_dominant_and_secondary_colors_from_split_image() {
        let mut rgba = Vec::with_capacity(64 * 64 * 4);
        for y in 0..64 {
            for _x in 0..64 {
                if y < 44 {
                    // Dominant rich cyan-blue
                    rgba.extend_from_slice(&[24, 175, 235, 255]);
                } else {
                    // Secondary warm orange
                    rgba.extend_from_slice(&[235, 115, 30, 255]);
                }
            }
        }

        let palette = extract_palette(&rgba, 64, 64);
        assert!(palette.primary[2] > palette.primary[0]);
        assert!(palette.secondary[0] > palette.secondary[2]);
    }
}
