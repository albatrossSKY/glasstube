use gt_core::{
    AccentPreset, AppCommand, AudioQuality, AuthStatus, GpuQualityMode, Language, LikeRating,
    ListDensity, NavSection, PlaybackStatus, PlaylistPrivacy, SearchFilter, ThemeMode,
};
use gt_platform::CUSTOM_TITLE_BAR_HEIGHT;
use rust_glass::context::Order;
use rust_glass::input::Key;
use rust_glass::prelude::*;

use crate::GlassTubeApp;
use crate::artwork::draw_artwork;
use crate::command_palette::show_command_palette;
use crate::detail::show_detail_page;
use crate::immersive::show_immersive_overlay;
use crate::local_views::{
    LibrarySection, show_local_files_view, show_offline_cache_view, show_smart_playlists_view,
};
use crate::media::{show_full_text_tooltip, show_mood_chips, show_shelf, truncate_str};
use crate::queue_drawer::{show_queue_drawer, show_signal_popover};
use crate::recap::show_recap_page;
use crate::sound_lab::show_sound_lab_page;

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

        region(ctx, "main_page", main_rect.shrink2(vec2(20.0, 0.0)), |ui| {
            ScrollArea::new()
                .id("main_page_scroll")
                .insets(22.0, bottom_inset)
                .show(ui, |ui| {
                    if app.has_open_detail() {
                        show_detail_page(app, ui);
                    } else {
                        match app.active_nav {
                            NavSection::Home => show_home_page(app, ui),
                            NavSection::Explore => show_explore_page(app, ui),
                            NavSection::Search => show_search_page(app, ui),
                            NavSection::Library => show_library_page(app, ui),
                            NavSection::SoundLab => show_sound_lab_page(app, ui),
                            NavSection::Recap => show_recap_page(app, ui),
                            NavSection::Settings => show_settings_page(app, ui),
                        }
                    }
                });
        });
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

    if narrow {
        let lang = app.config.language;
        let tabs = [
            (Icon::Home, lang.nav_label(NavSection::Home)),
            (Icon::Grid, lang.nav_label(NavSection::Explore)),
            (Icon::Search, lang.nav_label(NavSection::Search)),
            (Icon::Music, lang.nav_label(NavSection::Library)),
            (Icon::Sliders, lang.nav_label(NavSection::SoundLab)),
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
        // Full keyboard-only section navigation: Alt+1 through Alt+7.
        for (i, ch) in ['1', '2', '3', '4', '5', '6', '7'].into_iter().enumerate() {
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
    } else if ctx.input.take_key(Key::Right) && app.playback.duration_ms > 0 {
        let next = (app.playback.position_ms + 5_000).min(app.playback.duration_ms);
        app.send_command(AppCommand::SeekToMs(next));
    } else if ctx.input.take_key(Key::Left) && app.playback.duration_ms > 0 {
        let prev = app.playback.position_ms.saturating_sub(5_000);
        app.send_command(AppCommand::SeekToMs(prev));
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

fn format_ms(ms: u64) -> String {
    let total_secs = ms / 1000;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{mins}:{secs:02}")
}

fn show_player_bar(app: &mut GlassTubeApp, ctx: &mut Context, bar_rect: Rect) {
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

                let title_chars = if bar_rect.width() < 740.0 { 16 } else { 34 };
                let sub_chars = if bar_rect.width() < 740.0 { 18 } else { 36 };
                let nothing_playing = app.config.language.str_nothing_playing();
                let (track_title, full_title, track_sub, full_sub, track_vid, track_liked) =
                    match &app.active_track {
                        Some(t) => (
                            truncate_str(&t.title, title_chars),
                            t.title.clone(),
                            truncate_str(&t.subtitle, sub_chars),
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

                // Track info & extended interactive seek scrub bar with live sliding timestamp
                Fill::new().min(100.0).max(760.0).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let t_r = ui.strong(&track_title);
                        if !full_title.is_empty() {
                            show_full_text_tooltip(ui, &t_r, &full_title);
                        }
                        ui.spacer();
                        if bar_rect.width() >= 620.0 {
                            ui.caption(&format!(
                                "{} / {}",
                                format_ms(display_pos_ms),
                                format_ms(dur_ms)
                            ));
                        }
                    });
                    if bar_rect.width() >= 560.0 {
                        let s_r = ui.caption(&track_sub);
                        if !full_sub.is_empty() {
                            show_full_text_tooltip(ui, &s_r, &full_sub);
                        }
                    }
                    let seek_w = ui.available_width().clamp(80.0, 740.0).floor();
                    let r = ui.add(Slider::new(&mut frac, 0.0..=1.0).width(seek_w));
                    ui.ctx.access_label(r.id, "Playback Position");

                    let track_span = (r.rect.width() - 37.0).max(1.0);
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
                    let vol_w = if bar_rect.width() >= 980.0 {
                        204.0
                    } else {
                        148.0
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

fn show_home_page(app: &mut GlassTubeApp, ui: &mut Ui) {
    app.ensure_page_loaded(NavSection::Home);

    ui.horizontal(|ui| {
        ui.heading("Home");
        ui.spacer();
        if ui.button("Refresh").clicked() {
            app.home_loading = true;
            let chip = app.home_chip_params.clone();
            app.send_command(AppCommand::LoadHome {
                chip_params: chip,
                continuation: None,
            });
        }
    });

    if let AuthStatus::SignedIn {
        active_account: Some(acc),
        ..
    } = &app.auth_status
    {
        ui.secondary(&format!("Personalized picks for {}.", acc.name));
    } else {
        ui.secondary("Live YouTube Music discovery feed.");
    }
    ui.space(10.0);

    let chips = app.home_feed.chips.clone();
    show_mood_chips(app, ui, &chips, "home_mood_chips");

    if app.home_loading && app.home_feed.shelves.is_empty() {
        ui.card(|ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.space(8.0);
                ui.label("Loading your YouTube Music Home feed…");
            });
        });
        return;
    }

    if app.home_feed.shelves.is_empty() {
        ui.card(|ui| {
            ui.strong("No feed items loaded yet");
            ui.caption("Click Refresh to fetch live shelves from YouTube Music.");
        });
        return;
    }

    let shelves = app.home_feed.shelves.clone();
    for (idx, shelf) in shelves.iter().enumerate() {
        show_shelf(app, ui, shelf, idx);
    }

    if let Some(cont) = app.home_feed.continuation.clone() {
        ui.horizontal_centered(|ui| {
            if app.home_loading {
                ui.spinner();
            } else if ui.button("Load More").clicked() {
                app.home_loading = true;
                app.send_command(AppCommand::LoadHome {
                    chip_params: app.home_chip_params.clone(),
                    continuation: Some(cont),
                });
            }
        });
    }
}

fn show_explore_page(app: &mut GlassTubeApp, ui: &mut Ui) {
    app.ensure_page_loaded(NavSection::Explore);

    ui.horizontal(|ui| {
        ui.heading("Explore");
        ui.spacer();
        if ui.button("Refresh").clicked() {
            app.explore_loading = true;
            app.send_command(AppCommand::LoadExplore { continuation: None });
        }
    });
    ui.secondary("New releases, charts, moods & genres, and podcasts.");
    ui.space(12.0);

    if app.explore_loading && app.explore_feed.shelves.is_empty() {
        ui.card(|ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.space(8.0);
                ui.label("Loading Explore charts and new releases…");
            });
        });
        return;
    }

    let shelves = app.explore_feed.shelves.clone();
    for (idx, shelf) in shelves.iter().enumerate() {
        show_shelf(app, ui, shelf, idx);
    }

    if let Some(cont) = app.explore_feed.continuation.clone() {
        ui.horizontal_centered(|ui| {
            if app.explore_loading {
                ui.spinner();
            } else if ui.button("Load More").clicked() {
                app.explore_loading = true;
                app.send_command(AppCommand::LoadExplore {
                    continuation: Some(cont),
                });
            }
        });
    }
}

fn show_search_page(app: &mut GlassTubeApp, ui: &mut Ui) {
    app.ensure_page_loaded(NavSection::Search);

    ui.heading("Search");
    ui.space(8.0);

    let mut trigger_search = false;
    ui.horizontal(|ui| {
        Fill::new().min(200.0).max(560.0).show(ui, |ui| {
            let r = ui.add(
                TextEdit::new(&mut app.search_query)
                    .search()
                    .hint("Search songs, albums, artists, playlists, podcasts…"),
            );
            if r.changed {
                let q = app.search_query.trim().to_string();
                if q.len() >= 2 && q != app.last_suggestion_query {
                    app.last_suggestion_query = q.clone();
                    app.send_command(AppCommand::FetchSearchSuggestions(q));
                } else if q.is_empty() {
                    app.search_suggestions.clear();
                    app.last_suggestion_query.clear();
                }
            }
        });
        if ui.prominent_button("Search").clicked() {
            trigger_search = true;
        }
    });

    if ui.ctx.input.take_key(Key::Enter) && !app.search_query.trim().is_empty() {
        trigger_search = true;
    }

    if trigger_search {
        app.execute_search(app.search_query.clone(), app.search_filter);
    }

    // Filter tabs
    ui.space(8.0);
    ScrollArea::horizontal()
        .id("search_filters")
        .height(42.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                for filter in SearchFilter::ALL {
                    let clicked = if app.search_filter == filter {
                        ui.prominent_button(filter.label()).clicked()
                    } else {
                        ui.button(filter.label()).clicked()
                    };
                    if clicked && app.search_filter != filter {
                        app.search_filter = filter;
                        if !app.search_query.trim().is_empty() {
                            app.execute_search(app.search_query.clone(), filter);
                        }
                    }
                }
            });
        });

    // Live suggestions strip
    if !app.search_suggestions.is_empty() && app.search_results.shelves.is_empty() {
        ui.space(6.0);
        ui.card(|ui| {
            ui.caption("Suggestions");
            let suggestions = app.search_suggestions.clone();
            for s in suggestions {
                if ui.button(&s).clicked() {
                    app.search_query = s.clone();
                    app.execute_search(s, app.search_filter);
                }
            }
        });
    }

    ui.space(10.0);

    if app.search_loading && app.search_results.shelves.is_empty() {
        ui.card(|ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.space(8.0);
                ui.label(&format!(
                    "Searching YouTube Music for \"{}\"…",
                    app.search_query.trim()
                ));
            });
        });
        return;
    }

    if app.search_results.shelves.is_empty() {
        if !app.recent_searches.is_empty() {
            section(ui, "Recent Searches", |ui| {
                let recents = app.recent_searches.clone();
                ui.horizontal(|ui| {
                    for q in recents {
                        if ui.button(&q).clicked() {
                            app.search_query = q.clone();
                            app.execute_search(q, app.search_filter);
                        }
                    }
                });
            });
        } else {
            ui.card(|ui| {
                ui.strong("Search YouTube Music");
                ui.caption("Type any artist, track, album, or remix and press Enter.");
            });
        }
        return;
    }

    let shelves = app.search_results.shelves.clone();
    for (idx, shelf) in shelves.iter().enumerate() {
        show_shelf(app, ui, shelf, idx);
    }

    if let Some(cont) = app.search_results.continuation.clone() {
        ui.horizontal_centered(|ui| {
            if app.search_loading {
                ui.spinner();
            } else if ui.button("Load More Results").clicked() {
                app.search_loading = true;
                app.send_command(AppCommand::Search {
                    query: app.search_results.query.clone(),
                    filter: app.search_results.filter,
                    continuation: Some(cont),
                });
            }
        });
    }
}

fn show_library_page(app: &mut GlassTubeApp, ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.heading("Library");
        ui.spacer();
        if app.is_signed_in() && app.library_section.as_cloud_tab().is_some() {
            let btn_text = if app.show_new_playlist {
                "Cancel"
            } else {
                "+ New Playlist"
            };
            if ui.prominent_button(btn_text).clicked() {
                app.show_new_playlist = !app.show_new_playlist;
            }
            if ui.button("Refresh").clicked() {
                app.library_loading = true;
                app.send_command(AppCommand::LoadLibrary {
                    tab: app.library_tab,
                    continuation: None,
                });
            }
        }
    });

    ui.space(8.0);
    ScrollArea::horizontal()
        .id("library_section_tabs")
        .height(42.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                for sec in LibrarySection::ALL {
                    let clicked = if app.library_section == sec {
                        ui.prominent_button(sec.label()).clicked()
                    } else {
                        ui.button(sec.label()).clicked()
                    };
                    if clicked && app.library_section != sec {
                        app.library_section = sec;
                        match sec {
                            LibrarySection::LocalFiles => {
                                app.send_command(AppCommand::LoadLocalLibrary);
                            }
                            LibrarySection::OfflineCache => {
                                app.send_command(AppCommand::LoadOfflineCache);
                            }
                            LibrarySection::SmartPlaylists => {
                                app.send_command(AppCommand::LoadSmartPlaylists);
                            }
                            _ => {
                                if let Some(tab) = sec.as_cloud_tab() {
                                    app.library_tab = tab;
                                    if app.is_signed_in() {
                                        app.library_loading = true;
                                        app.send_command(AppCommand::LoadLibrary {
                                            tab,
                                            continuation: None,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            });
        });

    ui.space(10.0);

    match app.library_section {
        LibrarySection::LocalFiles => {
            show_local_files_view(app, ui);
            return;
        }
        LibrarySection::OfflineCache => {
            show_offline_cache_view(app, ui);
            return;
        }
        LibrarySection::SmartPlaylists => {
            show_smart_playlists_view(app, ui);
            return;
        }
        _ => {}
    }

    if !app.is_signed_in() {
        ui.secondary("Sign in with Google to view and edit your synced YouTube Music library.");
        ui.space(12.0);
        ui.card(|ui| {
            ui.strong("Two-Way Sync Ready");
            ui.caption(
                "Sign in from the sidebar to sync Liked Songs, Playlists, Albums, Artists, and History — or explore Local Hi-Res, Offline Cache, and Smart Playlists above!",
            );
        });
        return;
    }

    app.ensure_page_loaded(NavSection::Library);

    // Inline Create Playlist glass card
    if app.show_new_playlist {
        ui.space(8.0);
        ui.card(|ui| {
            ui.strong("Create Synced YouTube Music Playlist");
            ui.space(6.0);
            ui.add(TextEdit::new(&mut app.new_playlist_title).hint("Playlist title"));
            ui.space(6.0);
            ui.add(
                TextEdit::new(&mut app.new_playlist_desc)
                    .hint("Optional description…")
                    .rows(2),
            );
            ui.space(8.0);
            ui.horizontal(|ui| {
                ui.caption("Visibility:");
                for p in PlaylistPrivacy::ALL {
                    let clicked = if app.new_playlist_privacy == p {
                        ui.prominent_button(p.label()).clicked()
                    } else {
                        ui.button(p.label()).clicked()
                    };
                    if clicked {
                        app.new_playlist_privacy = p;
                    }
                }
                ui.spacer();
                ui.add_enabled(!app.new_playlist_title.trim().is_empty(), |ui| {
                    if ui.prominent_button("Create").clicked() {
                        app.send_command(AppCommand::CreatePlaylist {
                            title: app.new_playlist_title.trim().to_string(),
                            description: app.new_playlist_desc.trim().to_string(),
                            privacy: app.new_playlist_privacy,
                        });
                        app.new_playlist_title.clear();
                        app.new_playlist_desc.clear();
                        app.show_new_playlist = false;
                    }
                });
            });
        });
    }

    let current_feed = app
        .library_feeds
        .get(&app.library_tab)
        .cloned()
        .unwrap_or_default();

    if app.library_loading && current_feed.shelves.is_empty() {
        ui.card(|ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.space(8.0);
                ui.label(&format!(
                    "Syncing {} from YouTube Music…",
                    app.library_tab.label()
                ));
            });
        });
        return;
    }

    if current_feed.shelves.is_empty() {
        ui.card(|ui| {
            ui.strong(&format!("No {} found", app.library_tab.label()));
            ui.caption("Add items on YouTube Music or create a new playlist above.");
        });
        return;
    }

    for (idx, shelf) in current_feed.shelves.iter().enumerate() {
        show_shelf(app, ui, shelf, idx);
    }

    if let Some(cont) = current_feed.continuation {
        ui.horizontal_centered(|ui| {
            if app.library_loading {
                ui.spinner();
            } else if ui.button("Load More").clicked() {
                app.library_loading = true;
                app.send_command(AppCommand::LoadLibrary {
                    tab: app.library_tab,
                    continuation: Some(cont),
                });
            }
        });
    }
}

fn show_settings_page(app: &mut GlassTubeApp, ui: &mut Ui) {
    let lang = app.config.language;
    ui.heading(lang.str_settings_title());
    ui.secondary("Appearance, scaling, audio preferences, integrations, and account security.");
    ui.space(14.0);

    section(ui, lang.str_appearance(), |ui| {
        ui.horizontal(|ui| {
            ui.label("Theme");
            ui.spacer();
            let dark_btn = match app.config.theme_mode {
                ThemeMode::Dark => ui.prominent_button("Dark"),
                ThemeMode::Light => ui.button("Dark"),
            };
            if dark_btn.clicked() {
                app.set_theme(ThemeMode::Dark);
            }
            let light_btn = match app.config.theme_mode {
                ThemeMode::Light => ui.prominent_button("Light"),
                ThemeMode::Dark => ui.button("Light"),
            };
            if light_btn.clicked() {
                app.set_theme(ThemeMode::Light);
            }
        });

        ui.space(8.0);
        if ui
            .toggle(
                &mut app.config.dynamic_artwork_colors,
                "Dynamic Artwork Colors (tint glass from active album/track)",
            )
            .changed
        {
            app.mark_config_dirty();
        }

        ui.space(8.0);
        ui.label("Fallback Accent Preset");
        ui.horizontal(|ui| {
            for preset in AccentPreset::ALL {
                let clicked = if app.config.accent == preset {
                    ui.prominent_button(preset.label()).clicked()
                } else {
                    ui.button(preset.label()).clicked()
                };
                if clicked {
                    app.set_accent(preset);
                }
            }
        });

        ui.space(8.0);
        ui.horizontal(|ui| {
            ui.label("Track List Density");
            ui.spacer();
            for density in ListDensity::ALL {
                let clicked = if app.config.list_density == density {
                    ui.prominent_button(density.label()).clicked()
                } else {
                    ui.button(density.label()).clicked()
                };
                if clicked && app.config.list_density != density {
                    app.config.list_density = density;
                    app.mark_config_dirty();
                    ui.ctx.request_relayout();
                }
            }
        });

        ui.space(8.0);
        ui.horizontal(|ui| {
            ui.label(&format!("UI Scale ({:.0}%)", app.config.ui_scale * 100.0));
            ui.spacer();
            if ui.button("Reset 100%").clicked() {
                app.config.ui_scale = 1.0;
                app.mark_config_dirty();
            }
        });
        let scale_r = ui.slider(
            &mut app.config.ui_scale,
            gt_config::AppConfig::MIN_SCALE..=gt_config::AppConfig::MAX_SCALE,
        );
        ui.ctx.access_label(scale_r.id, "UI Scale");
        if scale_r.changed {
            app.mark_config_dirty();
        }

        ui.space(6.0);
        ui.label(&format!(
            "Glass Tint ({:.0}%)",
            app.config.glass_tint * 100.0
        ));
        let tint_r = ui.slider(&mut app.config.glass_tint, 0.0..=1.0);
        ui.ctx.access_label(tint_r.id, "Glass Tint");
        if tint_r.changed {
            app.mark_config_dirty();
        }

        ui.space(6.0);
        if ui
            .toggle(&mut app.config.reduce_transparency, "Reduce Transparency")
            .changed
        {
            app.mark_config_dirty();
        }
        if ui
            .toggle(&mut app.config.reduce_motion, "Reduce Motion")
            .changed
        {
            app.mark_config_dirty();
        }
    });

    ui.space(14.0);

    section(ui, "Streaming Quality", |ui| {
        ui.horizontal(|ui| {
            for q in [AudioQuality::High, AudioQuality::Medium, AudioQuality::Low] {
                let clicked = if app.config.audio_quality == q {
                    ui.prominent_button(q.label()).clicked()
                } else {
                    ui.button(q.label()).clicked()
                };
                if clicked {
                    app.config.audio_quality = q;
                    app.mark_config_dirty();
                    app.send_command(AppCommand::SetAudioQuality(q));
                }
            }
        });
    });

    ui.space(14.0);

    section(ui, "Account & Session Security", |ui| {
        let status_clone = app.auth_status.clone();
        match status_clone {
            AuthStatus::SignedIn {
                active_account,
                accounts,
                keyring_backend,
            } => {
                ui.caption(&format!("Credential Store: {keyring_backend}"));
                if let Some(active) = &active_account {
                    ui.strong(&format!("Active: {} ({})", active.name, active.subtitle()));
                }
                ui.space(8.0);

                if accounts.len() > 1 {
                    ui.label("Switch Profile / Brand Account");
                    for acc in &accounts {
                        let is_active = active_account
                            .as_ref()
                            .is_some_and(|cur| cur.stable_id() == acc.stable_id());
                        let label = if is_active {
                            format!("✓ {} — {}", acc.name, acc.subtitle())
                        } else {
                            format!("{} — {}", acc.name, acc.subtitle())
                        };
                        if ui.button(&label).clicked() && !is_active {
                            app.send_command(AppCommand::SwitchAccount {
                                auth_user: acc.auth_user.clone(),
                                page_id: acc.page_id.clone(),
                            });
                        }
                    }
                    ui.space(8.0);
                }

                ui.horizontal(|ui| {
                    if ui.button("Re-verify Session").clicked() {
                        app.send_command(AppCommand::VerifySession);
                    }
                    if ui.button("Re-authenticate with Google").clicked() {
                        app.send_command(AppCommand::StartWebViewSignIn);
                    }
                    ui.spacer();
                    if ui.button("Sign Out").clicked() {
                        app.send_command(AppCommand::SignOut);
                    }
                });
            }
            AuthStatus::GuestPreview => {
                ui.label("Currently in Guest Preview mode (no credentials stored).");
                ui.space(8.0);
                if ui.prominent_button("Sign in with Google").clicked() {
                    app.send_command(AppCommand::SignOut);
                }
            }
            _ => {
                ui.label("Not signed in.");
            }
        }
    });

    ui.space(14.0);

    section(ui, "OS Integration, Discord RPC & Scrobbling", |ui| {
        let st = app.integration_status.clone();
        ui.caption(&format!(
            "OS Media Controls: {}  •  Discord: {}  •  Pending Offline Scrobbles: {}",
            if st.os_media_backend.is_empty() {
                "Initializing"
            } else {
                &st.os_media_backend
            },
            if st.discord_status.is_empty() {
                "Idle"
            } else {
                &st.discord_status
            },
            st.pending_scrobbles
        ));
        if let Some(note) = &st.last_scrobble_note {
            ui.caption(note);
        }
        ui.space(8.0);

        let mut changed = false;
        if ui
            .toggle(
                &mut app.config.integrations.discord_rpc_enabled,
                "Discord Rich Presence (Listening status + artwork + YTM button)",
            )
            .changed
        {
            changed = true;
        }
        ui.space(6.0);

        if ui
            .toggle(
                &mut app.config.integrations.lastfm_enabled,
                "Last.fm Scrobbling",
            )
            .changed
        {
            changed = true;
        }
        if app.config.integrations.lastfm_enabled {
            ui.horizontal(|ui| {
                Fill::new().min(120.0).max(200.0).show(ui, |ui| {
                    if ui
                        .add(
                            TextEdit::new(&mut app.config.integrations.lastfm_api_key)
                                .hint("Last.fm API Key"),
                        )
                        .changed
                    {
                        changed = true;
                    }
                });
                Fill::new().min(120.0).max(200.0).show(ui, |ui| {
                    if ui
                        .add(
                            TextEdit::new(&mut app.config.integrations.lastfm_api_secret)
                                .hint("API Secret"),
                        )
                        .changed
                    {
                        changed = true;
                    }
                });
                Fill::new().min(120.0).max(200.0).show(ui, |ui| {
                    if ui
                        .add(
                            TextEdit::new(&mut app.config.integrations.lastfm_session_key)
                                .hint("Session Key (sk)"),
                        )
                        .changed
                    {
                        changed = true;
                    }
                });
            });
            if ui
                .toggle(
                    &mut app.config.integrations.lastfm_love_sync,
                    "Two-Way Like / Love Sync with Last.fm",
                )
                .changed
            {
                changed = true;
            }
        }

        ui.space(6.0);
        if ui
            .toggle(
                &mut app.config.integrations.listenbrainz_enabled,
                "ListenBrainz Scrobbling",
            )
            .changed
        {
            changed = true;
        }
        if app.config.integrations.listenbrainz_enabled {
            Fill::new().min(180.0).max(360.0).show(ui, |ui| {
                if ui
                    .add(
                        TextEdit::new(&mut app.config.integrations.listenbrainz_token)
                            .hint("ListenBrainz User Token"),
                    )
                    .changed
                {
                    changed = true;
                }
            });
        }

        ui.space(6.0);
        if ui
            .toggle(
                &mut app.config.integrations.maloja_enabled,
                "Maloja Self-Hosted Scrobbling",
            )
            .changed
        {
            changed = true;
        }
        if app.config.integrations.maloja_enabled {
            ui.horizontal(|ui| {
                Fill::new().min(160.0).max(260.0).show(ui, |ui| {
                    if ui
                        .add(
                            TextEdit::new(&mut app.config.integrations.maloja_url)
                                .hint("https://maloja.example.com"),
                        )
                        .changed
                    {
                        changed = true;
                    }
                });
                Fill::new().min(120.0).max(200.0).show(ui, |ui| {
                    if ui
                        .add(
                            TextEdit::new(&mut app.config.integrations.maloja_api_key)
                                .hint("API Key"),
                        )
                        .changed
                    {
                        changed = true;
                    }
                });
            });
        }

        if changed {
            app.mark_config_dirty();
            app.send_command(AppCommand::UpdateIntegrations(
                app.config.integrations.clone(),
            ));
        }

        ui.space(10.0);
        ui.horizontal(|ui| {
            if ui.button("Flush Offline Scrobble Queue").clicked() {
                app.send_command(AppCommand::FlushScrobbleQueue);
            }
            ui.space(8.0);
            if ui.button("Register glasstube:// URL Scheme").clicked() {
                app.send_command(AppCommand::RegisterUrlScheme);
            }
        });
    });

    ui.space(14.0);

    let lang = app.config.language;
    section(ui, "Performance, Language & Updates", |ui| {
        ui.label("Adaptive GPU Quality (Liquid Glass Shaders)");
        ui.horizontal(|ui| {
            for mode in GpuQualityMode::ALL {
                let clicked = if app.config.gpu_quality == mode {
                    ui.prominent_button(mode.label()).clicked()
                } else {
                    ui.button(mode.label()).clicked()
                };
                if clicked {
                    app.config.gpu_quality = mode;
                    app.mark_config_dirty();
                }
            }
        });
        let tex_mb = app.artwork.cached_texture_bytes() as f64 / (1024.0 * 1024.0);
        ui.caption(&format!(
            "Artwork GPU Cache: {} textures ({tex_mb:.1} MB, bounded LRU cap) • Keyboard: Alt+1..7 sections, Ctrl+K palette",
            app.artwork.cached_texture_count()
        ));

        ui.space(10.0);
        ui.label(&format!("Display Language ({})", lang.native_name()));
        ui.horizontal(|ui| {
            for candidate in Language::ALL {
                let clicked = if app.config.language == candidate {
                    ui.prominent_button(candidate.native_name()).clicked()
                } else {
                    ui.button(candidate.native_name()).clicked()
                };
                if clicked {
                    app.config.language = candidate;
                    app.mark_config_dirty();
                }
            }
        });

        ui.space(10.0);
        if ui
            .toggle(
                &mut app.config.check_updates_on_startup,
                "Opt-in: Check GitHub Releases for updates on startup",
            )
            .changed
        {
            app.mark_config_dirty();
        }
        ui.space(6.0);
        ui.horizontal(|ui| {
            if ui.button("Check for Updates Now").clicked() {
                app.send_command(AppCommand::CheckForUpdates);
            }
            ui.space(8.0);
            if let Some(info) = &app.update_info {
                ui.caption(&info.summary);
            } else {
                ui.caption(&format!("GlassTube v{}", env!("CARGO_PKG_VERSION")));
            }
        });
    });
}
