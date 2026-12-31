use gt_core::{AppCommand, RepeatMode};
use rust_glass::context::Order;
use rust_glass::prelude::*;

use crate::GlassTubeApp;
use crate::artwork::draw_artwork;
use crate::media::{show_full_text_tooltip, truncate_str};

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

            // Queue mode controls: Shuffle, Repeat, Autoplay, Clear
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

            ScrollArea::new()
                .id("queue_items_scroll")
                .height(list_h)
                .fade(12.0, 20.0)
                .show(ui, |ui| {
                    for (idx, q_item) in items.iter().enumerate() {
                        let is_current = current_idx == Some(idx);
                        if idx > 0 {
                            ui.separator();
                        }
                        ui.horizontal(|ui| {
                            let art_r = draw_artwork(
                                ui,
                                &mut app.artwork,
                                &app.cmd_tx,
                                q_item.item.thumbnail_url.as_deref(),
                                vec2(38.0, 38.0),
                                8.0,
                                false,
                            );
                            if art_r.clicked() {
                                app.send_command(AppCommand::QueueJump(idx));
                            }
                            ui.space(6.0);

                            Fill::new().min(100.0).show(ui, |ui| {
                                let mut title = truncate_str(&q_item.item.title, 22);
                                if is_current {
                                    title.insert_str(0, "▶ ");
                                }
                                let title_r = if is_current {
                                    ui.prominent_button(&title)
                                } else {
                                    ui.button(&title)
                                };
                                show_full_text_tooltip(ui, &title_r, &q_item.item.title);
                                if title_r.clicked() {
                                    app.send_command(AppCommand::QueueJump(idx));
                                }
                                let sub_r = ui.caption(&truncate_str(&q_item.item.subtitle, 24));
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
                    }
                });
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
