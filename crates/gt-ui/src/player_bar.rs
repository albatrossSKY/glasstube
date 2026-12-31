use gt_core::{AppCommand, LikeRating, NavSection, PlaybackStatus};
use rust_glass::prelude::*;

use crate::GlassTubeApp;
use crate::artwork::draw_artwork;
use crate::media::show_full_text_tooltip;

fn format_ms(ms: u64) -> String {
    let total_secs = ms / 1000;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{mins}:{secs:02}")
}

pub(crate) fn show_player_bar(app: &mut GlassTubeApp, ctx: &mut Context, bar_rect: Rect) {
    Panel::new("player_bar", bar_rect)
        .corner(Corner::Radius(28.0))
        .padding(12.0)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                // Active track thumbnail (click to toggle Immersive Lyrics / Video view)
                let active_art = app
                    .active_track
                    .as_ref()
                    .and_then(|t| t.thumbnail_url.clone());
                if draw_artwork(
                    ui,
                    &mut app.artwork,
                    &app.cmd_tx,
                    active_art.as_deref(),
                    vec2(52.0, 52.0),
                    12.0,
                    false,
                )
                .clicked()
                {
                    app.show_immersive = !app.show_immersive;
                }
                ui.space(8.0);

                // Real Transport controls with AccessKit screen-reader labels
                let prev_r = ui.add(Button::icon_only(Icon::Backward));
                ui.ctx.access_label(prev_r.id, "Previous Track");
                if prev_r.clicked() {
                    app.send_command(AppCommand::PrevTrack);
                }

                if app.playback.status == PlaybackStatus::Buffering {
                    ui.spinner();
                } else {
                    let (play_icon, play_a11y) = match app.playback.status {
                        PlaybackStatus::Playing => (Icon::Pause, "Pause"),
                        _ => (Icon::Play, "Play"),
                    };
                    let play_r = ui.add(Button::icon_only(play_icon).prominent());
                    ui.ctx.access_label(play_r.id, play_a11y);
                    if play_r.clicked() {
                        app.send_command(AppCommand::TogglePlayPause);
                    }
                }

                let next_r = ui.add(Button::icon_only(Icon::Forward));
                ui.ctx.access_label(next_r.id, "Next Track");
                if next_r.clicked() {
                    app.send_command(AppCommand::NextTrack);
                }

                ui.space(10.0);

                let nothing_playing = app.config.language.str_nothing_playing();
                let (track_title, full_title, track_sub, full_sub, track_vid, track_liked) =
                    match &app.active_track {
                        Some(t) => (
                            t.title.clone(),
                            t.title.clone(),
                            t.subtitle.clone(),
                            t.subtitle.clone(),
                            t.video_id.clone(),
                            t.like_rating == LikeRating::Like,
                        ),
                        None => (
                            nothing_playing.to_string(),
                            String::new(),
                            "Click any song or press Ctrl+K".to_string(),
                            String::new(),
                            None,
                            false,
                        ),
                    };

                let dur_ms = app.playback.duration_ms;
                let live_frac = if dur_ms > 0 {
                    (app.playback.position_ms.min(dur_ms) as f32 / dur_ms as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let mut frac = app.seek_scrub_frac.unwrap_or(live_frac);
                let display_pos_ms = if dur_ms > 0 {
                    (frac * dur_ms as f32).round() as u64
                } else {
                    0
                };

                let signal_badge = match app.playback.signal_path.bit_depth {
                    Some(bd) => format!(
                        "{} {bd}b/{:.1}k",
                        app.playback.signal_path.codec,
                        app.playback.signal_path.sample_rate_hz as f32 / 1000.0
                    ),
                    None => format!(
                        "{}{}",
                        app.playback.signal_path.codec,
                        app.playback
                            .signal_path
                            .bitrate_kbps
                            .map(|b| format!(" {b}k"))
                            .unwrap_or_default()
                    ),
                };

                // Track info & extended interactive seek scrub bar with live sliding timestamp.
                // Every row inside `Fill` is bounded to the floored `fill_w` with pixel-exact
                // text truncation so layout settles cleanly across all OS fonts (Segoe UI, SF Pro, DejaVu).
                Fill::new().min(100.0).max(760.0).show(ui, |ui| {
                    let fill_w = ui.available_width().clamp(80.0, 740.0).floor();
                    let ab_label = if (app.playback.ab_loop_start_ms.is_some()
                        || app.playback.ab_loop_end_ms.is_some())
                        && bar_rect.width() >= 760.0
                        && fill_w >= 260.0
                    {
                        let a_str = app
                            .playback
                            .ab_loop_start_ms
                            .map(format_ms)
                            .unwrap_or_else(|| "0:00".into());
                        let b_str = app
                            .playback
                            .ab_loop_end_ms
                            .map(format_ms)
                            .unwrap_or_else(|| "…".into());
                        Some(format!("A–B {a_str}–{b_str} ×"))
                    } else {
                        None
                    };
                    let spd_label = if ((app.sound_lab.speed - 1.0).abs() > 0.02
                        || dur_ms >= 600_000)
                        && bar_rect.width() >= 720.0
                        && fill_w >= 200.0
                    {
                        Some(
                            format!("{:.2}×", app.sound_lab.speed)
                                .replace(".00×", "×")
                                .replace(".50×", ".5×"),
                        )
                    } else {
                        None
                    };

                    if ab_label.is_none() && spd_label.is_none() {
                        let t_r = ui.allocate_response(vec2(fill_w, 18.0), Sense::Hover);
                        let t_layout =
                            ui.layout_text(&track_title, &TextStyle::new(13.5).truncate(fill_w));
                        let fg = ui.surface.text_color();
                        ui.painter().text(
                            vec2(t_r.rect.min.x, t_r.rect.center().y - t_layout.size.y * 0.5),
                            &t_layout,
                            fg,
                        );
                        if !full_title.is_empty() {
                            show_full_text_tooltip(ui, &t_r, &full_title);
                        }
                    } else {
                        let pill_style = TextStyle::new(11.0);
                        let ab_w = ab_label
                            .as_deref()
                            .map(|lbl| ui.layout_text(lbl, &pill_style).size.x.ceil() + 18.0 + 8.0)
                            .unwrap_or(0.0);
                        let spd_w = spd_label
                            .as_deref()
                            .map(|lbl| ui.layout_text(lbl, &pill_style).size.x.ceil() + 18.0 + 8.0)
                            .unwrap_or(0.0);
                        let title_w = (fill_w - ab_w - spd_w).max(40.0).floor();
                        ui.horizontal(|ui| {
                            let t_r = ui.allocate_response(vec2(title_w, 18.0), Sense::Hover);
                            let t_layout = ui
                                .layout_text(&track_title, &TextStyle::new(13.5).truncate(title_w));
                            let fg = ui.surface.text_color();
                            ui.painter().text(
                                vec2(t_r.rect.min.x, t_r.rect.center().y - t_layout.size.y * 0.5),
                                &t_layout,
                                fg,
                            );
                            if !full_title.is_empty() {
                                show_full_text_tooltip(ui, &t_r, &full_title);
                            }
                            if let Some(ref lbl) = ab_label {
                                let ab_r = player_badge_pill(ui, "ab_loop_pill", lbl, true);
                                show_full_text_tooltip(
                                    ui,
                                    &ab_r,
                                    "Click to clear A–B section loop",
                                );
                                if ab_r.clicked() {
                                    app.send_command(AppCommand::SetAbLoop {
                                        start_ms: None,
                                        end_ms: None,
                                    });
                                }
                            }
                            if let Some(ref lbl) = spd_label {
                                let spd_r = player_badge_pill(ui, "speed_cycle_pill", lbl, false);
                                show_full_text_tooltip(
                                    ui,
                                    &spd_r,
                                    "Cycle playback speed (1× → 1.25× → 1.5× → 2×)",
                                );
                                if spd_r.clicked() {
                                    let next_spd = if app.sound_lab.speed < 1.15 {
                                        1.25
                                    } else if app.sound_lab.speed < 1.40 {
                                        1.5
                                    } else if app.sound_lab.speed < 1.85 {
                                        2.0
                                    } else {
                                        1.0
                                    };
                                    app.sound_lab.speed = next_spd;
                                    app.sound_lab.preserve_pitch = (next_spd - 1.0).abs() > 0.02;
                                    app.push_sound_lab();
                                }
                            }
                        });
                    }
                    if bar_rect.width() >= 560.0 {
                        let sub_r = ui.allocate_response(vec2(fill_w, 15.0), Sense::Hover);
                        let time_str = if bar_rect.width() >= 620.0 {
                            format!("{} / {}", format_ms(display_pos_ms), format_ms(dur_ms))
                        } else {
                            String::new()
                        };
                        let cap_style = TextStyle::new(11.5);
                        let time_layout = if !time_str.is_empty() {
                            Some(ui.layout_text(&time_str, &cap_style))
                        } else {
                            None
                        };
                        let time_w = time_layout.as_ref().map(|l| l.size.x + 10.0).unwrap_or(0.0);
                        let sub_max = (fill_w - time_w).max(24.0);
                        let sub_layout =
                            ui.layout_text(&track_sub, &TextStyle::new(11.5).truncate(sub_max));
                        let cap_col = ui.surface.secondary_color();
                        {
                            let mut p = ui.painter();
                            p.text(
                                vec2(
                                    sub_r.rect.min.x,
                                    sub_r.rect.center().y - sub_layout.size.y * 0.5,
                                ),
                                &sub_layout,
                                cap_col,
                            );
                            if let Some(tl) = time_layout {
                                p.text(
                                    vec2(
                                        (sub_r.rect.max.x - tl.size.x).max(sub_r.rect.min.x),
                                        sub_r.rect.center().y - tl.size.y * 0.5,
                                    ),
                                    &tl,
                                    cap_col,
                                );
                            }
                        }
                        if !full_sub.is_empty() {
                            show_full_text_tooltip(ui, &sub_r, &full_sub);
                        }
                    }
                    let r = ui.add(Slider::new(&mut frac, 0.0..=1.0).width(fill_w));
                    ui.ctx.access_label(r.id, "Playback Position");

                    let track_span = (r.rect.width() - 37.0).max(1.0);
                    // Paint glowing A–B loop highlight & markers cleanly over the seek track!
                    if dur_ms > 0
                        && (app.playback.ab_loop_start_ms.is_some()
                            || app.playback.ab_loop_end_ms.is_some())
                    {
                        let accent = ui.ctx.theme.accent;
                        let x_for = |ms: u64| {
                            r.rect.min.x
                                + 18.5
                                + track_span * (ms as f32 / dur_ms as f32).clamp(0.0, 1.0)
                        };
                        let mut p = ui.painter();
                        if let (Some(a_ms), Some(b_ms)) =
                            (app.playback.ab_loop_start_ms, app.playback.ab_loop_end_ms)
                        {
                            let xa = x_for(a_ms);
                            let xb = x_for(b_ms).max(xa + 3.0);
                            p.fill(
                                rect(xa, r.rect.center().y - 4.0, xb - xa, 8.0),
                                Corner::Capsule,
                                accent.alpha(0.38),
                            );
                        }
                        if let Some(a_ms) = app.playback.ab_loop_start_ms {
                            let xa = x_for(a_ms);
                            p.line(
                                vec2(xa, r.rect.min.y + 4.0),
                                vec2(xa, r.rect.max.y - 4.0),
                                2.2,
                                Color::WHITE.alpha(0.92),
                            );
                        }
                        if let Some(b_ms) = app.playback.ab_loop_end_ms {
                            let xb = x_for(b_ms);
                            p.line(
                                vec2(xb, r.rect.min.y + 4.0),
                                vec2(xb, r.rect.max.y - 4.0),
                                2.2,
                                accent.alpha(0.95),
                            );
                        }
                    }
                    if r.held {
                        app.seek_scrub_frac = Some(frac);
                        if dur_ms > 0 {
                            let scrub_ms = (frac * dur_ms as f32).round() as u64;
                            let thumb_x = r.rect.min.x + 18.5 + track_span * frac;
                            let anchor = rect(
                                (thumb_x - 24.0)
                                    .clamp(r.rect.min.x, (r.rect.max.x - 48.0).max(r.rect.min.x)),
                                r.rect.min.y,
                                48.0,
                                r.rect.height(),
                            );
                            tooltip(
                                ui.ctx,
                                r.id,
                                anchor,
                                &format!("{} / {}", format_ms(scrub_ms), format_ms(dur_ms)),
                            );
                        }
                    } else if let Some(pending_frac) = app.seek_scrub_frac.take() {
                        if dur_ms > 0 {
                            let seek_ms = (pending_frac * dur_ms as f32).round() as u64;
                            app.send_command(AppCommand::SeekToMs(seek_ms));
                        }
                    } else if r.changed && dur_ms > 0 {
                        let seek_ms = (frac * dur_ms as f32).round() as u64;
                        app.send_command(AppCommand::SeekToMs(seek_ms));
                    } else if r.hovered
                        && dur_ms > 0
                        && let Some(ptr) = ui.ctx.input.pointer
                    {
                        let hover_frac =
                            ((ptr.x - (r.rect.min.x + 18.5)) / track_span).clamp(0.0, 1.0);
                        let hover_ms = (hover_frac * dur_ms as f32).round() as u64;
                        let anchor = rect(
                            (ptr.x - 24.0)
                                .clamp(r.rect.min.x, (r.rect.max.x - 48.0).max(r.rect.min.x)),
                            r.rect.min.y,
                            48.0,
                            r.rect.height(),
                        );
                        tooltip(
                            ui.ctx,
                            r.id,
                            anchor,
                            &format!("{} / {}", format_ms(hover_ms), format_ms(dur_ms)),
                        );
                    }
                });

                // Immersive Lyrics / Video toggle button
                let imm_btn = if app.show_immersive {
                    Button::icon_only(Icon::Mic).prominent()
                } else {
                    Button::icon_only(Icon::Mic)
                };
                let imm_r = ui.add(imm_btn);
                ui.ctx
                    .access_label(imm_r.id, "Toggle Immersive Lyrics and Video");
                if imm_r.clicked() {
                    app.show_immersive = !app.show_immersive;
                }

                // Cache active track for offline playback
                if let Some(track) = app.active_track.clone()
                    && track
                        .video_id
                        .as_deref()
                        .is_some_and(|v| !v.starts_with("local:"))
                {
                    let dl_r = ui.add(Button::icon_only(Icon::Download));
                    ui.ctx
                        .access_label(dl_r.id, "Download Track for Offline Playback");
                    if dl_r.clicked() {
                        app.send_command(AppCommand::CacheTrackOffline(track));
                    }
                }

                // Interactive Signal Path / Output Device badge
                if bar_rect.width() >= 700.0 {
                    let clicked = if app.show_signal_popover {
                        ui.prominent_button(&signal_badge).clicked()
                    } else {
                        ui.button(&signal_badge).clicked()
                    };
                    if clicked {
                        app.show_signal_popover = !app.show_signal_popover;
                        if app.show_signal_popover {
                            app.send_command(AppCommand::ListOutputDevices);
                        }
                    }
                }

                if let Some(vid) = track_vid
                    && app.is_signed_in()
                {
                    let btn = if track_liked {
                        Button::icon_only(Icon::Heart).prominent()
                    } else {
                        Button::icon_only(Icon::Heart)
                    };
                    if ui.add(btn).clicked() {
                        app.send_command(AppCommand::RateTrack {
                            video_id: vid,
                            rating: if track_liked {
                                LikeRating::Indifferent
                            } else {
                                LikeRating::Like
                            },
                        });
                    }
                }

                // Visualizer Studio toggle button
                let in_viz = app.active_nav == NavSection::Visualizer && !app.has_open_detail();
                let v_btn = if in_viz {
                    Button::icon_only(Icon::Palette).prominent()
                } else {
                    Button::icon_only(Icon::Palette)
                };
                let v_r = ui.add(v_btn);
                ui.ctx.access_label(v_r.id, "Visualizer Studio");
                show_full_text_tooltip(ui, &v_r, "Visualizer Studio (V)");
                if v_r.clicked() {
                    app.show_immersive = false;
                    app.navigate_to(NavSection::Visualizer);
                }

                // Cast to Speakers & TVs button (Chromecast, AirPlay, DLNA)
                if bar_rect.width() >= 960.0 {
                    let casting = app.cast_state.active_device.is_some();
                    let cast_btn = if casting || app.show_cast_popover {
                        Button::new("Cast").small().prominent()
                    } else {
                        Button::new("Cast").small()
                    };
                    let cast_r = ui.add(cast_btn);
                    ui.ctx.access_label(cast_r.id, "Cast to Speakers and TVs");
                    let cast_tip = app
                        .cast_state
                        .active_device
                        .as_ref()
                        .map(|d| format!("Casting to {} ({})", d.name, d.protocol.label()))
                        .unwrap_or_else(|| {
                            "Cast audio to Chromecast, AirPlay, or DLNA speakers & TVs".into()
                        });
                    show_full_text_tooltip(ui, &cast_r, &cast_tip);
                    if cast_r.clicked() {
                        app.show_cast_popover = !app.show_cast_popover;
                        if app.show_cast_popover {
                            app.show_signal_popover = false;
                            app.send_command(AppCommand::DiscoverCastDevices);
                        }
                    }
                }

                // Floating Mini-Player & Desktop Floating Lyrics companion toggles
                if bar_rect.width() >= 1320.0 {
                    let mini_btn = if app.mini_player_open {
                        Button::new("Mini").small().prominent()
                    } else {
                        Button::new("Mini").small()
                    };
                    let mini_r = ui.add(mini_btn);
                    ui.ctx
                        .access_label(mini_r.id, "Toggle Floating Mini-Player");
                    show_full_text_tooltip(
                        ui,
                        &mini_r,
                        "Floating Always-On-Top Liquid Glass Mini-Player",
                    );
                    if mini_r.clicked() {
                        app.send_command(AppCommand::ToggleMiniPlayer);
                    }

                    let lyr_btn = if app.desktop_lyrics_open {
                        Button::new("Overlay").small().prominent()
                    } else {
                        Button::new("Overlay").small()
                    };
                    let lyr_r = ui.add(lyr_btn);
                    ui.ctx
                        .access_label(lyr_r.id, "Toggle Desktop Floating Lyrics");
                    show_full_text_tooltip(ui, &lyr_r, "Desktop Floating Karaoke Lyrics Overlay");
                    if lyr_r.clicked() {
                        app.send_command(AppCommand::ToggleDesktopLyrics);
                    }
                }

                // Queue drawer toggle button
                let q_btn = if app.show_queue {
                    Button::icon_only(Icon::Layers).prominent()
                } else {
                    Button::icon_only(Icon::Layers)
                };
                if ui.add(q_btn).clicked() {
                    app.show_queue = !app.show_queue;
                }

                ui.space(6.0);

                // Extended Volume + Mute control with live percentage indicator
                if bar_rect.width() >= 820.0 {
                    let mute_btn = if app.playback.muted {
                        Button::icon_only(Icon::Volume).prominent()
                    } else {
                        Button::icon_only(Icon::Volume)
                    };
                    if ui.add(mute_btn).clicked() {
                        app.send_command(AppCommand::ToggleMute);
                    }
                    let vol_w = if bar_rect.width() >= 1360.0 {
                        204.0
                    } else if bar_rect.width() >= 1120.0 {
                        136.0
                    } else {
                        124.0
                    };
                    let vol = ui.add(Slider::new(&mut app.config.volume, 0.0..=1.0).width(vol_w));
                    ui.ctx.access_label(vol.id, "Volume");
                    if vol.changed {
                        app.mark_config_dirty();
                        let v = app.config.volume;
                        app.send_command(AppCommand::SetVolume(v));
                    }
                    if vol.held || vol.hovered {
                        let pct = (app.config.volume.clamp(0.0, 1.0) * 100.0).round() as u32;
                        let track_span = (vol.rect.width() - 37.0).max(1.0);
                        let thumb_x =
                            vol.rect.min.x + 18.5 + track_span * app.config.volume.clamp(0.0, 1.0);
                        let anchor = rect(
                            (thumb_x - 20.0)
                                .clamp(vol.rect.min.x, (vol.rect.max.x - 40.0).max(vol.rect.min.x)),
                            vol.rect.min.y,
                            40.0,
                            vol.rect.height(),
                        );
                        let tip = if app.playback.muted {
                            format!("Muted ({pct}%)")
                        } else {
                            format!("{pct}%")
                        };
                        tooltip(ui.ctx, vol.id, anchor, &tip);
                    }
                    let vol_pct = (app.config.volume.clamp(0.0, 1.0) * 100.0).round() as u32;
                    let pct_label = if app.playback.muted {
                        "Mute".to_string()
                    } else {
                        format!("{vol_pct:>3}%")
                    };
                    ui.vertical(38.0, |ui| {
                        ui.caption(&pct_label);
                    });
                }
            });
        });
}

/// Paints a compact 18px-tall clickable glass badge pill inside the Player Bar header row
/// so A–B loop and playback speed badges never push the seek slider downward.
fn player_badge_pill(ui: &mut Ui, _id_salt: &str, text: &str, active: bool) -> Response {
    let style = TextStyle::new(11.0);
    let layout = ui.layout_text(text, &style);
    let w = (layout.size.x + 14.0).max(34.0);
    let resp = ui.allocate_response(vec2(w, 18.0), Sense::Click);
    let r = resp.rect;
    let accent = ui.ctx.theme.accent;
    let fill = if active {
        accent.alpha(if resp.hovered { 0.42 } else { 0.30 })
    } else if resp.hovered {
        Color::WHITE.alpha(0.18)
    } else {
        Color::WHITE.alpha(0.10)
    };
    let border = if active {
        accent.alpha(0.65)
    } else {
        Color::WHITE.alpha(0.22)
    };
    let mut p = ui.painter();
    p.fill(r, Corner::Capsule, fill);
    p.stroke(r, Corner::Capsule, 1.0, border);
    p.text(
        vec2(
            r.center().x - layout.size.x * 0.5,
            r.center().y - layout.size.y * 0.5,
        ),
        &layout,
        Color::WHITE.alpha(0.95),
    );
    resp
}
