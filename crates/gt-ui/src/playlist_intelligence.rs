use gt_core::{
    AppCommand, AutoMixMode, EnergyCurvePreset, KeyCompatibility, PlaylistIntelligencePreview,
};
use rust_glass::prelude::*;

use crate::GlassTubeApp;
use crate::backdrop::rgb;
use crate::media::truncate_str;

/// Renders the Milestone 20 Advanced Playlist Intelligence Studio inside Sound Lab.
/// Features energy progression curves, BPM & Camelot key compatibility, mood transitions,
/// artist diversity spacing, duplicate avoidance, automatic per-track transitions, and an
/// interactive visual progression preview canvas.
pub fn show_playlist_intelligence_card(app: &mut GlassTubeApp, ui: &mut Ui) {
    section(
        ui,
        "Advanced Playlist Intelligence — Energy Curves, Harmonic Flow & Auto-Transitions",
        |ui| {
            // Auto-request an initial preview when queue has tracks and no preview exists yet.
            if app.pi_preview.is_none() && !app.pi_loading && !app.queue.items.is_empty() {
                app.request_playlist_intelligence_preview();
            }

            let mut config_changed = false;

            // 1. Energy Curve Presets
            ui.caption("Playlist Energy Curve");
            ui.space(4.0);
            ScrollArea::horizontal()
                .id("pi_curve_presets")
                .height(38.0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for preset in EnergyCurvePreset::ALL {
                            let active = app.pi_config.curve == preset;
                            let btn = if active {
                                Button::new(preset.label()).small().prominent()
                            } else {
                                Button::new(preset.label()).small().clear()
                            };
                            if ui.add(btn).clicked() && !active {
                                app.pi_config.curve = preset;
                                config_changed = true;
                            }
                        }
                    });
                });
            ui.caption(app.pi_config.curve.short_desc());
            ui.space(10.0);

            // 2. Weight Sliders & Diversity / Deduplication / Auto-Transition Toggles
            ui.grid(2, 16.0, |ui, col| match col {
                0 => {
                    ui.label(&format!(
                        "Energy Progression ({:.0}%)",
                        app.pi_config.energy_weight * 100.0
                    ));
                    config_changed |= ui
                        .slider(&mut app.pi_config.energy_weight, 0.0..=1.0)
                        .changed;

                    ui.space(6.0);
                    ui.label(&format!(
                        "BPM Compatibility ({:.0}%)",
                        app.pi_config.bpm_weight * 100.0
                    ));
                    config_changed |= ui.slider(&mut app.pi_config.bpm_weight, 0.0..=1.0).changed;

                    ui.space(6.0);
                    ui.label(&format!(
                        "Camelot Key Compatibility ({:.0}%)",
                        app.pi_config.key_weight * 100.0
                    ));
                    config_changed |= ui.slider(&mut app.pi_config.key_weight, 0.0..=1.0).changed;
                }
                _ => {
                    ui.label(&format!(
                        "Mood Transition Smoothness ({:.0}%)",
                        app.pi_config.mood_weight * 100.0
                    ));
                    config_changed |= ui.slider(&mut app.pi_config.mood_weight, 0.0..=1.0).changed;

                    ui.space(6.0);
                    let mut gap_f = app.pi_config.min_artist_gap as f32;
                    ui.label(&format!(
                        "Artist Diversity Min Gap: {} track(s)",
                        app.pi_config.min_artist_gap
                    ));
                    if ui.slider(&mut gap_f, 0.0..=5.0).changed {
                        let new_gap = gap_f.round() as usize;
                        if new_gap != app.pi_config.min_artist_gap {
                            app.pi_config.min_artist_gap = new_gap;
                            config_changed = true;
                        }
                    }

                    ui.space(6.0);
                    config_changed |= ui
                        .toggle(
                            &mut app.pi_config.deduplicate,
                            "Avoid Duplicates (exact ID & normalized title)",
                        )
                        .changed;
                    ui.space(4.0);
                    config_changed |= ui
                        .toggle(
                            &mut app.pi_config.auto_transitions,
                            "Automatic Per-Track Transitions (adaptive DJ Bass Swap / Crossfade)",
                        )
                        .changed;
                }
            });

            if config_changed && !app.queue.items.is_empty() {
                app.request_playlist_intelligence_preview();
            }

            ui.space(10.0);
            ui.horizontal(|ui| {
                if ui
                    .add(Button::new("Refresh Preview").small().clear())
                    .clicked()
                {
                    app.request_playlist_intelligence_preview();
                }
                ui.spacer();
                let apply_enabled = !app.queue.items.is_empty();
                if apply_enabled
                    && ui
                        .add(
                            Button::new("Apply Plan to Queue")
                                .icon(Icon::Flash)
                                .small()
                                .prominent(),
                        )
                        .clicked()
                {
                    app.pi_loading = true;
                    app.send_command(AppCommand::ApplyPlaylistIntelligence(app.pi_config.clone()));
                }
            });

            ui.space(12.0);
            ui.separator();
            ui.space(10.0);

            if app.queue.items.is_empty() {
                ui.caption(
                    "Queue at least 2 tracks (play any album, mix, or playlist) to preview its energy curve, BPM/key flow, and automatic DJ transitions.",
                );
                return;
            }

            if app.pi_loading && app.pi_preview.is_none() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.space(8.0);
                    ui.caption("Analyzing queue energy curve, BPM & Camelot harmony…");
                });
                return;
            }

            let Some(preview) = app.pi_preview.clone() else {
                ui.caption("Click Refresh Preview to compute the visual playlist progression.");
                return;
            };

            if preview.tracks.is_empty() {
                ui.caption("Queue has no upcoming tracks to optimize yet.");
                return;
            }

            // 3. Summary Metric Cards (4 columns via ui.grid)
            let dup_count = preview.removed_duplicate_queue_ids.len();
            ui.grid(4, 10.0, |ui, col| match col {
                0 => {
                    ui.card(|ui| {
                        ui.caption("Overall Flow");
                        ui.heading(&format!("{}%", preview.overall_flow_score));
                        ui.caption(preview.config.curve.label());
                    });
                }
                1 => {
                    ui.card(|ui| {
                        ui.caption("Harmonic & BPM");
                        ui.heading(&format!("{}%", preview.harmonic_score));
                        ui.caption(&format!(
                            "{}/{} PCM analyzed",
                            preview.analyzed_count, preview.total_count
                        ));
                    });
                }
                2 => {
                    ui.card(|ui| {
                        ui.caption("Artist Diversity");
                        ui.heading(&format!("{}%", preview.artist_diversity_score));
                        ui.caption(&format!("Min gap: {}", preview.config.min_artist_gap));
                    });
                }
                _ => {
                    ui.card(|ui| {
                        ui.caption("Duplicates");
                        if dup_count == 0 {
                            ui.heading("Clean");
                            ui.caption("0 duplicates found");
                        } else {
                            ui.heading(&format!("-{dup_count}"));
                            ui.caption("Will be removed");
                        }
                    });
                }
            });

            ui.space(12.0);

            // 4. Interactive Visual Playlist Progression Canvas!
            ui.horizontal(|ui| {
                ui.strong("Visual Progression Preview");
                ui.spacer();
                ui.caption("Dashed = Target Curve  ·  Solid = Energy  ·  Cyan = BPM  ·  Green = DJ Bass Swap");
            });
            ui.space(6.0);

            let canvas_w = ui.available_width().max(260.0);
            let canvas_r = ui.allocate(vec2(canvas_w, 192.0));
            let hovered_idx = paint_progression_canvas(ui, canvas_r, &preview);

            // Interactive Hover Inspection Readout
            ui.space(6.0);
            if let Some(idx) = hovered_idx
                && let Some(node) = preview.tracks.get(idx)
            {
                let key_str = node.camelot_key.as_deref().unwrap_or("Key Est.");
                let src_tag = if node.analyzed {
                    "PCM Analyzed"
                } else {
                    "Estimated"
                };
                let tr_note = preview
                    .transitions
                    .get(idx)
                    .map(|t| {
                        format!(
                            "  →  Next: {} ({}s, {}% match · {})",
                            t.recommended_mode.label(),
                            t.recommended_secs,
                            t.compatibility_score,
                            t.key_compat.label()
                        )
                    })
                    .unwrap_or_default();
                ui.strong(&format!(
                    "#{} {} — {}  ·  {:.0} BPM · {} · Energy {:.0}% · {} ({}){}",
                    idx + 1,
                    truncate_str(&node.title, 34),
                    truncate_str(&node.artist, 22),
                    node.bpm,
                    key_str,
                    node.energy * 100.0,
                    node.mood.label(),
                    src_tag,
                    tr_note,
                ));
            } else {
                ui.caption(
                    "Hover over any track node on the curve to inspect its BPM, Camelot key, mood, and planned automatic transition.",
                );
            }

            // Duplicate removal callout (if duplicates were detected)
            if !preview.removed_duplicate_titles.is_empty() {
                ui.space(8.0);
                let sample = preview
                    .removed_duplicate_titles
                    .iter()
                    .take(3)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" · ");
                ui.caption(&format!(
                    "Duplicate avoidance flagged {} track(s): {}",
                    preview.removed_duplicate_titles.len(),
                    truncate_str(&sample, 110)
                ));
            }

            // 5. Track-by-Track Progression Roadmap
            ui.space(10.0);
            ui.strong(&format!(
                "Planned Track Sequence ({} tracks · {} transitions)",
                preview.tracks.len(),
                preview.transitions.len()
            ));
            ui.space(6.0);

            let max_rows = preview.tracks.len().min(16);
            for idx in 0..max_rows {
                let node = &preview.tracks[idx];
                let transition = preview.transitions.get(idx);

                ui.horizontal(|ui| {
                    let slot_lbl = if node.is_anchor {
                        "NOW".to_string()
                    } else {
                        format!("{:>2}.", idx + 1)
                    };
                    ui.caption(&slot_lbl);
                    ui.space(4.0);

                    Fill::new().min(150.0).show(ui, |ui| {
                        let title_line = format!(
                            "{} — {}",
                            truncate_str(&node.title, 34),
                            truncate_str(&node.artist, 24)
                        );
                        if node.is_anchor {
                            ui.strong(&title_line);
                        } else {
                            ui.label(&title_line);
                        }
                    });

                    // Compact energy bar
                    let bar_r = ui.allocate(vec2(54.0, 10.0));
                    let fill_col = energy_color(node.energy);
                    let bar_bg = ui.surface.strong_fill_color().alpha(0.32);
                    let mut p = ui.painter();
                    p.fill(bar_r, 5.0, bar_bg);
                    let fw = (bar_r.width() * node.energy.clamp(0.06, 1.0)).max(6.0);
                    p.fill(
                        Rect::from_min_size(bar_r.min, vec2(fw, bar_r.height())),
                        5.0,
                        fill_col,
                    );

                    ui.space(6.0);
                    let key_tag = node.camelot_key.as_deref().unwrap_or("—");
                    ui.caption(&format!(
                        "{:.0} BPM · {} · {}",
                        node.bpm,
                        key_tag,
                        node.mood.label()
                    ));
                });

                // Compact transition indicator line between Track idx and Track idx + 1
                if let Some(tr) = transition {
                    let mode_short = match tr.recommended_mode {
                        AutoMixMode::DjBassSwap => "DJ Bass Swap",
                        AutoMixMode::Crossfade => "Crossfade",
                        AutoMixMode::Off => "Gapless Cut",
                    };
                    ui.horizontal(|ui| {
                        ui.space(26.0);
                        ui.caption(&format!(
                            "↳ {} ({}s)  ·  {}% match  ·  Δ{:.0} BPM  ·  {}",
                            mode_short,
                            tr.recommended_secs,
                            tr.compatibility_score,
                            tr.bpm_delta,
                            tr.key_compat.label()
                        ));
                    });
                }
            }

            if preview.tracks.len() > max_rows {
                ui.space(4.0);
                ui.caption(&format!(
                    "+ {} more tracks optimized along the {} curve.",
                    preview.tracks.len() - max_rows,
                    preview.config.curve.label()
                ));
            }
        },
    );
}

fn rgb_u8(r: u8, g: u8, b: u8) -> Color {
    rgb([r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0], 1.0)
}

fn energy_color(energy: f32) -> Color {
    if energy < 0.35 {
        rgb_u8(86, 180, 255) // Cool ambient cyan-blue
    } else if energy < 0.65 {
        rgb_u8(112, 224, 152) // Smooth emerald groove
    } else if energy < 0.82 {
        rgb_u8(255, 196, 78) // Warm upbeat amber
    } else {
        rgb_u8(255, 96, 134) // Peak-energy crimson-magenta
    }
}

fn transition_color(mode: AutoMixMode, compat: u8, key_compat: KeyCompatibility) -> Color {
    match mode {
        AutoMixMode::DjBassSwap => rgb_u8(68, 228, 152),
        AutoMixMode::Crossfade if compat >= 72 || key_compat.is_harmonic() => rgb_u8(255, 196, 78),
        AutoMixMode::Crossfade => rgb_u8(192, 140, 255),
        AutoMixMode::Off => rgb_u8(255, 110, 128),
    }
}

/// Paints the custom visual playlist progression canvas (target energy curve, actual energy curve,
/// BPM trend sparkline, color-coded transition connectors, and hoverable track nodes).
fn paint_progression_canvas(
    ui: &mut Ui,
    r: Rect,
    preview: &PlaylistIntelligencePreview,
) -> Option<usize> {
    let n = preview.tracks.len();
    if n == 0 {
        return None;
    }

    let bg = ui.surface.strong_fill_color().alpha(0.30);
    let grid_col = ui.surface.secondary_color().alpha(0.18);
    let accent = ui.ctx.theme.accent;
    let pointer = ui.ctx.input.pointer;

    let pad_l = 18.0;
    let pad_r = 18.0;
    let pad_t = 18.0;
    let pad_b = 24.0;
    let inner_w = (r.width() - pad_l - pad_r).max(20.0);
    let inner_h = (r.height() - pad_t - pad_b).max(40.0);
    let base_y = r.max.y - pad_b;

    let x_for = |i: usize| -> f32 {
        if n <= 1 {
            r.min.x + pad_l + inner_w * 0.5
        } else {
            r.min.x + pad_l + (i as f32 / (n - 1) as f32) * inner_w
        }
    };
    let y_for_energy = |e: f32| -> f32 { base_y - e.clamp(0.04, 1.0) * inner_h };
    let y_for_bpm = |bpm: f32| -> f32 {
        let norm = ((bpm - 65.0) / 115.0).clamp(0.05, 0.96);
        base_y - norm * inner_h
    };

    // Determine hovered node index before painting so we can highlight it cleanly.
    let hovered_idx = if let Some(pt) = pointer
        && r.contains(pt)
    {
        let mut best_i = None;
        let mut best_dx = f32::INFINITY;
        for i in 0..n {
            let dx = (pt.x - x_for(i)).abs();
            if dx < best_dx {
                best_dx = dx;
                best_i = Some(i);
            }
        }
        best_i
    } else {
        None
    };

    let mut p = ui.painter();
    p.fill(r, 14.0, bg);

    // Subtle horizontal energy grid lines (25%, 50%, 75%)
    for level in [0.25_f32, 0.50, 0.75] {
        let y = y_for_energy(level);
        p.line(
            vec2(r.min.x + pad_l, y),
            vec2(r.max.x - pad_r, y),
            0.9,
            grid_col,
        );
    }

    // 1. Subtle vertical energy bars under each track slot
    let bar_w = (inner_w / (n.max(1) as f32) * 0.34).clamp(4.0, 18.0);
    for (i, tr) in preview.tracks.iter().enumerate() {
        let x = x_for(i);
        let top_y = y_for_energy(tr.energy);
        let bar_rect = Rect::from_min_size(
            vec2(x - bar_w * 0.5, top_y),
            vec2(bar_w, (base_y - top_y).max(2.0)),
        );
        let alpha = if hovered_idx == Some(i) { 0.44 } else { 0.18 };
        p.fill(bar_rect, 4.0, energy_color(tr.energy).alpha(alpha));
    }

    // 2. Dashed Target Energy Curve
    if preview.target_curve.len() >= 2 {
        let target_col = accent.alpha(0.55);
        for i in 0..preview.target_curve.len() - 1 {
            let a = vec2(x_for(i), y_for_energy(preview.target_curve[i]));
            let b = vec2(x_for(i + 1), y_for_energy(preview.target_curve[i + 1]));
            // Draw 3 dashes per segment
            for seg in 0..3 {
                let t0 = seg as f32 / 3.0;
                let t1 = (t0 + 0.20).min(1.0);
                let p0 = vec2(a.x + (b.x - a.x) * t0, a.y + (b.y - a.y) * t0);
                let p1 = vec2(a.x + (b.x - a.x) * t1, a.y + (b.y - a.y) * t1);
                p.line(p0, p1, 1.8, target_col);
            }
        }
    }

    // 3. BPM Trend Sparkline (cool translucent cyan)
    if n >= 2 {
        let bpm_col = rgb_u8(90, 218, 255).alpha(0.52);
        for i in 0..n - 1 {
            let a = vec2(x_for(i), y_for_bpm(preview.tracks[i].bpm));
            let b = vec2(x_for(i + 1), y_for_bpm(preview.tracks[i + 1].bpm));
            p.line(a, b, 1.5, bpm_col);
        }
    }

    // 4. Actual Energy Curve colored per-segment by Transition Quality / Mode!
    if n >= 2 {
        for i in 0..n - 1 {
            let a = vec2(x_for(i), y_for_energy(preview.tracks[i].energy));
            let b = vec2(x_for(i + 1), y_for_energy(preview.tracks[i + 1].energy));
            let seg_col = preview
                .transitions
                .get(i)
                .map(|tr| {
                    transition_color(tr.recommended_mode, tr.compatibility_score, tr.key_compat)
                })
                .unwrap_or(accent);
            p.line(a, b, 3.0, seg_col.alpha(0.95));
        }
    }

    // 5. Track Nodes (larger ring on active anchor & hovered track)
    for (i, tr) in preview.tracks.iter().enumerate() {
        let cx = x_for(i);
        let cy = y_for_energy(tr.energy);
        let is_hovered = hovered_idx == Some(i);
        let radius = if is_hovered {
            6.5
        } else if tr.is_anchor {
            5.5
        } else {
            4.2
        };

        if is_hovered {
            p.line(
                vec2(cx, r.min.y + pad_t),
                vec2(cx, base_y),
                1.0,
                accent.alpha(0.45),
            );
            let halo = Rect::from_center_size(vec2(cx, cy), vec2(radius * 3.0, radius * 3.0));
            p.fill(halo, radius * 1.5, energy_color(tr.energy).alpha(0.26));
        }

        let dot = Rect::from_center_size(vec2(cx, cy), vec2(radius * 2.0, radius * 2.0));
        let col = if tr.is_anchor {
            accent
        } else {
            energy_color(tr.energy)
        };
        p.fill(dot, radius, col);
    }

    hovered_idx
}
