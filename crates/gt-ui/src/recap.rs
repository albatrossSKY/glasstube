use gt_core::{
    AppCommand, MediaItem, MediaKind, RecapPeriod, RecapReport, RecentPlayStat, TopArtistStat,
    TopTrackStat,
};
use rust_glass::prelude::*;

use crate::GlassTubeApp;
use crate::media::{show_full_text_tooltip, truncate_str};

const WEEKDAY_NAMES: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
const WEEKDAY_SHORT: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// Renders the reworked Always-On Local Recap Studio & Listen Together (Jam Rooms) dashboard.
pub fn show_recap_page(app: &mut GlassTubeApp, ui: &mut Ui) {
    let report = app.recap_report.clone();

    // Header Bar: Title + Quick Actions (Play Top Mix, Copy Summary, Refresh)
    ui.horizontal(|ui| {
        ui.heading("Recap Studio");
        ui.spacer();
        if !report.top_tracks.is_empty()
            && ui
                .add(Button::new("Play Top Mix").icon(Icon::Play).prominent())
                .clicked()
        {
            let items: Vec<MediaItem> = report.top_tracks.iter().map(track_stat_to_item).collect();
            app.send_command(AppCommand::PlayTrackList {
                items,
                start_index: 0,
                shuffle: false,
            });
            ui.ctx.toast(
                Some(Icon::Play),
                format!(
                    "Playing your {} Top Mix ({} tracks)",
                    app.recap_period.label(),
                    report.top_tracks.len()
                ),
            );
        }
        if report.total_plays > 0
            && ui
                .add(Button::new("Copy Summary").icon(Icon::Copy))
                .clicked()
        {
            let summary = format_shareable_summary(&report);
            ui.ctx.copy_text(&summary);
            ui.ctx
                .toast(Some(Icon::Check), "Copied Recap summary to clipboard.");
        }
        if ui.button("Refresh").clicked() {
            app.send_command(AppCommand::LoadRecap(app.recap_period));
        }
    });
    ui.caption(
        "Private local listening studio powered by SQLite — click any artist or track to jump straight in.",
    );
    ui.space(12.0);

    // Period selector pills + Listening Persona indicator
    ui.horizontal(|ui| {
        for period in RecapPeriod::ALL {
            let clicked = if app.recap_period == period {
                ui.prominent_button(period.label()).clicked()
            } else {
                ui.button(period.label()).clicked()
            };
            if clicked && app.recap_period != period {
                app.recap_period = period;
                app.send_command(AppCommand::LoadRecap(period));
            }
        }
        if report.total_plays > 0
            && !report.listening_persona.is_empty()
            && ui.available_width() >= 220.0
        {
            ui.spacer();
            ui.strong(&format!("✦ {}", report.listening_persona));
        }
    });
    ui.space(14.0);

    // Empty-state onboarding card when no history has been recorded yet for this period.
    if report.total_plays == 0 {
        ui.card(|ui| {
            ui.subheading(&format!(
                "No listening history yet for {}",
                app.recap_period.label()
            ));
            ui.space(4.0);
            ui.caption(
                "Play songs in GlassTube to unlock your live Top Tracks, Top Artists, Peak Listening Hours, Discovery Score, and Recently Played timeline.",
            );
        });
        ui.space(16.0);
        show_jam_room_section(app, ui);
        return;
    }

    // 1. Hero Spotlight Card (#1 Song + #1 Artist + Listening Insights)
    show_spotlight_banner(app, ui, &report);
    ui.space(14.0);

    // 2. Hero KPI Cards (4 responsive cards)
    show_kpi_cards(ui, &report);
    ui.space(14.0);

    // 3. Interactive Top Tracks & Top Artists Leaderboards (2-col on wide screens, stacked on narrow)
    if ui.available_width() >= 960.0 {
        ui.grid(2, 14.0, |ui, col| match col {
            0 => show_top_tracks_section(app, ui, &report),
            _ => show_top_artists_section(app, ui, &report),
        });
    } else {
        show_top_tracks_section(app, ui, &report);
        ui.space(14.0);
        show_top_artists_section(app, ui, &report);
    }

    ui.space(14.0);

    // 4. Listening Rhythm: 24-Hour Local Heatmap & Day-of-Week Breakdown
    show_listening_rhythm_section(ui, &report);
    ui.space(14.0);

    // 5. Recently Played Timeline (all clickable tracks & artists)
    if !report.recent_plays.is_empty() {
        show_recent_plays_section(app, ui, &report.recent_plays);
        ui.space(14.0);
    }

    // 6. Listen Together (Jam Rooms) WebSocket Sync Section
    show_jam_room_section(app, ui);
}

fn show_spotlight_banner(app: &mut GlassTubeApp, ui: &mut Ui, report: &RecapReport) {
    let peak_hr_str = report
        .peak_hour
        .map(format_hour_12h)
        .unwrap_or_else(|| "—".to_string());
    let peak_day_str = report
        .peak_weekday
        .and_then(|d| WEEKDAY_NAMES.get(d as usize))
        .copied()
        .unwrap_or("—");

    let top_track = report.top_tracks.first();
    let top_artist = report.top_artists.first();

    ui.card(|ui| {
        ui.horizontal(|ui| {
            // Artwork for #1 track (or #1 artist's top track)
            let hero_vid = top_track
                .map(|t| t.video_id.as_str())
                .or_else(|| top_artist.and_then(|a| a.top_track_video_id.as_deref()));
            draw_recap_thumb(app, ui, hero_vid, 68.0, 12.0);
            ui.space(12.0);

            Fill::new().min(200.0).show(ui, |ui| {
                let persona = if report.listening_persona.is_empty() {
                    "Personal Listening Highlights".to_string()
                } else {
                    format!("{} · {} Summary", report.listening_persona, report.period.label())
                };
                ui.caption(&persona);
                ui.space(2.0);

                if let Some(t) = top_track {
                    ui.horizontal(|ui| {
                        ui.caption("#1 Song:");
                        let btn = ui.add(
                            Button::new(&truncate_str(&t.title, 44))
                                .icon(Icon::Play)
                                .small()
                                .clear(),
                        );
                        show_full_text_tooltip(ui, &btn, &format!("Play \"{}\"", t.title));
                        if btn.clicked() {
                            let item = track_stat_to_item(t);
                            app.activate_item(&item);
                        }
                        ui.caption(&format!(
                            "({} plays · {})",
                            t.play_count,
                            format_duration_short(t.total_secs)
                        ));
                    });
                }

                if let Some(a) = top_artist {
                    ui.horizontal(|ui| {
                        ui.caption("#1 Artist:");
                        let btn = ui.add(
                            Button::new(&truncate_str(&a.artist, 40))
                                .icon(Icon::User)
                                .small()
                                .clear(),
                        );
                        show_full_text_tooltip(ui, &btn, &format!("Go to artist: {}", a.artist));
                        if btn.clicked() {
                            app.open_artist_link(None, &a.artist);
                        }
                        ui.caption(&format!(
                            "({} plays · {}% of time · {} songs)",
                            a.play_count,
                            a.share_percent,
                            a.unique_tracks.max(1)
                        ));
                    });
                }

                ui.space(4.0);
                ui.caption(&format!(
                    "Peak Hour: {peak_hr_str}  ·  Top Day: {peak_day_str}  ·  Avg: {}m / active day  ·  Discovery: {}%",
                    report.avg_daily_mins.max(1),
                    report.discovery_percent
                ));
            });
        });
    });
}

fn show_kpi_cards(ui: &mut Ui, report: &RecapReport) {
    let time_str = format_duration_short(report.total_secs);
    let active_days = report.active_days_count.max(1);
    let avg_plays_day = (report.total_plays as f64 / active_days as f64).max(0.1);

    let kpi_items: [(&str, String, String); 4] = [
        (
            "Total Plays",
            report.total_plays.to_string(),
            format!("{avg_plays_day:.1} plays / active day"),
        ),
        (
            "Listening Time",
            time_str,
            format!(
                "{} active day{} · {}m avg",
                report.active_days_count,
                if report.active_days_count == 1 {
                    ""
                } else {
                    "s"
                },
                report.avg_daily_mins
            ),
        ),
        (
            "Tracks & Artists",
            format!("{} / {}", report.unique_tracks, report.unique_artists),
            format!("{}% fresh discovery rate", report.discovery_percent),
        ),
        (
            "Daily Streak",
            format!("{}d", report.current_streak_days),
            format!("Best streak: {} days", report.longest_streak_days),
        ),
    ];

    if ui.available_width() >= 720.0 {
        ui.grid(4, 12.0, |ui, col| {
            let (label, value, sub) = &kpi_items[col];
            ui.card(|ui| {
                ui.caption(label);
                ui.space(4.0);
                ui.heading(value);
                ui.space(2.0);
                ui.caption(sub);
            });
        });
    } else {
        for row in 0..2 {
            ui.grid(2, 12.0, |ui, col| {
                let (label, value, sub) = &kpi_items[row * 2 + col];
                ui.card(|ui| {
                    ui.caption(label);
                    ui.space(4.0);
                    ui.heading(value);
                    ui.space(2.0);
                    ui.caption(sub);
                });
            });
            if row == 0 {
                ui.space(10.0);
            }
        }
    }
}

fn show_top_tracks_section(app: &mut GlassTubeApp, ui: &mut Ui, report: &RecapReport) {
    section(ui, "Top Tracks", |ui| {
        if report.top_tracks.is_empty() {
            ui.caption("No track plays recorded for this period yet.");
            return;
        }
        let max_plays = report
            .top_tracks
            .first()
            .map(|t| t.play_count)
            .unwrap_or(1)
            .max(1) as f32;

        for (idx, t) in report.top_tracks.iter().take(10).enumerate() {
            if idx > 0 {
                ui.separator();
            }
            let item = track_stat_to_item(t);
            let frac = (t.play_count as f32 / max_plays).clamp(0.06, 1.0);

            let row_w = ui.available_width().max(120.0);
            let mut row_rect = Rect::from_min_size(Vec2::ZERO, Vec2::ZERO);

            ui.horizontal(|ui| {
                // Rank number
                let rank_str = format!("#{:02}", idx + 1);
                if idx < 3 {
                    ui.strong(&rank_str);
                } else {
                    ui.caption(&rank_str);
                }

                // Cover art thumbnail (clickable to play)
                let thumb_r = draw_recap_thumb(app, ui, Some(&t.video_id), 40.0, 8.0);
                row_rect = rect(
                    thumb_r.rect.min.x - 36.0,
                    thumb_r.rect.min.y - 6.0,
                    row_w,
                    thumb_r.rect.height() + 28.0,
                );
                if thumb_r.clicked() {
                    app.activate_item(&item);
                }

                // Clickable Track Title + Clickable Artist + Visual Play Proportion Bar
                Fill::new().min(120.0).show(ui, |ui| {
                    let avail_w = ui.available_width().max(120.0).floor();
                    let char_budget = ((avail_w - 16.0) / 7.2).clamp(16.0, 68.0) as usize;

                    let title_label = truncate_str(&t.title, char_budget);
                    let title_r = ui.add(Button::new(&title_label).small().clear());
                    show_full_text_tooltip(ui, &title_r, &format!("Play \"{}\"", t.title));
                    if title_r.clicked() {
                        app.activate_item(&item);
                    }

                    ui.horizontal(|ui| {
                        let artist_label =
                            truncate_str(&t.artist, char_budget.saturating_sub(14).max(12));
                        let artist_r =
                            ui.add(Button::new(&artist_label).icon(Icon::User).small().clear());
                        show_full_text_tooltip(
                            ui,
                            &artist_r,
                            &format!("Go to artist: {}", t.artist),
                        );
                        if artist_r.clicked() {
                            app.open_artist_link(None, &t.artist);
                        }
                        ui.caption(&format!(
                            "· {} plays ({})",
                            t.play_count,
                            format_duration_short(t.total_secs)
                        ));
                    });

                    draw_mini_proportion_bar(ui, (avail_w - 8.0).max(40.0), frac, idx < 3);
                });

                // Quick action icons: Play, Play Next, Download Offline
                let play_r = ui.add(Button::icon_only(Icon::Play).small().clear());
                show_full_text_tooltip(ui, &play_r, &format!("Play \"{}\"", t.title));
                if play_r.clicked() {
                    app.activate_item(&item);
                }

                let q_r = ui.add(Button::icon_only(Icon::Plus).small().clear());
                show_full_text_tooltip(ui, &q_r, "Play Next");
                if q_r.clicked() {
                    app.send_command(AppCommand::QueueAddNext(item.clone()));
                    ui.ctx.toast(
                        Some(Icon::Plus),
                        format!("Playing next: {}", truncate_str(&t.title, 28)),
                    );
                }

                if !t.video_id.starts_with("local:") {
                    let is_dl = app
                        .offline_entries
                        .iter()
                        .any(|e| e.video_id == t.video_id && e.pinned);
                    let dl_btn = if is_dl {
                        Button::icon_only(Icon::Check).small().prominent()
                    } else {
                        Button::icon_only(Icon::Download).small().clear()
                    };
                    let dl_r = ui.add(dl_btn);
                    show_full_text_tooltip(
                        ui,
                        &dl_r,
                        if is_dl {
                            "Downloaded offline"
                        } else {
                            "Download for offline playback"
                        },
                    );
                    if dl_r.clicked() && !is_dl {
                        ui.ctx.toast(
                            Some(Icon::Download),
                            format!("Downloading \"{}\"…", t.title),
                        );
                        app.send_command(AppCommand::CacheTrackOffline(item.clone()));
                    }
                }
            });

            if ui.ctx.input.secondary_clicked
                && let Some(pos) = ui.ctx.input.pointer
                && row_rect.contains(pos)
            {
                app.open_context_menu(item, pos, None);
            }
        }
    });
}

fn show_top_artists_section(app: &mut GlassTubeApp, ui: &mut Ui, report: &RecapReport) {
    section(ui, "Top Artists", |ui| {
        if report.top_artists.is_empty() {
            ui.caption("No artist statistics recorded for this period yet.");
            return;
        }
        let max_plays = report
            .top_artists
            .first()
            .map(|a| a.play_count)
            .unwrap_or(1)
            .max(1) as f32;

        for (idx, a) in report.top_artists.iter().take(10).enumerate() {
            if idx > 0 {
                ui.separator();
            }
            let frac = (a.play_count as f32 / max_plays).clamp(0.06, 1.0);

            ui.horizontal(|ui| {
                let rank_str = format!("#{:02}", idx + 1);
                if idx < 3 {
                    ui.strong(&rank_str);
                } else {
                    ui.caption(&rank_str);
                }

                // Rounded thumbnail from artist's #1 track (click opens artist)
                let thumb_r =
                    draw_recap_thumb(app, ui, a.top_track_video_id.as_deref(), 40.0, 20.0);
                if thumb_r.clicked() {
                    app.open_artist_link(None, &a.artist);
                }

                Fill::new().min(120.0).show(ui, |ui| {
                    let avail_w = ui.available_width().max(120.0).floor();
                    let char_budget = ((avail_w - 16.0) / 7.2).clamp(16.0, 64.0) as usize;

                    // Clickable Artist Name -> opens Artist page
                    let artist_label = truncate_str(&a.artist, char_budget);
                    let artist_r =
                        ui.add(Button::new(&artist_label).icon(Icon::User).small().clear());
                    show_full_text_tooltip(ui, &artist_r, &format!("Go to artist: {}", a.artist));
                    if artist_r.clicked() {
                        app.open_artist_link(None, &a.artist);
                    }

                    // Stats + clickable Top Track by this artist
                    let stats_line = format!(
                        "{} plays · {} · {}% share · {} song{}",
                        a.play_count,
                        format_duration_short(a.total_secs),
                        a.share_percent,
                        a.unique_tracks.max(1),
                        if a.unique_tracks == 1 { "" } else { "s" }
                    );
                    ui.caption(&stats_line);

                    if let (Some(top_vid), Some(top_title)) =
                        (&a.top_track_video_id, &a.top_track_title)
                    {
                        let top_lbl = format!(
                            "Top: {}",
                            truncate_str(top_title, char_budget.saturating_sub(6).max(12))
                        );
                        let top_r = ui.add(Button::new(&top_lbl).icon(Icon::Play).small().clear());
                        show_full_text_tooltip(ui, &top_r, &format!("Play \"{top_title}\""));
                        if top_r.clicked() {
                            let item = artist_top_track_item(a, top_vid, top_title);
                            app.activate_item(&item);
                        }
                    }

                    draw_mini_proportion_bar(ui, (avail_w - 8.0).max(40.0), frac, idx < 3);
                });

                // Quick action icons: Play artist's #1 track, Open Artist page
                if let (Some(top_vid), Some(top_title)) =
                    (&a.top_track_video_id, &a.top_track_title)
                {
                    let play_r = ui.add(Button::icon_only(Icon::Play).small().clear());
                    show_full_text_tooltip(
                        ui,
                        &play_r,
                        &format!("Play {} — {}", a.artist, top_title),
                    );
                    if play_r.clicked() {
                        let item = artist_top_track_item(a, top_vid, top_title);
                        app.activate_item(&item);
                    }
                }
                let open_r = ui.add(Button::icon_only(Icon::ChevronRight).small().clear());
                show_full_text_tooltip(ui, &open_r, &format!("Open artist: {}", a.artist));
                if open_r.clicked() {
                    app.open_artist_link(None, &a.artist);
                }
            });
        }
    });
}

fn show_listening_rhythm_section(ui: &mut Ui, report: &RecapReport) {
    section(ui, "Listening Rhythm (Local Time)", |ui| {
        if ui.available_width() >= 820.0 {
            ui.grid(2, 18.0, |ui, col| match col {
                0 => draw_hour_heatmap(ui, &report.hour_distribution, report.peak_hour),
                _ => draw_weekday_bars(ui, &report.weekday_distribution, report.peak_weekday),
            });
        } else {
            draw_hour_heatmap(ui, &report.hour_distribution, report.peak_hour);
            ui.space(12.0);
            draw_weekday_bars(ui, &report.weekday_distribution, report.peak_weekday);
        }
    });
}

fn show_recent_plays_section(app: &mut GlassTubeApp, ui: &mut Ui, recent: &[RecentPlayStat]) {
    section(ui, "Recently Played Timeline", |ui| {
        for (idx, r) in recent.iter().take(10).enumerate() {
            if idx > 0 {
                ui.separator();
            }
            let item = recent_play_to_item(r);
            let rel_time = format_relative_timestamp(&r.played_at);

            let row_w = ui.available_width().max(140.0);
            let mut row_rect = Rect::from_min_size(Vec2::ZERO, Vec2::ZERO);

            ui.horizontal(|ui| {
                let thumb_r = draw_recap_thumb(app, ui, Some(&r.video_id), 34.0, 7.0);
                row_rect = rect(
                    thumb_r.rect.min.x - 8.0,
                    thumb_r.rect.min.y - 6.0,
                    row_w,
                    thumb_r.rect.height() + 24.0,
                );
                if thumb_r.clicked() {
                    app.activate_item(&item);
                }

                Fill::new().min(140.0).show(ui, |ui| {
                    let avail_w = ui.available_width().max(140.0).floor();
                    let char_budget = ((avail_w - 16.0) / 7.2).clamp(18.0, 72.0) as usize;

                    let title_r = ui.add(
                        Button::new(&truncate_str(&r.title, char_budget))
                            .small()
                            .clear(),
                    );
                    show_full_text_tooltip(ui, &title_r, &format!("Play \"{}\"", r.title));
                    if title_r.clicked() {
                        app.activate_item(&item);
                    }

                    ui.horizontal(|ui| {
                        let artist_r = ui.add(
                            Button::new(&truncate_str(
                                &r.artist,
                                char_budget.saturating_sub(14).max(12),
                            ))
                            .icon(Icon::User)
                            .small()
                            .clear(),
                        );
                        show_full_text_tooltip(
                            ui,
                            &artist_r,
                            &format!("Go to artist: {}", r.artist),
                        );
                        if artist_r.clicked() {
                            app.open_artist_link(None, &r.artist);
                        }
                        ui.caption(&format!("· {rel_time}"));
                    });
                });

                let play_r = ui.add(Button::icon_only(Icon::Play).small().clear());
                show_full_text_tooltip(ui, &play_r, &format!("Play \"{}\"", r.title));
                if play_r.clicked() {
                    app.activate_item(&item);
                }

                let q_r = ui.add(Button::icon_only(Icon::Plus).small().clear());
                show_full_text_tooltip(ui, &q_r, "Play Next");
                if q_r.clicked() {
                    app.send_command(AppCommand::QueueAddNext(item.clone()));
                }
            });

            if ui.ctx.input.secondary_clicked
                && let Some(pos) = ui.ctx.input.pointer
                && row_rect.contains(pos)
            {
                app.open_context_menu(item, pos, None);
            }
        }
    });
}

fn show_jam_room_section(app: &mut GlassTubeApp, ui: &mut Ui) {
    section(ui, "Listen Together — Jam Rooms (WebSocket Sync)", |ui| {
        let jam = app.jam_state.clone();
        if jam.connected {
            ui.horizontal(|ui| {
                ui.strong(&format!(
                    "{} Room: {}",
                    if jam.is_host { "Hosting" } else { "Joined" },
                    jam.room_code
                ));
                ui.spacer();
                if ui.button("Leave Room").clicked() {
                    app.send_command(AppCommand::LeaveJamRoom);
                }
            });
            ui.caption(&jam.status_message);
            ui.caption(&format!(
                "Share link: glasstube://jam/{}?server={}",
                jam.room_code, jam.server_url
            ));
            ui.space(8.0);
            ui.strong(&format!("Connected Listeners ({})", jam.peers.len()));
            for peer in &jam.peers {
                ui.caption(&format!(
                    "• {} {}",
                    peer.display_name,
                    if peer.is_host { "(Host)" } else { "(Synced)" }
                ));
            }
        } else {
            ui.caption("Host a local/LAN WebSocket Jam Room or join a friend's room to sync playback and share a live queue.");
            ui.space(8.0);
            ui.horizontal(|ui| {
                ui.label("Display Name:");
                Fill::new().min(120.0).max(200.0).show(ui, |ui| {
                    ui.add(TextEdit::new(&mut app.jam_display_name).hint("Your name"));
                });
                ui.space(8.0);
                ui.label("Room Code:");
                Fill::new().min(100.0).max(160.0).show(ui, |ui| {
                    ui.add(TextEdit::new(&mut app.jam_room_code).hint("GLASS-1"));
                });
            });
            ui.space(6.0);
            ui.horizontal(|ui| {
                ui.label("Server URL (to join):");
                Fill::new().min(200.0).max(360.0).show(ui, |ui| {
                    ui.add(TextEdit::new(&mut app.jam_server_url).hint("ws://127.0.0.1:17890"));
                });
            });
            ui.space(8.0);
            ui.horizontal(|ui| {
                if ui.prominent_button("Host Jam Room (Port 17890)").clicked() {
                    app.send_command(AppCommand::HostJamRoom {
                        room_code: app.jam_room_code.clone(),
                        display_name: app.jam_display_name.clone(),
                        port: 17890,
                    });
                }
                ui.space(8.0);
                if ui.button("Join Jam Room").clicked() {
                    app.send_command(AppCommand::JoinJamRoom {
                        server_url: app.jam_server_url.clone(),
                        room_code: app.jam_room_code.clone(),
                        display_name: app.jam_display_name.clone(),
                    });
                }
            });
        }
    });
}

fn draw_hour_heatmap(ui: &mut Ui, hours: &[u32; 24], peak_hour: Option<u8>) {
    let peak_note = peak_hour
        .map(|h| format!("Peak: {}", format_hour_12h(h)))
        .unwrap_or_else(|| "No peak yet".into());
    ui.horizontal(|ui| {
        ui.strong("24-Hour Activity");
        ui.spacer();
        ui.caption(&peak_note);
    });
    ui.space(6.0);

    let max_val = hours.iter().copied().max().unwrap_or(1).max(1) as f32;
    let w = ui.available_width().max(240.0).floor();
    let h = 68.0;
    let resp = ui.allocate_response(vec2(w, h), Sense::Hover);
    let r = resp.rect;
    let accent = ui.ctx.theme.accent;
    let bg = ui.surface.strong_fill_color().alpha(0.24);
    let gap = 3.0;
    let cell_w = ((w - gap * 23.0) / 24.0).max(4.0);
    let pointer = ui.ctx.input.pointer;
    let mut hovered_hr: Option<(usize, u32, Rect)> = None;

    {
        let mut p = ui.painter();
        for (hr, &count) in hours.iter().enumerate() {
            let frac = (count as f32 / max_val).clamp(0.0, 1.0);
            let x = r.min.x + hr as f32 * (cell_w + gap);
            let cell_r = rect(x, r.min.y, cell_w, h);
            let is_peak = peak_hour == Some(hr as u8) && count > 0;
            let is_hov = pointer.is_some_and(|pt| cell_r.contains(pt));
            if is_hov {
                hovered_hr = Some((hr, count, cell_r));
            }
            p.fill(cell_r, 5.0, bg);
            if count > 0 {
                let fill_h = (h * (0.16 + 0.84 * frac)).min(h);
                let fill_r = rect(x, r.max.y - fill_h, cell_w, fill_h);
                let alpha = if is_hov || is_peak {
                    0.96
                } else {
                    0.34 + 0.56 * frac
                };
                p.fill(fill_r, 5.0, accent.alpha(alpha));
            }
        }
    }

    if let Some((hr, count, cell_r)) = hovered_hr {
        let lbl = format!(
            "{} — {} play{}",
            format_hour_12h(hr as u8),
            count,
            if count == 1 { "" } else { "s" }
        );
        tooltip(ui.ctx, resp.id.with(hr), cell_r, &lbl);
    }

    ui.space(4.0);
    ui.horizontal(|ui| {
        ui.caption("12 AM");
        ui.spacer();
        ui.caption("6 AM");
        ui.spacer();
        ui.caption("12 PM");
        ui.spacer();
        ui.caption("6 PM");
        ui.spacer();
        ui.caption("11 PM");
    });
}

fn draw_weekday_bars(ui: &mut Ui, weekdays: &[u32; 7], peak_weekday: Option<u8>) {
    let peak_note = peak_weekday
        .and_then(|d| WEEKDAY_NAMES.get(d as usize))
        .map(|n| format!("Top day: {n}"))
        .unwrap_or_else(|| "No peak yet".into());
    ui.horizontal(|ui| {
        ui.strong("Day of Week");
        ui.spacer();
        ui.caption(&peak_note);
    });
    ui.space(6.0);

    let total: u32 = weekdays.iter().copied().sum();
    let max_val = weekdays.iter().copied().max().unwrap_or(1).max(1) as f32;
    let accent = ui.ctx.theme.accent;
    let bg = ui.surface.strong_fill_color().alpha(0.24);
    let bar_w = (ui.available_width() - 126.0).clamp(80.0, 520.0).floor();

    for (idx, &count) in weekdays.iter().enumerate() {
        let is_peak = peak_weekday == Some(idx as u8) && count > 0;
        let pct = count.saturating_mul(100).checked_div(total).unwrap_or(0);
        ui.horizontal(|ui| {
            if is_peak {
                ui.strong(WEEKDAY_SHORT[idx]);
            } else {
                ui.caption(WEEKDAY_SHORT[idx]);
            }
            ui.space(6.0);
            let frac = (count as f32 / max_val).clamp(0.0, 1.0);
            let r = ui.allocate(vec2(bar_w, 12.0));
            let mut p = ui.painter();
            p.fill(r, 6.0, bg);
            if count > 0 {
                let fill_w = (bar_w * frac).max(8.0);
                p.fill(
                    rect(r.min.x, r.min.y, fill_w, 12.0),
                    6.0,
                    accent.alpha(if is_peak { 0.96 } else { 0.62 }),
                );
            }
            ui.space(6.0);
            ui.caption(&format!("{count} ({pct}%)"));
        });
    }
}

fn draw_mini_proportion_bar(ui: &mut Ui, width: f32, frac: f32, highlight: bool) {
    let w = width.max(32.0).floor();
    let r = ui.allocate(vec2(w, 4.0));
    let bg = ui.surface.strong_fill_color().alpha(0.24);
    let accent = ui.ctx.theme.accent;
    let mut p = ui.painter();
    p.fill(r, 2.0, bg);
    let fill_w = (w * frac.clamp(0.0, 1.0)).max(6.0);
    p.fill(
        rect(r.min.x, r.min.y, fill_w, 4.0),
        2.0,
        accent.alpha(if highlight { 0.90 } else { 0.56 }),
    );
}

fn draw_recap_thumb(
    app: &mut GlassTubeApp,
    ui: &mut Ui,
    video_id: Option<&str>,
    dim: f32,
    radius: f32,
) -> Response {
    let resp = ui.allocate_response(vec2(dim, dim), Sense::Click);
    let r = resp.rect;
    let thumb_url = video_id
        .filter(|v| !v.is_empty() && !v.starts_with("local:"))
        .map(|v| format!("https://i.ytimg.com/vi/{v}/hqdefault.jpg"));

    if let Some(url) = thumb_url.as_deref() {
        app.artwork.ensure_requested(&app.cmd_tx, url, false);
        if let Some(img_id) = app.artwork.get_image(url) {
            ui.painter()
                .image(r, radius, img_id, rect(0.0, 0.0, 1.0, 1.0), Color::WHITE);
            return resp;
        }
    }

    let fill = ui.surface.strong_fill_color();
    let accent = ui.ctx.theme.accent.alpha(0.26);
    let icon_col = ui.surface.secondary_color();
    let mut p = ui.painter();
    p.gradient(r, radius, accent, fill, vec2(0.2, 1.0));
    p.icon(
        r.center(),
        (dim * 0.42).clamp(12.0, 24.0),
        Icon::Music,
        icon_col,
    );
    resp
}

fn track_stat_to_item(t: &TopTrackStat) -> MediaItem {
    let thumb = (!t.video_id.starts_with("local:"))
        .then(|| format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", t.video_id));
    MediaItem {
        kind: MediaKind::Song,
        title: t.title.clone(),
        subtitle: t.artist.clone(),
        video_id: Some(t.video_id.clone()),
        thumbnail_url: thumb,
        ..Default::default()
    }
}

fn artist_top_track_item(a: &TopArtistStat, video_id: &str, title: &str) -> MediaItem {
    let thumb = (!video_id.starts_with("local:"))
        .then(|| format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg"));
    MediaItem {
        kind: MediaKind::Song,
        title: title.to_string(),
        subtitle: a.artist.clone(),
        video_id: Some(video_id.to_string()),
        thumbnail_url: thumb,
        ..Default::default()
    }
}

fn recent_play_to_item(r: &RecentPlayStat) -> MediaItem {
    let thumb = (!r.video_id.starts_with("local:"))
        .then(|| format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", r.video_id));
    MediaItem {
        kind: MediaKind::Song,
        title: r.title.clone(),
        subtitle: r.artist.clone(),
        video_id: Some(r.video_id.clone()),
        thumbnail_url: thumb,
        ..Default::default()
    }
}

fn format_duration_short(total_secs: u64) -> String {
    let total_mins = (total_secs / 60).max(if total_secs > 0 { 1 } else { 0 });
    let hours = total_mins / 60;
    let mins = total_mins % 60;
    if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{mins}m")
    }
}

fn format_hour_12h(hour: u8) -> String {
    let h = hour % 24;
    match h {
        0 => "12 AM".to_string(),
        1..=11 => format!("{h} AM"),
        12 => "12 PM".to_string(),
        _ => format!("{} PM", h - 12),
    }
}

fn format_relative_timestamp(rfc3339: &str) -> String {
    let Ok(dt) = chrono::DateTime::parse_from_rfc3339(rfc3339) else {
        return String::new();
    };
    let elapsed = chrono::Utc::now().signed_duration_since(dt.with_timezone(&chrono::Utc));
    let secs = elapsed.num_seconds();
    if secs < 90 {
        "Just now".to_string()
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else if secs < 86_400 {
        format!("{}h ago", secs / 3600)
    } else if secs < 172_800 {
        "Yesterday".to_string()
    } else {
        let local = dt.with_timezone(&chrono::Local);
        local.format("%b %e").to_string()
    }
}

fn format_shareable_summary(report: &RecapReport) -> String {
    let mut out = format!(
        "GlassTube Recap ({})\n{} plays · {} · {} unique tracks · {} artists · {}% discovery\n",
        report.period.label(),
        report.total_plays,
        format_duration_short(report.total_secs),
        report.unique_tracks,
        report.unique_artists,
        report.discovery_percent,
    );
    if !report.listening_persona.is_empty() {
        out.push_str(&format!("Persona: {}\n", report.listening_persona));
    }
    if !report.top_artists.is_empty() {
        out.push_str("\nTop Artists:\n");
        for (i, a) in report.top_artists.iter().take(5).enumerate() {
            out.push_str(&format!(
                "  {}. {} ({} plays · {})\n",
                i + 1,
                a.artist,
                a.play_count,
                format_duration_short(a.total_secs)
            ));
        }
    }
    if !report.top_tracks.is_empty() {
        out.push_str("\nTop Tracks:\n");
        for (i, t) in report.top_tracks.iter().take(5).enumerate() {
            out.push_str(&format!(
                "  {}. {} — {} ({} plays)\n",
                i + 1,
                t.title,
                t.artist,
                t.play_count
            ));
        }
    }
    out
}
