use gt_core::{
    AppCommand, AutoMixMode, GRAPHIC_10_FREQS_HZ, ParametricBand, SoundLabState, TrackOverride,
};
use gt_dsp::{DspChain, STUDIO_GRAPHIC_PRESETS, search_auto_eq};
use rust_glass::prelude::*;

use crate::GlassTubeApp;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EqSubTab {
    #[default]
    Graphic10,
    Parametric24,
    AutoEqDb,
    ImportApo,
}

/// Complete Studio Sound Lab page: Bit-Perfect Exclusive Mode, Slowed+Reverb/Nightcore/Karaoke,
/// 10-band Graphic EQ (22 presets), 24-band Parametric EQ + live frequency-response graph,
/// AutoEq Headphone database, Equalizer APO import, AutoMix DJ Engine, and Per-Track Overrides.
pub fn show_sound_lab_page(app: &mut GlassTubeApp, ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.heading("Sound Lab");
        ui.spacer();
        if ui.button("Reset All FX").clicked() {
            let bp = app.sound_lab.bit_perfect;
            app.sound_lab = SoundLabState {
                bit_perfect: bp,
                ..Default::default()
            };
            app.push_sound_lab();
        }
    });
    ui.secondary(
        "Bit-perfect output, studio 10/24-band EQ, AutoEq headphone correction, live Slowed + Reverb, and DJ AutoMix.",
    );
    ui.space(14.0);

    // 1. Bit-Perfect Audiophile Output Card
    show_bit_perfect_card(app, ui);
    ui.space(14.0);

    // 2. Live Effects (Slowed + Reverb / Nightcore / Bass Boost / Crossfeed / Karaoke)
    show_live_fx_card(app, ui);
    ui.space(14.0);

    // 3. Studio Equalizer with Live Frequency-Response Curve
    show_equalizer_card(app, ui);
    ui.space(14.0);

    // 4. AutoMix DJ Engine & Track BPM / Camelot Key
    show_automix_card(app, ui);
    ui.space(14.0);

    // 5. Per-Track Overrides (SQLite persisted per video ID)
    show_track_override_card(app, ui);
}

fn show_bit_perfect_card(app: &mut GlassTubeApp, ui: &mut Ui) {
    section(ui, "Bit-Perfect Exclusive Audio Output", |ui| {
        let mut bp = app.sound_lab.bit_perfect;
        if ui
            .toggle(
                &mut bp,
                "Bit-Perfect Mode (locks DAC to track sample rate & bypasses DSP / mixer)",
            )
            .changed
        {
            app.sound_lab.bit_perfect = bp;
            app.config.bit_perfect = bp;
            app.mark_config_dirty();
            app.push_sound_lab();
        }

        ui.space(6.0);
        let status = &app.playback.bit_perfect_status;
        if status.intact {
            ui.strong(&format!("● {}", status.reason));
        } else if status.requested {
            ui.secondary(&format!("○ {}", status.reason));
        } else {
            ui.caption(&format!("Status: {}", status.reason));
        }
    });
}

fn show_live_fx_card(app: &mut GlassTubeApp, ui: &mut Ui) {
    section(
        ui,
        "Live Effects — Slowed + Reverb, Nightcore & Karaoke",
        |ui| {
            // Quick one-click effect presets
            ui.horizontal(|ui| {
                if ui.button("Normal").clicked() {
                    app.sound_lab.speed = 1.0;
                    app.sound_lab.reverb_mix = 0.0;
                    app.sound_lab.bass_boost_db = 0.0;
                    app.sound_lab.vocal_remover = 0.0;
                    app.push_sound_lab();
                }
                if ui.button("Slowed + Reverb").clicked() {
                    app.sound_lab.speed = 0.84;
                    app.sound_lab.reverb_mix = 0.48;
                    app.sound_lab.reverb_room = 0.84;
                    app.push_sound_lab();
                }
                if ui.button("Sped Up / Nightcore").clicked() {
                    app.sound_lab.speed = 1.22;
                    app.sound_lab.reverb_mix = 0.08;
                    app.push_sound_lab();
                }
                if ui.button("Warm Bass Club").clicked() {
                    app.sound_lab.speed = 1.0;
                    app.sound_lab.bass_boost_db = 5.5;
                    app.sound_lab.reverb_mix = 0.16;
                    app.push_sound_lab();
                }
                if ui.button("Karaoke (Vocal Cut)").clicked() {
                    app.sound_lab.vocal_remover = 0.90;
                    app.push_sound_lab();
                }
            });

            ui.space(10.0);
            let mut changed = false;

            ui.grid(2, 16.0, |ui, col| match col {
                0 => {
                    ui.label(&format!("Playback Speed ({:.2}×)", app.sound_lab.speed));
                    changed |= ui.slider(&mut app.sound_lab.speed, 0.50..=2.00).changed;

                    ui.space(6.0);
                    ui.label(&format!(
                        "Stereo Reverb Mix ({:.0}%)",
                        app.sound_lab.reverb_mix * 100.0
                    ));
                    changed |= ui.slider(&mut app.sound_lab.reverb_mix, 0.0..=1.0).changed;

                    ui.space(6.0);
                    ui.label(&format!(
                        "Reverb Room Size ({:.0}%)",
                        app.sound_lab.reverb_room * 100.0
                    ));
                    changed |= ui
                        .slider(&mut app.sound_lab.reverb_room, 0.10..=0.96)
                        .changed;
                }
                _ => {
                    ui.label(&format!(
                        "Sub-Bass Boost (+{:.1} dB)",
                        app.sound_lab.bass_boost_db
                    ));
                    changed |= ui
                        .slider(&mut app.sound_lab.bass_boost_db, 0.0..=12.0)
                        .changed;

                    ui.space(6.0);
                    ui.label(&format!(
                        "Headphone Crossfeed ({:.0}%)",
                        app.sound_lab.crossfeed * 100.0
                    ));
                    changed |= ui.slider(&mut app.sound_lab.crossfeed, 0.0..=1.0).changed;

                    ui.space(6.0);
                    ui.label(&format!(
                        "Vocal Remover / Karaoke ({:.0}%)",
                        app.sound_lab.vocal_remover * 100.0
                    ));
                    changed |= ui
                        .slider(&mut app.sound_lab.vocal_remover, 0.0..=1.0)
                        .changed;
                }
            });

            if changed {
                app.push_sound_lab();
            }
        },
    );
}

fn show_equalizer_card(app: &mut GlassTubeApp, ui: &mut Ui) {
    section(ui, "Studio Equalizer & AutoEq Headphone Correction", |ui| {
        let mut changed = false;
        ui.horizontal(|ui| {
            if ui
                .toggle(&mut app.sound_lab.eq_enabled, "Enable Equalizer")
                .changed
            {
                changed = true;
            }
            ui.spacer();
            if let Some(name) = &app.sound_lab.active_eq_preset {
                ui.caption(&format!("Active: {name}"));
            }
        });

        ui.space(8.0);
        // Live real-time EQ Frequency Response Curve (20 Hz -> 20 kHz)
        let curve_w = ui.available_width().max(260.0);
        let curve_rect = ui.allocate(vec2(curve_w, 108.0));
        paint_eq_curve(ui, curve_rect, &app.sound_lab);
        ui.space(8.0);

        ui.horizontal(|ui| {
            ui.label(&format!("Preamp ({:+.1} dB)", app.sound_lab.eq_preamp_db));
            Fill::new().min(140.0).max(280.0).show(ui, |ui| {
                changed |= ui
                    .slider(&mut app.sound_lab.eq_preamp_db, -15.0..=12.0)
                    .changed;
            });
        });

        ui.space(8.0);
        ui.horizontal(|ui| {
            let tabs = [
                (EqSubTab::Graphic10, "10-Band Graphic"),
                (EqSubTab::Parametric24, "24-Band Parametric"),
                (EqSubTab::AutoEqDb, "AutoEq Headphones"),
                (EqSubTab::ImportApo, "Import APO / Peace"),
            ];
            for (tab, label) in tabs {
                let clicked = if app.eq_sub_tab == tab {
                    ui.prominent_button(label).clicked()
                } else {
                    ui.button(label).clicked()
                };
                if clicked {
                    app.eq_sub_tab = tab;
                    if tab == EqSubTab::Graphic10 && app.sound_lab.use_parametric {
                        app.sound_lab.use_parametric = false;
                        changed = true;
                    } else if tab == EqSubTab::Parametric24 && !app.sound_lab.use_parametric {
                        app.sound_lab.use_parametric = true;
                        changed = true;
                    }
                }
            }
        });

        ui.space(10.0);
        match app.eq_sub_tab {
            EqSubTab::Graphic10 => {
                // 22 Studio Presets strip
                ScrollArea::horizontal()
                    .id("eq_presets_scroll")
                    .height(40.0)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            for preset in &STUDIO_GRAPHIC_PRESETS {
                                let selected =
                                    app.sound_lab.active_eq_preset.as_deref() == Some(preset.name);
                                let clicked = if selected {
                                    ui.prominent_button(preset.name).clicked()
                                } else {
                                    ui.button(preset.name).clicked()
                                };
                                if clicked {
                                    app.sound_lab.eq_enabled = true;
                                    app.sound_lab.use_parametric = false;
                                    app.sound_lab.graphic_10_gains = preset.gains;
                                    app.sound_lab.active_eq_preset = Some(preset.name.to_string());
                                    changed = true;
                                }
                            }
                        });
                    });

                ui.space(8.0);
                ui.grid(2, 14.0, |ui, col| {
                    let range = if col == 0 { 0..5 } else { 5..10 };
                    for idx in range {
                        let freq = GRAPHIC_10_FREQS_HZ[idx];
                        let freq_lbl = if freq >= 1000.0 {
                            format!("{:.0} kHz", freq / 1000.0)
                        } else {
                            format!("{:.0} Hz", freq)
                        };
                        ui.horizontal(|ui| {
                            ui.caption(&format!(
                                "{freq_lbl:>6} ({:+.1} dB)",
                                app.sound_lab.graphic_10_gains[idx]
                            ));
                            Fill::new().min(100.0).max(260.0).show(ui, |ui| {
                                if ui
                                    .slider(&mut app.sound_lab.graphic_10_gains[idx], -12.0..=12.0)
                                    .changed
                                {
                                    app.sound_lab.eq_enabled = true;
                                    app.sound_lab.use_parametric = false;
                                    app.sound_lab.active_eq_preset = Some("Custom 10-Band".into());
                                    changed = true;
                                }
                            });
                        });
                    }
                });
            }

            EqSubTab::Parametric24 => {
                ui.horizontal(|ui| {
                    ui.caption(&format!(
                        "{} / 24 active filter bands",
                        app.sound_lab.parametric_bands.len()
                    ));
                    ui.spacer();
                    if app.sound_lab.parametric_bands.len() < 24
                        && ui.button("+ Add Filter").clicked()
                    {
                        app.sound_lab
                            .parametric_bands
                            .push(ParametricBand::default());
                        app.sound_lab.eq_enabled = true;
                        app.sound_lab.use_parametric = true;
                        changed = true;
                    }
                });
                ui.space(6.0);

                let mut remove_idx: Option<usize> = None;
                for idx in 0..app.sound_lab.parametric_bands.len() {
                    let b = &mut app.sound_lab.parametric_bands[idx];
                    ui.horizontal(|ui| {
                        let on_lbl = if b.enabled { "ON" } else { "OFF" };
                        if ui.button(on_lbl).clicked() {
                            b.enabled = !b.enabled;
                            changed = true;
                        }
                        if ui.button(b.kind.label()).clicked() {
                            b.kind = b.kind.cycle();
                            changed = true;
                        }
                        ui.caption(&format!("{:.0}Hz", b.freq_hz));
                        Fill::new().min(70.0).max(140.0).show(ui, |ui| {
                            changed |= ui.slider(&mut b.freq_hz, 20.0..=18_000.0).changed;
                        });
                        ui.caption(&format!("{:+.1}dB", b.gain_db));
                        Fill::new().min(70.0).max(130.0).show(ui, |ui| {
                            changed |= ui.slider(&mut b.gain_db, -15.0..=15.0).changed;
                        });
                        ui.caption(&format!("Q{:.2}", b.q));
                        Fill::new().min(56.0).max(96.0).show(ui, |ui| {
                            changed |= ui.slider(&mut b.q, 0.2..=10.0).changed;
                        });
                        if ui.add(Button::icon_only(Icon::Close)).clicked() {
                            remove_idx = Some(idx);
                        }
                    });
                }
                if let Some(rm) = remove_idx {
                    app.sound_lab.parametric_bands.remove(rm);
                    changed = true;
                }
            }

            EqSubTab::AutoEqDb => {
                ui.add(
                    TextEdit::new(&mut app.autoeq_search_query)
                        .search()
                        .hint("Search headphones or IEMs (e.g. HD 650, XM5, AirPods, Sundara)…"),
                );
                ui.space(8.0);
                let matches = search_auto_eq(&app.autoeq_search_query);
                for profile in matches.iter().take(10) {
                    ui.horizontal(|ui| {
                        ui.strong(profile.model);
                        ui.caption(profile.category);
                        ui.spacer();
                        if ui.prominent_button("Apply Harman EQ").clicked() {
                            app.sound_lab.eq_enabled = true;
                            app.sound_lab.use_parametric = true;
                            app.sound_lab.eq_preamp_db = profile.preset.preamp_db;
                            app.sound_lab.parametric_bands = profile.preset.bands.clone();
                            app.sound_lab.active_eq_preset = Some(profile.preset.name.clone());
                            changed = true;
                        }
                    });
                }
            }

            EqSubTab::ImportApo => {
                ui.caption(
                    "Paste any Equalizer APO, Peace, or AutoEq ParametricEQ.txt profile (up to 24 filters):",
                );
                ui.space(6.0);
                ui.add(
                    TextEdit::new(&mut app.apo_import_buf)
                        .hint("Preamp: -6.2 dB\nFilter 1: ON LSC Fc 105 Hz Gain 5.8 dB Q 0.71")
                        .rows(6),
                );
                ui.space(8.0);
                ui.add_enabled(!app.apo_import_buf.trim().is_empty(), |ui| {
                    if ui.prominent_button("Import & Apply APO Profile").clicked() {
                        let raw = app.apo_import_buf.clone();
                        app.send_command(AppCommand::ImportApoProfile {
                            name: "Imported APO Profile".into(),
                            text: raw,
                        });
                    }
                });
            }
        }

        if changed {
            app.push_sound_lab();
        }
    });
}

fn show_automix_card(app: &mut GlassTubeApp, ui: &mut Ui) {
    section(ui, "AutoMix DJ Transitions & Musical Analysis", |ui| {
        let mut changed = false;
        ui.horizontal(|ui| {
            for mode in AutoMixMode::ALL {
                let clicked = if app.sound_lab.automix_mode == mode {
                    ui.prominent_button(mode.label()).clicked()
                } else {
                    ui.button(mode.label()).clicked()
                };
                if clicked && app.sound_lab.automix_mode != mode {
                    app.sound_lab.automix_mode = mode;
                    changed = true;
                }
            }
        });

        if app.sound_lab.automix_mode != AutoMixMode::Off {
            ui.space(8.0);
            let mut secs = app.sound_lab.automix_seconds as f32;
            ui.label(&format!("Transition Window: {:.0} seconds", secs));
            if ui.slider(&mut secs, 4.0..=30.0).changed {
                app.sound_lab.automix_seconds = secs.round() as u8;
                changed = true;
            }
        }

        ui.space(8.0);
        if let Some(analysis) = &app.track_analysis {
            let bpm_str = analysis
                .bpm
                .map(|b| format!("{b:.0} BPM"))
                .unwrap_or_else(|| "BPM —".into());
            let key_str = match (&analysis.musical_key, &analysis.camelot_key) {
                (Some(mk), Some(ck)) => format!("{mk} (Camelot {ck})"),
                _ => "Key —".into(),
            };
            ui.strong(&format!(
                "Active Track Analysis:  {bpm_str}  ·  {key_str}  ·  Energy {:.0}%",
                analysis.energy * 100.0
            ));
        } else {
            ui.caption("Play any track for ~8 seconds to analyze BPM, Camelot key, and energy.");
        }

        if changed {
            app.push_sound_lab();
        }
    });
}

fn show_track_override_card(app: &mut GlassTubeApp, ui: &mut Ui) {
    section(ui, "Per-Track Overrides (Saved Locally in SQLite)", |ui| {
        let Some(track) = app.active_track.clone() else {
            ui.caption("Play a track to customize its start/end trim points, volume offset, or personal speed/reverb.");
            return;
        };
        let Some(vid) = track.video_id.clone() else {
            return;
        };

        ui.strong(&format!("Track: {}", track.title));
        ui.space(6.0);

        let dur_secs = (app.playback.duration_ms as f32 / 1000.0).max(1.0);
        ui.grid(2, 14.0, |ui, col| match col {
            0 => {
                ui.label(&format!(
                    "Trim Start ({:.0}s)",
                    app.override_trim_start_secs
                ));
                ui.slider(&mut app.override_trim_start_secs, 0.0..=dur_secs);

                ui.space(6.0);
                ui.label(&format!(
                    "Track Volume Offset ({:+.1} dB)",
                    app.override_volume_db
                ));
                ui.slider(&mut app.override_volume_db, -12.0..=12.0);
            }
            _ => {
                let end_lbl = if app.override_trim_end_secs <= 0.5 {
                    "Full Track".to_string()
                } else {
                    format!("{:.0}s", app.override_trim_end_secs)
                };
                ui.label(&format!("Trim End ({end_lbl})"));
                ui.slider(&mut app.override_trim_end_secs, 0.0..=dur_secs);
            }
        });

        ui.space(8.0);
        ui.horizontal(|ui| {
            if ui.prominent_button("Save Per-Track Override").clicked() {
                let ov = TrackOverride {
                    video_id: vid.clone(),
                    custom_title: None,
                    custom_artist: None,
                    trim_start_ms: (app.override_trim_start_secs > 0.5)
                        .then_some((app.override_trim_start_secs * 1000.0) as u64),
                    trim_end_ms: (app.override_trim_end_secs > 0.5)
                        .then_some((app.override_trim_end_secs * 1000.0) as u64),
                    volume_db: (app.override_volume_db.abs() > 0.1)
                        .then_some(app.override_volume_db),
                    eq_preset: app.sound_lab.active_eq_preset.clone(),
                    speed: ((app.sound_lab.speed - 1.0).abs() > 0.01)
                        .then_some(app.sound_lab.speed),
                    reverb: (app.sound_lab.reverb_mix > 0.01).then_some(app.sound_lab.reverb_mix),
                };
                app.send_command(AppCommand::SaveTrackOverride(ov));
            }
            ui.spacer();
            if ui.button("Clear Override").clicked() {
                app.override_trim_start_secs = 0.0;
                app.override_trim_end_secs = 0.0;
                app.override_volume_db = 0.0;
                app.send_command(AppCommand::ClearTrackOverride(vid));
            }
        });
    });
}

/// Paints a live logarithmic frequency-response curve (`20 Hz` → `20 kHz`, `-15..+15 dB`).
fn paint_eq_curve(ui: &mut Ui, r: Rect, state: &SoundLabState) {
    let curve = DspChain::evaluate_response_curve(state, 48_000, 72);
    let bg = ui.surface.strong_fill_color().alpha(0.32);
    let grid_col = ui.surface.secondary_color().alpha(0.22);
    let accent = ui.ctx.theme.accent;
    let mut p = ui.painter();

    p.fill(r, 14.0, bg);

    // 0 dB center line and +/- 6 dB reference lines
    let mid_y = r.center().y;
    p.line(
        vec2(r.min.x + 8.0, mid_y),
        vec2(r.max.x - 8.0, mid_y),
        1.0,
        grid_col,
    );
    let q_h = r.height() * 0.22;
    p.line(
        vec2(r.min.x + 8.0, mid_y - q_h),
        vec2(r.max.x - 8.0, mid_y - q_h),
        0.8,
        grid_col.alpha(0.12),
    );
    p.line(
        vec2(r.min.x + 8.0, mid_y + q_h),
        vec2(r.max.x - 8.0, mid_y + q_h),
        0.8,
        grid_col.alpha(0.12),
    );

    let pad_x = 10.0;
    let inner_w = (r.width() - pad_x * 2.0).max(20.0);
    let scale_y = (r.height() * 0.42) / 15.0;

    let step = inner_w / (curve.len().saturating_sub(1).max(1) as f32);
    for i in 0..curve.len().saturating_sub(1) {
        let a = vec2(
            r.min.x + pad_x + i as f32 * step,
            (mid_y - curve[i] * scale_y).clamp(r.min.y + 4.0, r.max.y - 4.0),
        );
        let b = vec2(
            r.min.x + pad_x + (i + 1) as f32 * step,
            (mid_y - curve[i + 1] * scale_y).clamp(r.min.y + 4.0, r.max.y - 4.0),
        );
        p.line(a, b, 2.5, accent.alpha(0.95));
    }
}
