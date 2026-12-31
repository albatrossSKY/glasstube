use gt_core::{AppCommand, AuthStatus, NavSection};
use gt_platform::CUSTOM_TITLE_BAR_HEIGHT;
use rust_glass::context::Order;
use rust_glass::input::Key;
use rust_glass::prelude::*;

use crate::GlassTubeApp;
use crate::command_palette::show_command_palette;
use crate::context_menu::show_context_menu;
use crate::detail::show_detail_page;
use crate::discovery_views::{show_explore_page, show_home_page, show_search_page};
use crate::immersive::show_immersive_overlay;
use crate::library_views::show_library_page;
use crate::media::{show_full_text_tooltip, truncate_str};
use crate::player_bar::show_player_bar;
use crate::queue_drawer::{show_cast_popover, show_queue_drawer, show_signal_popover};
use crate::recap::show_recap_page;
use crate::settings_view::show_settings_page;
use crate::sound_lab::show_sound_lab_page;
use crate::visualizer_studio::{show_visualizer_cinema, show_visualizer_studio_view};

const NARROW_BREAKPOINT: f32 = 740.0;
const SIDEBAR_WIDTH: f32 = 228.0;
const QUEUE_DRAWER_WIDTH: f32 = 356.0;
const PLAYER_BAR_HEIGHT: f32 = 96.0;

/// Renders the seamless optical Liquid Glass top title bar when custom window chrome is active.
/// Left/right button clusters sit in `HTCLIENT` while the open center strip is native `HTCAPTION`
/// (supporting Windows Aero Snap, smooth OS drag, and double-click maximize/restore).
pub fn show_glass_title_bar(app: &mut GlassTubeApp, ctx: &mut Context) {
    let screen = ctx.screen;
    let pad = 10.0;
    let bar_h = (CUSTOM_TITLE_BAR_HEIGHT - 6.0).max(38.0);
    let bar_rect = rect(pad, 3.0, (screen.width() - pad * 2.0).max(260.0), bar_h);

    Panel::new("glass_title_bar", bar_rect)
        .order(Order::Bar)
        .corner(Corner::Radius(18.0))
        .padding(4.0)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                // Left navigation buttons (Back / Forward) inside TITLE_BAR_LEFT_INTERACTIVE_WIDTH
                let back_btn = if app.can_go_back() {
                    Button::icon_only(Icon::ChevronLeft).small().clear()
                } else {
                    Button::icon_only(Icon::ChevronLeft).small().plain()
                };
                let back_r = ui.add(back_btn);
                ui.ctx.access_label(back_r.id, "Navigate Back");
                show_full_text_tooltip(ui, &back_r, "Back (Mouse Back / Alt+←)");
                if back_r.clicked() && app.go_back() {
                    ui.ctx.request_relayout();
                }

                let fwd_btn = if app.can_go_forward() {
                    Button::icon_only(Icon::ChevronRight).small().clear()
                } else {
                    Button::icon_only(Icon::ChevronRight).small().plain()
                };
                let fwd_r = ui.add(fwd_btn);
                ui.ctx.access_label(fwd_r.id, "Navigate Forward");
                show_full_text_tooltip(ui, &fwd_r, "Forward (Mouse Forward / Alt+→)");
                if fwd_r.clicked() && app.go_forward() {
                    ui.ctx.request_relayout();
                }

                ui.spacer();

                // Center title inside native HTCAPTION drag region
                let center_label = if let Some(track) = &app.active_track {
                    format!("GlassTube  ·  {}", truncate_str(&track.title, 36))
                } else {
                    "GlassTube — YouTube Music".to_string()
                };
                ui.caption(&center_label);

                ui.spacer();

                // Right window controls inside TITLE_BAR_RIGHT_INTERACTIVE_WIDTH
                let min_r = ui.add(Button::icon_only(Icon::Minus).small().clear());
                ui.ctx.access_label(min_r.id, "Minimize Window");
                show_full_text_tooltip(ui, &min_r, "Minimize");
                if min_r.clicked() {
                    app.window_chrome.minimize();
                }

                let max_label = if app.window_chrome.is_maximized() {
                    "Restore Window"
                } else {
                    "Maximize Window"
                };
                let max_r = ui.add(Button::icon_only(Icon::Window).small().clear());
                ui.ctx.access_label(max_r.id, max_label);
                show_full_text_tooltip(ui, &max_r, max_label);
                if max_r.clicked() {
                    app.window_chrome.toggle_maximize();
                }

                let close_r = ui.add(Button::icon_only(Icon::Close).small().clear());
                ui.ctx.access_label(close_r.id, "Close Window");
                show_full_text_tooltip(ui, &close_r, "Close");
                if close_r.clicked() {
                    app.window_chrome.close();
                }
            });
        });
}

/// Draws the primary Liquid-Glass desktop/responsive shell once signed in or in guest mode.
pub fn show_main_shell(app: &mut GlassTubeApp, ctx: &mut Context) {
    handle_global_modifier_shortcuts(app, ctx);

    // True Full-Screen Cinema Visualizer Mode covers 100% of the screen with auto-hiding HUD.
    if app.visualizer_studio.cinema_fullscreen {
        show_visualizer_cinema(app, ctx);
        if app.show_command_palette {
            show_command_palette(app, ctx);
        }
        handle_single_key_shortcuts(app, ctx);
        return;
    }

    let screen = ctx.screen;
    let narrow = screen.width() < NARROW_BREAKPOINT;

    let pad = 14.0;
    let top_inset = app.title_bar_inset();
    let content_top = top_inset + pad;
    let player_rect = rect(
        pad,
        screen.max.y - PLAYER_BAR_HEIGHT - pad,
        screen.width() - pad * 2.0,
        PLAYER_BAR_HEIGHT,
    );

    let show_drawer_side = app.show_queue && screen.width() >= 960.0;
    let drawer_h = (player_rect.min.y - content_top - pad).max(200.0);

    if app.show_immersive {
        // Render Immersive Now Playing cleanly as the sole main view (zero Home bleed-through or layer fighting).
        let imm_max_x = if show_drawer_side {
            (screen.max.x - QUEUE_DRAWER_WIDTH - pad * 2.0).max(pad + 420.0)
        } else {
            screen.max.x - pad
        };
        let imm_rect = Rect {
            min: vec2(pad, content_top),
            max: vec2(
                imm_max_x,
                (player_rect.min.y - pad).max(content_top + 240.0),
            ),
        };
        show_immersive_overlay(app, ctx, imm_rect);
    } else {
        let (main_rect, bottom_inset) = if narrow {
            let content = rect(
                0.0,
                top_inset,
                screen.width(),
                (screen.height() - top_inset).max(200.0),
            );
            (content, PLAYER_BAR_HEIGHT + 96.0)
        } else {
            let side_h = (player_rect.min.y - content_top - pad).max(180.0);
            let side_rect = rect(pad, content_top, SIDEBAR_WIDTH, side_h);
            show_sidebar(app, ctx, side_rect);

            let content_x = side_rect.max.x + pad;
            let content_max_x = if show_drawer_side {
                (screen.max.x - QUEUE_DRAWER_WIDTH - pad * 2.0).max(content_x + 280.0)
            } else {
                screen.max.x
            };
            let content = Rect {
                min: vec2(content_x, top_inset),
                max: vec2(content_max_x, screen.max.y),
            };
            (content, PLAYER_BAR_HEIGHT + 34.0)
        };

        if !app.has_open_detail() && app.active_nav == NavSection::Visualizer {
            let studio_rect = Rect {
                min: vec2(if narrow { pad } else { main_rect.min.x }, content_top),
                max: vec2(
                    (main_rect.max.x - pad).max(pad + 260.0),
                    (player_rect.min.y - pad - if narrow { 56.0 } else { 0.0 })
                        .max(content_top + 220.0),
                ),
            };
            show_visualizer_studio_view(app, ctx, studio_rect);
        } else {
            region(ctx, "main_page", main_rect.shrink2(vec2(20.0, 0.0)), |ui| {
                ScrollArea::new()
                    .id("main_page_scroll")
                    .insets(22.0, bottom_inset)
                    .show(ui, |ui| {
                        if let Some(active_alarm) = app.active_alarm.clone() {
                            ui.card(|ui| {
                                ui.horizontal(|ui| {
                                    let status_txt = match &active_alarm.snoozed_until_label {
                                        Some(until) => format!(
                                            "Wake-Up Alarm Snoozed: {} (until {until})",
                                            active_alarm.label
                                        ),
                                        None => format!(
                                            "Wake-Up Alarm: {} • {} (Fade-in {:.0}%)",
                                            active_alarm.label,
                                            active_alarm.source_title,
                                            active_alarm.fade_progress * 100.0
                                        ),
                                    };
                                    ui.strong(&status_txt);
                                    ui.spacer();
                                    if ui.button("Snooze 9m").clicked() {
                                        app.send_command(AppCommand::SnoozeAlarm { minutes: 9 });
                                    }
                                    if ui.prominent_button("Keep Playing").clicked() {
                                        app.send_command(AppCommand::DismissAlarm {
                                            stop_playback: false,
                                        });
                                    }
                                    if ui.button("Stop").clicked() {
                                        app.send_command(AppCommand::DismissAlarm {
                                            stop_playback: true,
                                        });
                                    }
                                });
                            });
                            ui.space(10.0);
                        }
                        if let Some(ref err_msg) = app.playback.last_error.clone()
                            && !app.playback_error_dismissed
                        {
                            let (cat, guidance) = gt_core::classify_playback_error(err_msg);
                            ui.card(|ui| {
                                ui.horizontal(|ui| {
                                    ui.strong(&format!("Playback Issue: {cat}"));
                                    ui.spacer();
                                    if ui.button("Dismiss").clicked() {
                                        app.playback_error_dismissed = true;
                                    }
                                });
                                ui.caption(&gt_core::redact_sensitive_text(err_msg));
                                ui.caption(guidance);
                                ui.space(6.0);
                                ui.horizontal(|ui| {
                                    if ui.prominent_button("Run Health Check").clicked() {
                                        app.playback_health_loading = true;
                                        app.send_command(AppCommand::RunPlaybackHealthCheck);
                                        app.navigate_to(NavSection::Settings);
                                    }
                                    if ui.button("Copy Diagnostics").clicked() {
                                        let diag = app.build_anonymized_diagnostics();
                                        ui.ctx.copy_text(&diag);
                                        ui.ctx.toast(
                                            Some(Icon::Check),
                                            "Copied anonymized playback diagnostics to clipboard.",
                                        );
                                    }
                                });
                            });
                            ui.space(10.0);
                        }
                        if app.has_open_detail() {
                            show_detail_page(app, ui);
                        } else {
                            match app.active_nav {
                                NavSection::Home => show_home_page(app, ui),
                                NavSection::Explore => show_explore_page(app, ui),
                                NavSection::Search => show_search_page(app, ui),
                                NavSection::Library => show_library_page(app, ui),
                                NavSection::SoundLab => show_sound_lab_page(app, ui),
                                NavSection::Visualizer => {}
                                NavSection::Recap => show_recap_page(app, ui),
                                NavSection::Settings => show_settings_page(app, ui),
                            }
                        }
                    });
            });
        }
    }

    if app.show_queue {
        let dw = QUEUE_DRAWER_WIDTH.min(screen.width() - pad * 2.0);
        let drawer_rect = rect(screen.max.x - dw - pad, content_top, dw, drawer_h);
        show_queue_drawer(app, ctx, drawer_rect);
    }

    if app.show_signal_popover {
        let pw = 360.0_f32.min(screen.width() - pad * 2.0);
        let ph =
            330.0_f32.min((screen.height() - top_inset - PLAYER_BAR_HEIGHT - pad * 3.0).max(180.0));
        let pop_rect = rect(
            (screen.center().x - pw * 0.5).clamp(pad, screen.max.x - pw - pad),
            (player_rect.min.y - ph - 12.0).max(content_top),
            pw,
            ph,
        );
        show_signal_popover(app, ctx, pop_rect);
    }

    if app.show_cast_popover {
        let pw = 400.0_f32.min(screen.width() - pad * 2.0);
        let ph =
            470.0_f32.min((screen.height() - top_inset - PLAYER_BAR_HEIGHT - pad * 3.0).max(200.0));
        let pop_rect = rect(
            (screen.max.x - pw - pad * 2.0).clamp(pad, screen.max.x - pw - pad),
            (player_rect.min.y - ph - 12.0).max(content_top),
            pw,
            ph,
        );
        show_cast_popover(app, ctx, pop_rect);
    }

    if narrow {
        let lang = app.config.language;
        let tabs = [
            (Icon::Home, lang.nav_label(NavSection::Home)),
            (Icon::Grid, lang.nav_label(NavSection::Explore)),
            (Icon::Search, lang.nav_label(NavSection::Search)),
            (Icon::Music, lang.nav_label(NavSection::Library)),
            (Icon::Sliders, lang.nav_label(NavSection::SoundLab)),
            (Icon::Palette, lang.nav_label(NavSection::Visualizer)),
            (Icon::Star, lang.nav_label(NavSection::Recap)),
            (Icon::Gear, lang.nav_label(NavSection::Settings)),
        ];
        let mut idx = app.active_nav.index();
        let center = vec2(screen.center().x, player_rect.min.y - 36.0);
        if TabBar::new(&mut idx, &tabs).show_at(ctx, Id::new("narrow_tabs"), center) {
            let next = NavSection::from_index(idx);
            app.navigate_to(next);
            ctx.request_relayout();
        }
    }

    show_player_bar(app, ctx, player_rect);

    if app.context_menu.is_some() {
        show_context_menu(app, ctx);
    }

    if app.show_command_palette {
        show_command_palette(app, ctx);
    }

    // Run single-key playback/view shortcuts AFTER all pages & overlays have rendered
    // so any focused `TextEdit` (Search, filters, LRC editor, Jam inputs) has already
    // set `ctx.ime_area = Some(...)` and consumed typed characters!
    handle_single_key_shortcuts(app, ctx);
}

fn handle_global_modifier_shortcuts(app: &mut GlassTubeApp, ctx: &mut Context) {
    // Global Ctrl+K / Cmd+K toggles the floating Command Palette.
    if ctx.input.modifiers.command && ctx.input.take_key(Key::Char('k')) {
        app.show_command_palette = !app.show_command_palette;
        if app.show_command_palette {
            app.palette_selected = 0;
        }
        return;
    }

    // While Command Palette is open, let it own all keyboard input.
    if app.show_command_palette {
        return;
    }

    // Browser-style Back / Forward shortcuts: Alt+Left and Alt+Right.
    if ctx.input.modifiers.alt {
        if ctx.input.take_key(Key::Left) {
            if app.go_back() {
                ctx.request_relayout();
            }
            return;
        }
        if ctx.input.take_key(Key::Right) {
            if app.go_forward() {
                ctx.request_relayout();
            }
            return;
        }
        // Full keyboard-only section navigation: Alt+1 through Alt+8.
        for (i, ch) in ['1', '2', '3', '4', '5', '6', '7', '8']
            .into_iter()
            .enumerate()
        {
            if ctx.input.take_key(Key::Char(ch)) {
                app.navigate_to(NavSection::from_index(i));
                return;
            }
        }
    }

    // Global Ctrl+F / Cmd+F focuses Search quickly.
    if ctx.input.modifiers.command && ctx.input.take_key(Key::Char('f')) {
        app.navigate_to(NavSection::Search);
    }
}

fn handle_single_key_shortcuts(app: &mut GlassTubeApp, ctx: &mut Context) {
    // Never intercept single-key shortcuts when Command Palette is open, a modifier key is held,
    // or any `TextEdit` in the frame is focused (`ctx.ime_area.is_some()`).
    if app.show_command_palette
        || ctx.ime_area.is_some()
        || ctx.input.modifiers.command
        || ctx.input.modifiers.ctrl
        || ctx.input.modifiers.alt
    {
        return;
    }

    if ctx.input.take_key(Key::Space) {
        app.send_command(AppCommand::TogglePlayPause);
    } else if ctx.input.take_key(Key::Char('n')) {
        app.send_command(AppCommand::NextTrack);
    } else if ctx.input.take_key(Key::Char('p')) {
        app.send_command(AppCommand::PrevTrack);
    } else if ctx.input.take_key(Key::Char('m')) {
        app.send_command(AppCommand::ToggleMute);
    } else if ctx.input.take_key(Key::Char('s')) {
        app.send_command(AppCommand::ToggleShuffle);
    } else if ctx.input.take_key(Key::Char('r')) {
        app.send_command(AppCommand::CycleRepeat);
    } else if ctx.input.take_key(Key::Char('q')) {
        app.show_queue = !app.show_queue;
    } else if ctx.input.take_key(Key::Char('l')) || ctx.input.take_key(Key::Char('f')) {
        app.show_immersive = !app.show_immersive;
    } else if ctx.input.take_key(Key::Char('v')) {
        if app.active_nav == NavSection::Visualizer && !app.has_open_detail() {
            let next = !app.visualizer_studio.cinema_fullscreen;
            app.set_visualizer_fullscreen(next);
        } else {
            app.show_immersive = false;
            app.navigate_to(NavSection::Visualizer);
        }
    } else if ctx.input.take_key(Key::Right) && app.playback.duration_ms > 0 {
        let next = (app.playback.position_ms + 5_000).min(app.playback.duration_ms);
        app.send_command(AppCommand::SeekToMs(next));
    } else if ctx.input.take_key(Key::Left) && app.playback.duration_ms > 0 {
        let prev = app.playback.position_ms.saturating_sub(5_000);
        app.send_command(AppCommand::SeekToMs(prev));
    } else if !app.visualizer_studio.cinema_fullscreen
        && app.playback.duration_ms > 0
        && ctx.input.take_key(Key::Char('['))
    {
        // Set A-loop start marker (or clear if a complete A-B loop is already active)
        if app.playback.ab_loop_start_ms.is_some() && app.playback.ab_loop_end_ms.is_some() {
            app.send_command(AppCommand::SetAbLoop {
                start_ms: None,
                end_ms: None,
            });
        } else {
            let cur = app.playback.position_ms;
            let end = app.playback.ab_loop_end_ms.filter(|&b| b > cur + 250);
            app.send_command(AppCommand::SetAbLoop {
                start_ms: Some(cur),
                end_ms: end,
            });
        }
    } else if !app.visualizer_studio.cinema_fullscreen
        && app.playback.duration_ms > 0
        && ctx.input.take_key(Key::Char(']'))
    {
        let cur = app.playback.position_ms;
        let start = app
            .playback
            .ab_loop_start_ms
            .unwrap_or(0)
            .min(cur.saturating_sub(500));
        app.send_command(AppCommand::SetAbLoop {
            start_ms: Some(start),
            end_ms: Some(cur.max(start + 500)),
        });
    }
}

fn show_sidebar(app: &mut GlassTubeApp, ctx: &mut Context, side_rect: Rect) {
    Panel::new("sidebar", side_rect)
        .padding(14.0)
        .show(ctx, |ui| {
            ui.bottom(|ui| {
                ui.separator();
                ui.space(8.0);
                show_account_pill(app, ui);
            });

            ui.horizontal(|ui| {
                ui.strong("GlassTube");
                ui.spacer();
                if !app.window_chrome.is_custom_titlebar_active() {
                    let b = ui.add(Button::icon_only(Icon::ChevronLeft).small().clear());
                    show_full_text_tooltip(ui, &b, "Back (Alt+←)");
                    if b.clicked() && app.go_back() {
                        ui.ctx.request_relayout();
                    }
                }
                if ui.button("⌘K").clicked() {
                    app.show_command_palette = true;
                    app.palette_selected = 0;
                }
            });
            ui.space(10.0);

            let lang = app.config.language;
            let nav_items = [
                (Icon::Home, lang.nav_label(NavSection::Home)),
                (Icon::Grid, lang.nav_label(NavSection::Explore)),
                (Icon::Search, lang.nav_label(NavSection::Search)),
                (Icon::Music, lang.nav_label(NavSection::Library)),
                (Icon::Sliders, lang.nav_label(NavSection::SoundLab)),
                (Icon::Palette, lang.nav_label(NavSection::Visualizer)),
                (Icon::Star, lang.nav_label(NavSection::Recap)),
                (Icon::Gear, lang.nav_label(NavSection::Settings)),
            ];

            let mut selected = app.active_nav.index();
            ScrollArea::new().id("sidebar_nav_scroll").show(ui, |ui| {
                if nav_list(ui, &mut selected, &nav_items) {
                    app.navigate_to(NavSection::from_index(selected));
                }
            });
        });
}

fn show_account_pill(app: &mut GlassTubeApp, ui: &mut Ui) {
    let status = app.auth_status.clone();
    match status {
        AuthStatus::SignedIn {
            active_account,
            accounts,
            ..
        } => {
            let title = active_account
                .as_ref()
                .map(|a| a.name.clone())
                .unwrap_or_else(|| "YouTube Music".to_string());
            let subtitle = active_account
                .as_ref()
                .map(|a| a.subtitle())
                .unwrap_or_else(|| "Signed In".to_string());
            let count = accounts.len();

            ui.card(|ui| {
                ui.strong(&truncate_str(&title, 20));
                ui.caption(&truncate_str(&subtitle, 22));
                if count > 1 {
                    ui.caption(&format!("{count} profiles available"));
                }
                ui.space(4.0);
                if ui.button("Manage Account").clicked() {
                    app.navigate_to(NavSection::Settings);
                }
            });
        }
        AuthStatus::GuestPreview => {
            ui.card(|ui| {
                ui.strong("Guest Preview");
                ui.caption("Public discovery active");
                ui.space(6.0);
                if ui.prominent_button("Sign In").clicked() {
                    app.send_command(AppCommand::SignOut);
                }
            });
        }
        _ => {}
    }
}
