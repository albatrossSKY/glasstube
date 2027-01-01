use gt_core::{AppCommand, PlaybackStatus, RepeatMode};
use rust_glass::context::{Cursor, Order};
use rust_glass::prelude::*;

use crate::GlassTubeApp;
use crate::artwork::draw_artwork;
use crate::media::{paint_live_eq_bars, show_full_text_tooltip, truncate_str};

/// Renders the floating Liquid-Glass "Up Next" Queue, Radio Tuning Chips, and Sleep Timer drawer.
pub fn show_queue_drawer(app: &mut GlassTubeApp, ctx: &mut Context, drawer_rect: Rect) {
    let has_chips = !app.queue.radio_chips.is_empty();
    let header_reserve = if has_chips { 226.0 } else { 174.0 };
    let list_h = (drawer_rect.height() - header_reserve).max(120.0);

    Panel::new("queue_drawer", drawer_rect)
        .order(Order::Window)
        .padding(16.0)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.strong("Up Next");
                ui.spacer();
                if ui.add(Button::icon_only(Icon::Close)).clicked() {
                    app.show_queue = false;
                }
            });
            ui.space(6.0);

            // Queue mode controls: Shuffle, Repeat, Auto-DJ Harmonic Sort
            ui.horizontal(|ui| {
                let shuffle_clicked = if app.queue.shuffle {
                    ui.prominent_button("Shuffle").clicked()
                } else {
                    ui.button("Shuffle").clicked()
                };
                if shuffle_clicked {
                    app.send_command(AppCommand::ToggleShuffle);
                }

                let repeat_clicked = if app.queue.repeat != RepeatMode::Off {
                    ui.prominent_button(app.queue.repeat.label()).clicked()
                } else {
                    ui.button(app.queue.repeat.label()).clicked()
                };
                if repeat_clicked {
                    app.send_command(AppCommand::CycleRepeat);
                }

                let dj_r = ui.add(Button::new("Auto-DJ").icon(Icon::Flash).small().clear());
                show_full_text_tooltip(
                    ui,
                    &dj_r,
                    "Open Advanced Playlist Intelligence Studio (Energy Curves, BPM/Key Flow & Visual Preview)",
                );
                if dj_r.clicked() {
                    app.show_queue = false;
                    app.navigate_to(gt_core::NavSection::SoundLab);
                    app.request_playlist_intelligence_preview();
                }
            });

            ui.space(4.0);
            ui.horizontal(|ui| {
                let mut autoplay = app.queue.autoplay;
                if ui.toggle(&mut autoplay, "Autoplay similar").changed {
                    app.send_command(AppCommand::ToggleAutoplay);
                }
                ui.spacer();
                if !app.queue.items.is_empty() && ui.button("Clear").clicked() {
                    app.send_command(AppCommand::QueueClear);
                }
            });

            // Sleep timer controls
            ui.space(6.0);
            ui.horizontal(|ui| {
                let timer_label = match app.queue.sleep_timer_remaining_secs {
                    Some(secs) => format!("Sleep {:02}:{:02}", secs / 60, secs % 60),
                    None => "Sleep Timer".to_string(),
                };
                ui.caption(&timer_label);
                ui.spacer();
                for mins in [15u64, 30, 60] {
                    if ui.button(&format!("{mins}m")).clicked() {
                        app.send_command(AppCommand::SetSleepTimer(Some(mins)));
                    }
                }
                if app.queue.sleep_timer_remaining_secs.is_some() && ui.button("Off").clicked() {
                    app.send_command(AppCommand::SetSleepTimer(None));
                }
            });

            // Wake-Up Alarm partner strip
            ui.space(4.0);
            ui.horizontal(|ui| {
                let next_alarm_label = app
                    .alarms
                    .iter()
                    .find(|a| a.enabled)
                    .map(|a| format!("Wake Alarm {} · {}", a.time_string(), a.days_summary()))
                    .unwrap_or_else(|| "Wake Alarm Off".to_string());
                ui.caption(&next_alarm_label);
                ui.spacer();
                if ui.button("Alarms").clicked() {
                    app.show_alarm_editor = true;
                    app.navigate_to(gt_core::NavSection::Settings);
                }
            });

            // YouTube Music "Up Next" Radio Tuning Chips (All, Familiar, Discover, Deep Cuts...)
            if !app.queue.radio_chips.is_empty() {
                ui.space(8.0);
                let chips = app.queue.radio_chips.clone();
                ScrollArea::horizontal()
                    .id("queue_radio_chips")
                    .height(40.0)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            for chip in &chips {
                                let active = chip.is_selected
                                    || (app.queue.active_radio_params.is_some()
                                        && app.queue.active_radio_params == chip.params);
                                let clicked = if active {
                                    ui.prominent_button(&chip.label).clicked()
                                } else {
                                    ui.button(&chip.label).clicked()
                                };
                                if clicked {
                                    app.send_command(AppCommand::SelectRadioChip(
                                        chip.params.clone(),
                                    ));
                                }
                            }
                        });
                    });
            }

            ui.space(8.0);
            ui.separator();
            ui.space(8.0);

            if app.queue.items.is_empty() {
                ui.card(|ui| {
                    ui.strong("Queue is empty");
                    ui.caption("Play any song, album, or playlist to populate Up Next.");
                });
                return;
            }

            let items = app.queue.items.clone();
            let current_idx = app.queue.current_index;
            let is_playing = app.playback.status == PlaybackStatus::Playing;
            let pointer = ui.ctx.input.pointer;
            let mut drag_from = app.queue_drag_from.filter(|&i| i < items.len());
            let mut next_hover = app.queue_drag_hover;

            if drag_from.is_some() {
                ui.ctx.cursor = Cursor::Grab;
            }

            let mut row_rects: Vec<(usize, Rect)> = Vec::with_capacity(items.len());

            ScrollArea::new()
                .id("queue_items_scroll")
                .height(list_h)
                .fade(12.0, 20.0)
                .show(ui, |ui| {
                    for (idx, q_item) in items.iter().enumerate() {
                        let is_current = current_idx == Some(idx);
                        let is_dragging_this = drag_from == Some(idx);
                        if idx > 0 {
                            ui.separator();
                        }

                        // Highlight drop insertion line ABOVE this row when dragging upward
                        let accent = ui.ctx.theme.accent;
                        let show_drop_before =
                            drag_from.is_some_and(|from| next_hover == Some(idx) && idx < from);
                        let show_drop_after =
                            drag_from.is_some_and(|from| next_hover == Some(idx) && idx > from);

                        let row_w = ui.available_width();
                        let mut row_rect = rect(0.0, 0.0, 0.0, 0.0);
                        ui.horizontal(|ui| {
                            // Drag handle (6-dot tactile grip)
                            let grip_r = ui.allocate_response(vec2(18.0, 38.0), Sense::Drag);
                            row_rect =
                                rect(grip_r.rect.min.x, grip_r.rect.min.y - 4.0, row_w, 56.0);
                            let grip_hovered =
                                grip_r.hovered || pointer.is_some_and(|p| grip_r.rect.contains(p));
                            if grip_hovered || is_dragging_this {
                                ui.ctx.cursor = Cursor::Grab;
                            }
                            if (grip_r.pressed || (grip_hovered && ui.ctx.input.pressed))
                                && drag_from.is_none()
                            {
                                drag_from = Some(idx);
                                next_hover = Some(idx);
                            }
                            {
                                let dot_col = if is_dragging_this || grip_hovered {
                                    accent
                                } else {
                                    ui.surface.secondary_color().alpha(0.65)
                                };
                                let cx = grip_r.rect.center().x;
                                let cy = grip_r.rect.center().y;
                                let mut p = ui.painter();
                                for dy in [-6.0_f32, 0.0, 6.0] {
                                    for dx in [-2.6_f32, 2.6] {
                                        let dot = Rect::from_center_size(
                                            vec2(cx + dx, cy + dy),
                                            vec2(2.6, 2.6),
                                        );
                                        p.fill(dot, Corner::Capsule, dot_col);
                                    }
                                }
                            }
                            show_full_text_tooltip(ui, &grip_r, "Drag to reorder");

                            let art_r = draw_artwork(
                                ui,
                                &mut app.artwork,
                                &app.cmd_tx,
                                q_item.item.thumbnail_url.as_deref(),
                                vec2(38.0, 38.0),
                                8.0,
                                false,
                            );
                            if is_current {
                                {
                                    let mut p = ui.painter();
                                    p.fill(art_r.rect, 8.0, Color::black(0.36));
                                }
                                paint_live_eq_bars(
                                    ui,
                                    art_r.rect.shrink(9.0),
                                    is_playing,
                                    app.viz_phase,
                                    &app.viz_smoothed,
                                    Color::WHITE,
                                );
                            }
                            if art_r.clicked() {
                                app.send_command(AppCommand::QueueJump(idx));
                            }
                            ui.space(6.0);

                            Fill::new().min(96.0).show(ui, |ui| {
                                let title = truncate_str(&q_item.item.title, 20);
                                let title_r = if is_current {
                                    ui.prominent_button(&title)
                                } else {
                                    ui.button(&title)
                                };
                                show_full_text_tooltip(ui, &title_r, &q_item.item.title);
                                if title_r.clicked() {
                                    app.send_command(AppCommand::QueueJump(idx));
                                }
                                let sub_r = ui.caption(&truncate_str(&q_item.item.subtitle, 22));
                                show_full_text_tooltip(ui, &sub_r, &q_item.item.subtitle);
                            });

                            if idx > 0 && ui.add(Button::icon_only(Icon::ChevronUp)).clicked() {
                                app.send_command(AppCommand::QueueMove {
                                    from: idx,
                                    to: idx - 1,
                                });
                            }
                            if ui.add(Button::icon_only(Icon::Close)).clicked() {
                                app.send_command(AppCommand::QueueRemove(q_item.queue_id));
                            }
                        });

                        let r = row_rect;
                        row_rects.push((idx, r));

                        // Visual feedback while dragging this item or hovering drop boundary
                        if is_dragging_this {
                            let mut p = ui.painter();
                            p.fill(r, Corner::Radius(10.0), accent.alpha(0.16));
                            p.stroke(r, Corner::Radius(10.0), 1.4, accent.alpha(0.75));
                        }
                        if show_drop_before {
                            let y = r.min.y - 1.5;
                            let mut p = ui.painter();
                            p.line(vec2(r.min.x + 6.0, y), vec2(r.max.x - 6.0, y), 2.5, accent);
                            p.fill(
                                Rect::from_center_size(vec2(r.min.x + 6.0, y), vec2(6.0, 6.0)),
                                Corner::Capsule,
                                accent,
                            );
                        } else if show_drop_after {
                            let y = r.max.y + 1.5;
                            let mut p = ui.painter();
                            p.line(vec2(r.min.x + 6.0, y), vec2(r.max.x - 6.0, y), 2.5, accent);
                            p.fill(
                                Rect::from_center_size(vec2(r.min.x + 6.0, y), vec2(6.0, 6.0)),
                                Corner::Capsule,
                                accent,
                            );
                        }

                        // Right-click opens Liquid Glass context menu for this queued item
                        if ui.ctx.input.secondary_clicked
                            && let Some(pos) = pointer
                            && r.contains(pos)
                        {
                            app.open_context_menu(q_item.item.clone(), pos, Some(q_item.queue_id));
                        }
                    }
                });

            // Update active drag target from pointer Y and commit reorder on release
            if let Some(from_idx) = drag_from {
                if let Some(pos) = pointer
                    && !row_rects.is_empty()
                {
                    let mut best = from_idx;
                    let mut best_dist = f32::MAX;
                    for &(idx, r) in &row_rects {
                        let d = (pos.y - r.center().y).abs();
                        if d < best_dist {
                            best_dist = d;
                            best = idx;
                        }
                    }
                    next_hover = Some(best);
                }

                if !ui.ctx.input.down {
                    if let Some(to_idx) = next_hover
                        && to_idx != from_idx
                        && to_idx < items.len()
                    {
                        app.send_command(AppCommand::QueueMove {
                            from: from_idx,
                            to: to_idx,
                        });
                    }
                    app.queue_drag_from = None;
                    app.queue_drag_hover = None;
                } else {
                    app.queue_drag_from = Some(from_idx);
                    app.queue_drag_hover = next_hover;
                }
            } else {
                app.queue_drag_from = None;
                app.queue_drag_hover = None;
            }
        });
}

/// Floating Liquid-Glass Signal Path & Audio Output Device popover.
pub fn show_signal_popover(app: &mut GlassTubeApp, ctx: &mut Context, anchor_rect: Rect) {
    Panel::new("signal_path_popover", anchor_rect)
        .order(Order::Popup)
        .padding(18.0)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.strong("Audio Signal Path");
                ui.spacer();
                if ui.add(Button::icon_only(Icon::Close)).clicked() {
                    app.show_signal_popover = false;
                }
            });
            ui.space(6.0);

            let sp = &app.playback.signal_path;
            ui.card(|ui| {
                ui.label(&format!("Source: {}", sp.source_label));
                ui.label(&format!(
                    "Format: {} · {:.1} kHz{}",
                    sp.codec,
                    sp.sample_rate_hz as f32 / 1000.0,
                    sp.bitrate_kbps
                        .map(|b| format!(" · {b} kbps"))
                        .unwrap_or_default()
                ));
                if let Some(db) = app.playback.loudness_db {
                    ui.caption(&format!("Loudness Normalization: {db:+.1} dB"));
                }
                if let Some(src) = &app.playback.resolver_source {
                    ui.caption(&format!("Stream Resolver: {src}"));
                }
                let bp = &app.playback.bit_perfect_status;
                if !bp.reason.is_empty() {
                    ui.caption(&bp.reason);
                } else {
                    ui.caption("Output: System Mixer");
                }
            });

            ui.space(10.0);
            ui.horizontal(|ui| {
                ui.strong("Output Device");
                ui.spacer();
                if ui.button("Refresh").clicked() {
                    app.send_command(AppCommand::ListOutputDevices);
                }
            });
            ui.space(4.0);

            let active_dev = app.selected_output_device.clone();
            let devices = app.output_devices.clone();

            ScrollArea::new()
                .id("signal_devices_scroll")
                .height(120.0)
                .show(ui, |ui| {
                    let is_default = active_dev.is_none();
                    let clicked = if is_default {
                        ui.prominent_button("✓ System Default").clicked()
                    } else {
                        ui.button("System Default").clicked()
                    };
                    if clicked && !is_default {
                        app.selected_output_device = None;
                        app.send_command(AppCommand::SelectOutputDevice(None));
                    }

                    for dev in &devices {
                        let is_selected = active_dev.as_deref() == Some(dev.as_str());
                        let label = if is_selected {
                            format!("✓ {dev}")
                        } else {
                            dev.clone()
                        };
                        let clicked = if is_selected {
                            ui.prominent_button(&label).clicked()
                        } else {
                            ui.button(&label).clicked()
                        };
                        if clicked && !is_selected {
                            app.selected_output_device = Some(dev.clone());
                            app.send_command(AppCommand::SelectOutputDevice(Some(dev.clone())));
                        }
                    }
                });
        });
}

/// Renders the floating Liquid Glass "Cast to Speakers & TVs" popover (Chromecast, AirPlay, DLNA).
pub fn show_cast_popover(app: &mut GlassTubeApp, ctx: &mut Context, pop_rect: Rect) {
    Panel::new("cast_popover", pop_rect)
        .order(Order::Popup)
        .corner(Corner::Radius(20.0))
        .padding(14.0)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.strong("Cast to Speakers & TVs");
                ui.spacer();
                if app.cast_state.scanning {
                    ui.spinner();
                } else if ui.button("Scan Wi-Fi").clicked() {
                    app.send_command(AppCommand::DiscoverCastDevices);
                }
                if ui.button("✕").clicked() {
                    app.show_cast_popover = false;
                }
            });

            if let Some(note) = &app.cast_state.status_note {
                ui.space(4.0);
                ui.caption(note);
            } else {
                ui.space(4.0);
                ui.caption("Chromecast, AirPlay, and DLNA speakers & TVs on your Wi-Fi.");
            }

            if let Some(active) = app.cast_state.active_device.clone() {
                ui.space(8.0);
                ui.card(|ui| {
                    ui.horizontal(|ui| {
                        ui.strong(&active.name);
                        ui.spacer();
                        ui.caption(active.protocol.label());
                    });
                    ui.caption(&format!(
                        "{}:{}  •  {}",
                        active.host,
                        active.port,
                        if app.cast_state.is_playing {
                            "Playing on speaker"
                        } else {
                            "Paused"
                        }
                    ));
                    ui.space(6.0);
                    let mut cast_vol = app.cast_state.volume;
                    ui.horizontal(|ui| {
                        ui.caption(&format!("Volume {:.0}%", cast_vol * 100.0));
                        let vr = ui.add(Slider::new(&mut cast_vol, 0.0..=1.0).width(170.0));
                        if vr.changed {
                            app.cast_state.volume = cast_vol;
                            app.send_command(AppCommand::CastSetVolume(cast_vol));
                        }
                    });
                    ui.space(6.0);
                    ui.horizontal(|ui| {
                        if ui
                            .prominent_button(if app.cast_state.is_playing {
                                "Pause"
                            } else {
                                "Play"
                            })
                            .clicked()
                        {
                            app.send_command(AppCommand::TogglePlayPause);
                        }
                        ui.spacer();
                        if ui.button("Disconnect").clicked() {
                            app.send_command(AppCommand::DisconnectCast);
                        }
                    });
                });
            }

            ui.space(8.0);
            let devices = app.cast_state.devices.clone();
            let active_id = app.cast_state.active_device.as_ref().map(|d| d.id.clone());

            ScrollArea::new()
                .id("cast_devices_scroll")
                .height(220.0)
                .show(ui, |ui| {
                    if devices.is_empty() && !app.cast_state.scanning {
                        ui.caption(
                            "No speakers found yet. Ensure your PC and speakers are on the same Wi-Fi and click Scan Wi-Fi.",
                        );
                    }
                    for dev in &devices {
                        let is_active = active_id.as_deref() == Some(dev.id.as_str());
                        if is_active {
                            continue;
                        }
                        ui.card(|ui| {
                            ui.horizontal(|ui| {
                                ui.strong(&dev.name);
                                ui.spacer();
                                ui.caption(dev.protocol.label());
                            });
                            ui.horizontal(|ui| {
                                let sub = dev
                                    .model
                                    .as_deref()
                                    .map(|m| format!("{m} · {}", dev.host))
                                    .unwrap_or_else(|| dev.host.clone());
                                ui.caption(&sub);
                                ui.spacer();
                                if ui.prominent_button("Cast Here").clicked() {
                                    app.send_command(AppCommand::ConnectCastDevice(dev.id.clone()));
                                }
                            });
                        });
                        ui.space(6.0);
                    }
                });
        });
}
