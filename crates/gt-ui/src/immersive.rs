use gt_core::{AppCommand, MediaMode, NavSection, SponsorSegment, TrackChapter, VisualizerMode};
use rust_glass::context::Order;
use rust_glass::input::Key;
use rust_glass::prelude::*;
use rust_glass::widgets::scroll::{scroll_offset, set_scroll_offset};

use crate::GlassTubeApp;
use crate::artwork::draw_artwork;
use crate::backdrop::rgb;
use crate::media::show_full_text_tooltip;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImmersiveTab {
    #[default]
    Lyrics,
    Chapters,
    Comments,
}

/// Renders the full-window Immersive Now Playing view with dynamic large album art,
/// Song↔Video toggle, studio GPU visualizers, exact-tracked synced lyrics + romanization,
/// chapters, and comments.
pub fn show_immersive_overlay(app: &mut GlassTubeApp, ctx: &mut Context, area: Rect) {
    if ctx.input.take_key(Key::Escape) {
        app.show_immersive = false;
        return;
    }

    // Advance smooth visualizer bar envelopes & peak-hold LEDs once per frame.
    update_visualizer_envelopes(app, ctx);

    Panel::new("immersive_overlay", area)
        .order(Order::Window)
        .padding(22.0)
        .show(ctx, |ui| {
            // Top controls bar
            ui.horizontal(|ui| {
                ui.strong("Now Playing");
                ui.space(8.0);

                // Song <-> Music Video toggle
                let audio_btn = if app.media_mode == MediaMode::Audio {
                    ui.prominent_button("Song")
                } else {
                    ui.button("Song")
                };
                if audio_btn.clicked() && app.media_mode != MediaMode::Audio {
                    app.media_mode = MediaMode::Audio;
                    app.send_command(AppCommand::SetMediaMode {
                        mode: MediaMode::Audio,
                        quality_height: None,
                    });
                }

                let video_btn = if app.media_mode == MediaMode::Video {
                    ui.prominent_button("Video")
                } else {
                    ui.button("Video")
                };
                if video_btn.clicked() && app.media_mode != MediaMode::Video {
                    app.media_mode = MediaMode::Video;
                    app.send_command(AppCommand::SetMediaMode {
                        mode: MediaMode::Video,
                        quality_height: app.selected_video_height,
                    });
                }

                if app.media_mode == MediaMode::Video && !app.video_variants.is_empty() {
                    let variants = app.video_variants.clone();
                    for v in variants {
                        let selected = app.selected_video_height == Some(v.height);
                        let clicked = if selected {
                            ui.prominent_button(&v.quality_label).clicked()
                        } else {
                            ui.button(&v.quality_label).clicked()
                        };
                        if clicked {
                            app.selected_video_height = Some(v.height);
                            app.send_command(AppCommand::SetMediaMode {
                                mode: MediaMode::Video,
                                quality_height: Some(v.height),
                            });
                        }
                    }
                }

                ui.spacer();

                // Visualizer mode selector (compact labels so right edge never clips)
                for mode in VisualizerMode::ALL {
                    let short_label = match mode {
                        VisualizerMode::SpectrumBars => "Spec",
                        VisualizerMode::Oscilloscope => "Wave",
                        VisualizerMode::CircularHalo => "Halo",
                        VisualizerMode::AuroraRibbons => "Aurora",
                        VisualizerMode::AmbientPulse => "Glow",
                        VisualizerMode::Off => "Off",
                    };
                    let btn = if app.visualizer_mode == mode {
                        ui.add(Button::new(short_label).small().prominent())
                    } else {
                        ui.add(Button::new(short_label).small().clear())
                    };
                    show_full_text_tooltip(ui, &btn, mode.label());
                    if btn.clicked() {
                        app.visualizer_mode = mode;
                    }
                }

                let studio_btn = ui.add(Button::new("Studio").icon(Icon::Palette).small().clear());
                show_full_text_tooltip(
                    ui,
                    &studio_btn,
                    "Open Full-Screen Generative Visualizer Studio",
                );
                if studio_btn.clicked() {
                    app.show_immersive = false;
                    app.navigate_to(NavSection::Visualizer);
                }

                ui.space(4.0);
                if ui.add(Button::icon_only(Icon::Close)).clicked() {
                    app.show_immersive = false;
                }
            });

            ui.space(12.0);
            ui.separator();
            ui.space(12.0);

            let body_h = (area.height() - 116.0).max(260.0);
            let wide = ui.available_width() >= 760.0;
            if wide {
                let col_w = ((ui.available_width() - 28.0) * 0.5).max(280.0);
                ui.grid(2, 28.0, |ui, col| match col {
                    0 => show_media_and_visualizer(app, ui, col_w, body_h),
                    _ => show_lyrics_chapters_comments(app, ui, body_h),
                });
            } else {
                let col_w = ui.available_width().max(260.0);
                ScrollArea::new()
                    .id("immersive_narrow_scroll")
                    .height(body_h)
                    .show(ui, |ui| {
                        show_media_and_visualizer(app, ui, col_w, body_h * 0.72);
                        ui.space(16.0);
                        show_lyrics_chapters_comments(app, ui, (body_h * 0.65).max(280.0));
                    });
            }
        });
}

fn update_visualizer_envelopes(app: &mut GlassTubeApp, ctx: &Context) {
    let dt = ctx.dt.clamp(0.004, 0.05);
    let playing = app.playback.status == gt_core::PlaybackStatus::Playing;
    app.viz_phase = (app.viz_phase + dt * if playing { 1.35 } else { 0.25 }) % 628.318;

    let attack = (dt * 26.0).clamp(0.15, 0.85);
    let release = (dt * 8.5).clamp(0.05, 0.45);
    let peak_fall = dt * 0.42;

    for i in 0..32 {
        let target = if playing {
            app.audio_telemetry.bands[i].clamp(0.0, 1.0)
        } else {
            0.0
        };
        let cur = app.viz_smoothed[i];
        let next = if target > cur {
            cur + (target - cur) * attack
        } else {
            cur + (target - cur) * release
        };
        app.viz_smoothed[i] = next;
        if next >= app.viz_peaks[i] {
            app.viz_peaks[i] = next;
        } else {
            app.viz_peaks[i] = (app.viz_peaks[i] - peak_fall).max(next);
        }
    }
}

fn show_media_and_visualizer(app: &mut GlassTubeApp, ui: &mut Ui, col_w: f32, body_h: f32) {
    let art_url = app
        .active_track
        .as_ref()
        .and_then(|t| t.thumbnail_url.clone());

    let viz_h = if app.visualizer_mode != VisualizerMode::Off {
        118.0
    } else {
        0.0
    };
    let has_strip = (!app.sponsor_segments.is_empty() || !app.chapters.is_empty())
        && app.playback.duration_ms > 0;
    let meta_reserve = 104.0 + if has_strip { 20.0 } else { 0.0 } + viz_h;

    if app.media_mode == MediaMode::Video {
        let max_h = (body_h - meta_reserve).max(180.0);
        let vid_w = (col_w - 8.0).min(max_h * 16.0 / 9.0).clamp(260.0, 760.0);
        let vid_h = (vid_w * 9.0 / 16.0).round();
        if let Some(frame_id) = app.video_frame_id {
            ui.horizontal_centered(|ui| {
                let r = ui.allocate(vec2(vid_w, vid_h));
                ui.painter()
                    .image(r, 18.0, frame_id, rect(0.0, 0.0, 1.0, 1.0), Color::WHITE);
            });
        } else {
            ui.card(|ui| {
                draw_artwork(
                    ui,
                    &mut app.artwork,
                    &app.cmd_tx,
                    art_url.as_deref(),
                    vec2(vid_w.min(340.0), 200.0),
                    16.0,
                    true,
                );
                ui.space(8.0);
                if !app.ffmpeg_available {
                    ui.caption(
                        "Install `ffmpeg` on PATH to render hardware-synced music video frames.",
                    );
                } else if app.video_variants.is_empty() {
                    ui.caption("Resolving video stream variants…");
                } else {
                    ui.caption("Syncing video frames to audio clock…");
                }
            });
        }
    } else {
        // Dynamically scale album artwork as large as cleanly fits the current window dimensions!
        let max_square = (col_w - 16.0).min((body_h - meta_reserve).max(200.0));
        let cover_dim = max_square.clamp(220.0, 680.0).floor();
        let radius = (cover_dim * 0.065).clamp(18.0, 32.0);
        ui.horizontal_centered(|ui| {
            draw_artwork(
                ui,
                &mut app.artwork,
                &app.cmd_tx,
                art_url.as_deref(),
                vec2(cover_dim, cover_dim),
                radius,
                true,
            );
        });
    }

    ui.space(12.0);

    if let Some(track) = app.active_track.clone() {
        let h_r = ui.heading(&track.title);
        show_full_text_tooltip(ui, &h_r, &track.title);
        if !track.subtitle.is_empty() {
            let s_r = ui.secondary(&track.subtitle);
            show_full_text_tooltip(ui, &s_r, &track.subtitle);
        }
    } else {
        ui.heading("Nothing Playing");
        ui.secondary("Start any track to experience synced lyrics & visualizers.");
    }

    // Engagement stats (Return YouTube Dislike) + SponsorBlock status
    ui.space(6.0);
    ui.horizontal(|ui| {
        if let Some(stats) = &app.dislike_stats {
            ui.caption(&format!(
                "👍 {}  ·  👎 {}  ·  {:.1}/5",
                compact_count(stats.likes),
                compact_count(stats.dislikes),
                stats.rating
            ));
            ui.space(10.0);
        }
        if !app.sponsor_segments.is_empty() {
            let state = if app.config.sponsorblock_enabled {
                "Auto-Skip ON"
            } else {
                "Auto-Skip OFF"
            };
            ui.caption(&format!(
                "SponsorBlock: {} segments ({state})",
                app.sponsor_segments.len()
            ));
        }
    });

    // SponsorBlock & Chapter visual bar
    if has_strip {
        ui.space(6.0);
        paint_sponsorblock_strip(
            ui,
            &app.sponsor_segments,
            &app.chapters,
            app.playback.duration_ms,
            app.playback.position_ms,
        );
    }

    // Studio GPU Audio Visualizer
    if app.visualizer_mode != VisualizerMode::Off {
        ui.space(10.0);
        let viz_w = (col_w - 4.0).max(220.0);
        let viz_rect = ui.allocate(vec2(viz_w, 108.0));
        paint_visualizer(app, ui, viz_rect);
    }
}

fn show_lyrics_chapters_comments(app: &mut GlassTubeApp, ui: &mut Ui, body_h: f32) {
    // Sub-tabs: Lyrics | Chapters | Comments
    ui.horizontal(|ui| {
        let tabs = [
            (ImmersiveTab::Lyrics, "Lyrics".to_string()),
            (
                ImmersiveTab::Chapters,
                if app.chapters.is_empty() {
                    "Chapters".to_string()
                } else {
                    format!("Chapters ({})", app.chapters.len())
                },
            ),
            (ImmersiveTab::Comments, "Comments".to_string()),
        ];

        for (tab, label) in tabs {
            let clicked = if app.immersive_tab == tab {
                ui.prominent_button(&label).clicked()
            } else {
                ui.button(&label).clicked()
            };
            if clicked {
                app.immersive_tab = tab;
                if tab == ImmersiveTab::Comments
                    && app.comments.is_empty()
                    && let Some(vid) = app.active_track.as_ref().and_then(|t| t.video_id.clone())
                {
                    app.comments_loading = true;
                    app.send_command(AppCommand::LoadComments(vid));
                }
            }
        }
    });

    ui.space(10.0);
    let inner_h = (body_h - 48.0).max(220.0);

    match app.immersive_tab {
        ImmersiveTab::Lyrics => show_lyrics_panel(app, ui, inner_h),
        ImmersiveTab::Chapters => show_chapters_panel(app, ui, inner_h),
        ImmersiveTab::Comments => show_comments_panel(app, ui, inner_h),
    }
}

fn show_lyrics_panel(app: &mut GlassTubeApp, ui: &mut Ui, inner_h: f32) {
    ui.horizontal(|ui| {
        Fill::new().min(90.0).show(ui, |ui| {
            if let Some(doc) = &app.lyrics {
                ui.caption(&format!(
                    "{}{}",
                    doc.source,
                    if doc.synced { " · Synced" } else { "" }
                ));
            } else {
                ui.caption("LRCLIB + YTM");
            }
        });
        let auto_btn = if app.lyrics_auto_scroll {
            ui.prominent_button("Auto")
        } else {
            ui.button("Auto")
        };
        show_full_text_tooltip(ui, &auto_btn, "Toggle Lyrics Auto-Scroll");
        if auto_btn.clicked() {
            app.lyrics_auto_scroll = !app.lyrics_auto_scroll;
            if app.lyrics_auto_scroll {
                // Trigger immediate re-centering on the active lyric line.
                app.last_scrolled_lyric_idx = None;
            }
        }
        let rom_btn = if app.show_romanization {
            ui.prominent_button("Romaji")
        } else {
            ui.button("Romaji")
        };
        show_full_text_tooltip(ui, &rom_btn, "Toggle Romaji / Korean Romanization");
        if rom_btn.clicked() {
            app.show_romanization = !app.show_romanization;
        }
        if app.active_track.is_some() {
            let edit_label = if app.editing_lyrics { "Cancel" } else { "Edit" };
            let edit_btn = ui.button(edit_label);
            show_full_text_tooltip(ui, &edit_btn, "Edit Custom Synced LRC Lyrics");
            if edit_btn.clicked() {
                app.editing_lyrics = !app.editing_lyrics;
                if app.editing_lyrics {
                    app.lyrics_edit_buf = app
                        .lyrics
                        .as_ref()
                        .and_then(|l| l.raw_lrc.clone())
                        .unwrap_or_default();
                }
            }
        }
    });
    ui.space(8.0);

    if app.editing_lyrics {
        ui.card(|ui| {
            ui.strong("Custom Synced Lyrics (LRC / Enhanced LRC)");
            ui.caption("Use [mm:ss.xx] line timestamps or <mm:ss.xx> word karaoke tags.");
            ui.space(6.0);
            ui.add(
                TextEdit::new(&mut app.lyrics_edit_buf)
                    .hint("[00:12.50] Type your synced lyrics here…")
                    .rows(10),
            );
            ui.space(8.0);
            if let Some(vid) = app.active_track.as_ref().and_then(|t| t.video_id.clone())
                && ui.prominent_button("Save Custom Lyrics").clicked()
            {
                let text = app.lyrics_edit_buf.clone();
                app.send_command(AppCommand::SaveCustomLyrics {
                    video_id: vid,
                    lrc_text: text,
                });
                app.editing_lyrics = false;
            }
        });
        return;
    }

    let Some(doc) = app.lyrics.clone() else {
        ui.card(|ui| {
            ui.strong("No lyrics loaded");
            ui.caption("Play a track to fetch synced lyrics from LRCLIB / YouTube Music, or click Edit LRC to write your own.");
        });
        return;
    };

    if doc.is_instrumental {
        ui.card(|ui| {
            ui.strong("Instrumental Track");
            ui.caption("No vocals detected for this recording.");
        });
        return;
    }

    let pos_ms = app.playback.position_ms;
    let active_idx = doc.active_line_index(pos_ms);
    let view_h = (inner_h - 48.0).max(200.0);

    // If the user scrolls manually with mouse wheel/trackpad, immediately hand control over
    // so Auto-Scroll NEVER fights manual scrolling or snaps text out of view.
    let wheel_moved = ui.ctx.input.scroll.y.abs() > 0.1;
    let lyrics_left_x = ui.cursor.x;
    let pointer_in_lyrics = ui.ctx.input.pointer.is_some_and(|p| p.x >= lyrics_left_x);
    if wheel_moved && pointer_in_lyrics && app.lyrics_auto_scroll {
        app.lyrics_auto_scroll = false;
    }

    // Only adjust scroll offset smoothly toward the EXACT measured content Y of the active line
    // when Auto-Scroll is enabled and the target changed or is still settling.
    if app.lyrics_auto_scroll
        && doc.synced
        && active_idx.is_some()
        && let Some(measured_y) = app.lyrics_active_line_y
    {
        let target_y = (measured_y - view_h * 0.36).max(0.0);
        let current_y = scroll_offset(ui, "immersive_lyrics_scroll").y;
        let delta = target_y - current_y;
        if delta.abs() > 2.0 {
            let step = current_y + delta * (ui.ctx.dt * 9.0).clamp(0.08, 0.35);
            set_scroll_offset(ui, "immersive_lyrics_scroll", vec2(0.0, step.max(0.0)));
            ui.ctx.request_repaint();
        }
        app.last_scrolled_lyric_idx = active_idx;
    }

    let mut measured_active_y: Option<f32> = None;

    ScrollArea::new()
        .id("immersive_lyrics_scroll")
        .height(view_h)
        .insets(18.0, 56.0)
        .fade(22.0, 32.0)
        .show(ui, |ui| {
            // Anchor y=0 at the start of the scrollable content so measured offsets are invariant to current scroll!
            let content_origin_y = ui.cursor.y;

            for (idx, line) in doc.lines.iter().enumerate() {
                if line.text.trim().is_empty() {
                    ui.space(8.0);
                    continue;
                }
                let is_active = active_idx == Some(idx);
                let line_top_y = (ui.cursor.y - content_origin_y).max(0.0);
                if is_active {
                    measured_active_y = Some(line_top_y);
                }

                if is_active {
                    ui.card(|ui| {
                        // Word-by-word karaoke progress rendering on the active line!
                        if doc.synced && !line.words.is_empty() {
                            let sung: Vec<&str> = line
                                .words
                                .iter()
                                .filter(|w| pos_ms >= w.start_ms)
                                .map(|w| w.text.as_str())
                                .collect();
                            let upcoming: Vec<&str> = line
                                .words
                                .iter()
                                .filter(|w| pos_ms < w.start_ms)
                                .map(|w| w.text.as_str())
                                .collect();
                            if !sung.is_empty() {
                                ui.heading(&sung.join(" "));
                            }
                            if !upcoming.is_empty() {
                                ui.secondary(&upcoming.join(" "));
                            }
                        } else {
                            ui.heading(&line.text);
                        }

                        if app.show_romanization
                            && let Some(rom) = &line.romanized
                        {
                            ui.caption(rom);
                        }
                    });
                } else {
                    let clicked = if doc.synced {
                        ui.button(&line.text).clicked()
                    } else {
                        ui.label(&line.text);
                        false
                    };
                    if clicked {
                        app.send_command(AppCommand::SeekToMs(line.start_ms));
                        app.lyrics_auto_scroll = true;
                    }
                    if app.show_romanization
                        && let Some(rom) = &line.romanized
                    {
                        ui.caption(rom);
                    }
                }
                ui.space(4.0);
            }
        });

    if let Some(y) = measured_active_y {
        app.lyrics_active_line_y = Some(y);
    }
}

fn show_chapters_panel(app: &mut GlassTubeApp, ui: &mut Ui, inner_h: f32) {
    if app.chapters.is_empty() {
        ui.card(|ui| {
            ui.strong("No chapters found");
            ui.caption(
                "Timestamps in DJ mixes, live concerts, and podcasts appear here automatically.",
            );
        });
        return;
    }

    let pos_ms = app.playback.position_ms;
    let chapters = app.chapters.clone();
    ScrollArea::new()
        .id("immersive_chapters_scroll")
        .height(inner_h)
        .insets(8.0, 32.0)
        .fade(16.0, 24.0)
        .show(ui, |ui| {
            for ch in &chapters {
                let is_active = pos_ms >= ch.start_ms && ch.end_ms.is_none_or(|end| pos_ms < end);
                let label = format!("{}  —  {}", format_chapter_ts(ch.start_ms), ch.title);
                let clicked = if is_active {
                    ui.prominent_button(&label).clicked()
                } else {
                    ui.button(&label).clicked()
                };
                if clicked {
                    app.send_command(AppCommand::SeekToMs(ch.start_ms));
                }
            }
        });
}

fn show_comments_panel(app: &mut GlassTubeApp, ui: &mut Ui, inner_h: f32) {
    if app.comments_loading {
        ui.card(|ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.space(8.0);
                ui.label("Loading YouTube comments…");
            });
        });
        return;
    }

    if app.comments.is_empty() {
        ui.card(|ui| {
            ui.strong("No comments loaded");
            if let Some(vid) = app.active_track.as_ref().and_then(|t| t.video_id.clone())
                && ui.button("Load Comments").clicked()
            {
                app.comments_loading = true;
                app.send_command(AppCommand::LoadComments(vid));
            }
        });
        return;
    }

    let comments = app.comments.clone();
    ScrollArea::new()
        .id("immersive_comments_scroll")
        .height(inner_h)
        .insets(8.0, 32.0)
        .fade(16.0, 24.0)
        .show(ui, |ui| {
            for c in &comments {
                ui.card(|ui| {
                    ui.horizontal(|ui| {
                        ui.strong(&c.author);
                        ui.spacer();
                        ui.caption(&format!("{} · 👍 {}", c.published, c.likes));
                    });
                    ui.space(4.0);
                    ui.label(&c.text);
                });
                ui.space(6.0);
            }
        });
}

/// Paints a sleek timeline bar with color-coded SponsorBlock segment markers & chapter ticks.
pub fn paint_sponsorblock_strip(
    ui: &mut Ui,
    segments: &[SponsorSegment],
    chapters: &[TrackChapter],
    duration_ms: u64,
    position_ms: u64,
) {
    let w = ui.available_width().max(120.0);
    let r = ui.allocate(vec2(w, 8.0));
    let bg = ui.surface.strong_fill_color().alpha(0.35);
    let accent = ui.ctx.theme.accent;
    let mut p = ui.painter();

    p.fill(r, Corner::Capsule, bg);

    // Draw progress fill
    let progress_w =
        (w * (position_ms as f32 / duration_ms.max(1) as f32).clamp(0.0, 1.0)).max(2.0);
    p.fill(
        rect(r.min.x, r.min.y, progress_w, r.height()),
        Corner::Capsule,
        accent.alpha(0.70),
    );

    // Draw SponsorBlock color-coded segment markers
    for seg in segments {
        let x0 = r.min.x + w * (seg.start_ms as f32 / duration_ms.max(1) as f32).clamp(0.0, 1.0);
        let x1 = r.min.x + w * (seg.end_ms as f32 / duration_ms.max(1) as f32).clamp(0.0, 1.0);
        let seg_w = (x1 - x0).max(3.0);
        let col = rgb(seg.category.color_rgb(), 0.92);
        p.fill(rect(x0, r.min.y, seg_w, r.height()), 3.0, col);
    }

    // Draw chapter dividers
    for ch in chapters {
        let x = r.min.x + w * (ch.start_ms as f32 / duration_ms.max(1) as f32).clamp(0.0, 1.0);
        p.fill(
            rect(x, r.min.y, 2.0, r.height()),
            0.0,
            Color::WHITE.alpha(0.85),
        );
    }
}

/// Renders upgraded audiophile GPU visualizers using dynamic album art palettes,
/// mirrored spectrum gradients + gravity peak-hold caps, neon dual-layer oscilloscope,
/// and multi-band liquid aurora orbs.
fn paint_visualizer(app: &GlassTubeApp, ui: &mut Ui, r: Rect) {
    let primary = ui.ctx.theme.accent;
    let secondary = app
        .active_palette
        .map(|pal| rgb(pal.secondary, 1.0))
        .unwrap_or_else(|| rgb(app.config.accent.secondary_rgb(), 1.0));
    let stage_bg = if ui.ctx.theme.dark {
        Color::rgba(0.03, 0.03, 0.06, 0.48)
    } else {
        Color::rgba(0.06, 0.07, 0.12, 0.14)
    };
    let grid_col = if ui.ctx.theme.dark {
        Color::rgba(1.0, 1.0, 1.0, 0.07)
    } else {
        Color::rgba(0.0, 0.0, 0.0, 0.08)
    };

    let mut p = ui.painter();
    p.fill(r, 18.0, stage_bg);

    match app.visualizer_mode {
        VisualizerMode::SpectrumBars => {
            let pad_x = 12.0;
            let pad_top = 10.0;
            let pad_bot = 10.0;
            let inner_w = (r.width() - pad_x * 2.0).max(40.0);
            let inner_h = (r.height() - pad_top - pad_bot).max(32.0);
            let baseline_y = r.min.y + pad_top + inner_h * 0.78;
            let max_up_h = (baseline_y - (r.min.y + pad_top)).max(16.0);
            let max_ref_h = (r.max.y - pad_bot - baseline_y).max(6.0);

            // Subtle studio dB reference gridlines
            for frac in [0.25_f32, 0.55, 0.85] {
                let gy = baseline_y - max_up_h * frac;
                p.line(
                    vec2(r.min.x + pad_x, gy),
                    vec2(r.max.x - pad_x, gy),
                    0.8,
                    grid_col,
                );
            }
            p.line(
                vec2(r.min.x + pad_x, baseline_y),
                vec2(r.max.x - pad_x, baseline_y),
                1.0,
                primary.alpha(0.28),
            );

            let count = 32usize;
            let gap = 3.5;
            let bar_w = ((inner_w - gap * (count as f32 - 1.0)) / count as f32).max(2.5);

            for i in 0..count {
                // Blend bar color smoothly across the frequency spectrum (bass=primary -> treble=secondary).
                let t = i as f32 / (count - 1) as f32;
                let bar_top = blend_color(primary, secondary, t);
                let bar_bot = blend_color(secondary, primary, t * 0.5);

                let level = app.viz_smoothed[i].clamp(0.02, 1.0);
                let peak = app.viz_peaks[i].clamp(level, 1.0);
                let h = (level * max_up_h).max(3.0);
                let x = r.min.x + pad_x + i as f32 * (bar_w + gap);
                let y = baseline_y - h;

                // Soft behind-bar glow halo
                p.fill(
                    rect(x - 1.5, y - 2.0, bar_w + 3.0, h + 3.0),
                    4.0,
                    bar_top.alpha(0.18 * level),
                );
                // Main vibrant gradient bar
                p.gradient(
                    rect(x, y, bar_w, h),
                    Corner::Radius(3.0),
                    bar_top.alpha(0.95),
                    bar_bot.alpha(0.45),
                    vec2(0.0, 1.0),
                );
                // Floating gravity peak-hold LED cap
                let cap_y = (baseline_y - peak * max_up_h - 3.5).max(r.min.y + 4.0);
                p.fill(
                    rect(x, cap_y, bar_w, 2.5),
                    Corner::Capsule,
                    Color::WHITE.alpha(0.55 + 0.40 * peak),
                );
                // Translucent mirrored floor reflection
                let ref_h = (level * max_ref_h).max(1.5);
                p.gradient(
                    rect(x, baseline_y + 1.5, bar_w, ref_h),
                    Corner::Radius(2.0),
                    bar_bot.alpha(0.32),
                    bar_bot.alpha(0.0),
                    vec2(0.0, 1.0),
                );
            }
        }
        VisualizerMode::Oscilloscope => {
            let n = app.audio_telemetry.waveform.len();
            let mid_y = r.center().y;
            let amp = (r.height() * 0.42).max(12.0);
            let pad_x = 10.0;
            let inner_w = (r.width() - pad_x * 2.0).max(40.0);
            let step = inner_w / (n.saturating_sub(1).max(1) as f32);

            // Center axis & subtle energy curtain bars
            p.line(
                vec2(r.min.x + pad_x, mid_y),
                vec2(r.max.x - pad_x, mid_y),
                1.0,
                grid_col,
            );
            for (i, sample) in app.audio_telemetry.waveform.iter().enumerate() {
                let v = sample.clamp(-1.0, 1.0);
                let x = r.min.x + pad_x + i as f32 * step;
                let y = mid_y - v * amp;
                let t = i as f32 / (n.max(2) - 1) as f32;
                let c = blend_color(primary, secondary, t);
                let top = y.min(mid_y);
                let h = (y - mid_y).abs().max(1.0);
                p.fill(rect(x - 1.0, top, 2.0, h), 1.0, c.alpha(0.14));
            }

            // 3-layer luminous neon ribbon (outer glow -> mid harmonic -> crisp bright core)
            for i in 0..n.saturating_sub(1) {
                let a = vec2(
                    r.min.x + pad_x + i as f32 * step,
                    mid_y - app.audio_telemetry.waveform[i].clamp(-1.0, 1.0) * amp,
                );
                let b = vec2(
                    r.min.x + pad_x + (i + 1) as f32 * step,
                    mid_y - app.audio_telemetry.waveform[i + 1].clamp(-1.0, 1.0) * amp,
                );
                let t = i as f32 / (n.max(2) - 1) as f32;
                let col = blend_color(primary, secondary, t);
                p.line(a, b, 8.5, col.alpha(0.16));
                p.line(a, b, 3.8, col.alpha(0.48));
                p.line(a, b, 1.8, blend_color(col, Color::WHITE, 0.55).alpha(0.95));
            }
        }
        VisualizerMode::CircularHalo => {
            let center = r.center();
            let base_r = (r.height().min(r.width()) * 0.24).max(16.0);
            let max_ray = (r.height() * 0.22).max(14.0);
            let bass = app.audio_telemetry.bass;
            let ph = app.viz_phase;

            // Concentric reactive bass shockwave halo
            let halo_r = base_r * (1.0 + bass * 0.28);
            p.fill(
                Rect::from_center_size(center, vec2(halo_r * 2.4, halo_r * 2.4)),
                Corner::Capsule,
                primary.alpha(0.14 + bass * 0.16),
            );
            p.stroke(
                Rect::from_center_size(center, vec2(halo_r * 2.0, halo_r * 2.0)),
                Corner::Capsule,
                1.6,
                primary.alpha(0.45 + bass * 0.45),
            );

            // 64 radial frequency spokes spinning gently around the orbital core
            let count = 64usize;
            for i in 0..count {
                let frac = i as f32 / count as f32;
                let mirror = (frac * 2.0 - 1.0).abs();
                let b_idx = ((mirror * 31.0) as usize).min(31);
                let lvl = app.viz_smoothed[b_idx].clamp(0.05, 1.0);
                let ang = frac * std::f32::consts::TAU + ph * 0.22;
                let dir = vec2(ang.cos(), ang.sin());
                let a = center + dir * (base_r * 0.96);
                let b = center + dir * (base_r + lvl * max_ray * (1.0 + bass * 0.35));
                let col = blend_color(primary, secondary, mirror);
                p.line(a, b, 3.6, col.alpha(0.24));
                p.line(a, b, 1.8, blend_color(col, Color::WHITE, 0.35).alpha(0.92));
            }
        }
        VisualizerMode::AuroraRibbons => {
            let pad_x = 8.0;
            let inner_w = (r.width() - pad_x * 2.0).max(40.0);
            let ph = app.viz_phase;
            let bass = app.audio_telemetry.bass;
            let mids = app.audio_telemetry.mids;
            let treble = app.audio_telemetry.treble;
            let steps = 40usize;
            let dx = inner_w / (steps - 1) as f32;

            let ribbons = [
                (0.32_f32, bass, primary, 1.1_f32, 0.0_f32),
                (
                    0.52_f32,
                    mids,
                    blend_color(primary, secondary, 0.5),
                    1.6_f32,
                    1.7_f32,
                ),
                (0.70_f32, treble, secondary, 2.2_f32, 3.3_f32),
            ];

            for (y_frac, energy, col, freq, offset) in ribbons {
                let base_y = r.min.y + r.height() * y_frac;
                let amp = r.height() * (0.10 + energy * 0.20);
                let mut prev = vec2(r.min.x + pad_x, base_y);
                for s in 0..steps {
                    let t = s as f32 / (steps - 1) as f32;
                    let w_idx = ((t * 63.0) as usize).min(63);
                    let wv = app.audio_telemetry.waveform[w_idx] * 0.25;
                    let y = base_y
                        + (t * std::f32::consts::TAU * freq + ph * 1.4 + offset).sin() * amp
                        + wv * r.height() * 0.25;
                    let pt = vec2(
                        r.min.x + pad_x + s as f32 * dx,
                        y.clamp(r.min.y + 6.0, r.max.y - 6.0),
                    );
                    if s > 0 {
                        p.line(prev, pt, 10.0, col.alpha(0.14));
                        p.line(prev, pt, 4.2, col.alpha(0.42));
                        p.line(
                            prev,
                            pt,
                            1.6,
                            blend_color(col, Color::WHITE, 0.45).alpha(0.92),
                        );
                    }
                    prev = pt;
                }
            }
        }
        VisualizerMode::AmbientPulse => {
            let bass: f32 = app.viz_smoothed[0..6].iter().sum::<f32>() / 6.0;
            let mids: f32 = app.viz_smoothed[6..18].iter().sum::<f32>() / 12.0;
            let highs: f32 = app.viz_smoothed[18..32].iter().sum::<f32>() / 14.0;
            let ph = app.viz_phase;

            // Three audio-reactive orbiting aurora clouds (Sub-Bass, Midrange, Treble)
            let orbs = [
                (
                    vec2(
                        r.center().x + (ph * 0.7).cos() * r.width() * 0.24,
                        r.center().y + (ph * 0.5).sin() * r.height() * 0.16,
                    ),
                    (r.height() * (0.42 + bass * 0.52)).max(28.0),
                    primary,
                    0.34 + bass * 0.28,
                ),
                (
                    vec2(
                        r.center().x - (ph * 0.9 + 1.4).cos() * r.width() * 0.26,
                        r.center().y - (ph * 0.65).sin() * r.height() * 0.18,
                    ),
                    (r.height() * (0.36 + mids * 0.46)).max(24.0),
                    secondary,
                    0.30 + mids * 0.26,
                ),
                (
                    vec2(
                        r.center().x + (ph * 1.2 + 2.8).sin() * r.width() * 0.18,
                        r.center().y + (ph * 0.85).cos() * r.height() * 0.14,
                    ),
                    (r.height() * (0.28 + highs * 0.42)).max(20.0),
                    blend_color(primary, Color::WHITE, 0.35),
                    0.24 + highs * 0.32,
                ),
            ];

            for (center, radius, col, alpha) in orbs {
                // Soft concentric glow layers
                for layer in 0..3 {
                    let s = 1.0 + layer as f32 * 0.45;
                    let a = (alpha / (layer as f32 * 1.45 + 1.0)).clamp(0.03, 0.65);
                    let orb_r = Rect::from_center_size(center, vec2(radius * s * 1.6, radius * s));
                    p.fill(orb_r, Corner::Capsule, col.alpha(a));
                }
            }

            // Crisp harmonic pulse ring in the center reacting to bass transients
            let ring_r = (r.height() * (0.26 + bass * 0.30)).clamp(16.0, r.height() * 0.46);
            p.stroke(
                Rect::from_center_size(r.center(), vec2(ring_r * 2.2, ring_r * 1.4)),
                Corner::Capsule,
                1.6,
                Color::WHITE.alpha(0.18 + bass * 0.42),
            );
        }
        VisualizerMode::Off => {}
    }
}

fn blend_color(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    Color::rgba(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a + (b.a - a.a) * t,
    )
}

fn format_chapter_ts(ms: u64) -> String {
    let total = ms / 1000;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn compact_count(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}K", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}
