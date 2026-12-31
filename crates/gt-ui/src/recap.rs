use gt_core::{AppCommand, MediaItem, MediaKind, RecapPeriod};
use rust_glass::prelude::*;

use crate::GlassTubeApp;
use crate::media::{show_full_text_tooltip, truncate_str};

/// Renders the Always-On Local Recap Analytics Dashboard & Listen Together (Jam Rooms) panel.
pub fn show_recap_page(app: &mut GlassTubeApp, ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.heading("Recap & Listen Together");
        ui.spacer();
        if ui.button("Refresh Stats").clicked() {
            app.send_command(AppCommand::LoadRecap(app.recap_period));
        }
    });
    ui.caption(
        "Always-on local SQLite listening analytics (zero cloud tracking) + WebSocket Jam Rooms.",
    );
    ui.space(12.0);

    // Period selector pills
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
    });
    ui.space(14.0);

    let report = app.recap_report.clone();
    let total_mins = report.total_secs / 60;
    let hours = total_mins / 60;
    let mins = total_mins % 60;
    let time_str = if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{mins}m")
    };

    // Hero KPI Cards (must use ui.grid, never ui.card inside ui.horizontal!)
    let kpi_items: [(&str, String); 4] = [
        ("Total Plays", report.total_plays.to_string()),
        ("Listening Time", time_str),
        (
            "Unique Tracks / Artists",
            format!("{} / {}", report.unique_tracks, report.unique_artists),
        ),
        (
            "Daily Streak (Best)",
            format!(
                "{}d ({}d)",
                report.current_streak_days, report.longest_streak_days
            ),
        ),
    ];
    if ui.available_width() >= 680.0 {
        ui.grid(4, 12.0, |ui, col| {
            let (label, value) = &kpi_items[col];
            ui.card(|ui| {
                ui.caption(label);
                ui.space(4.0);
                ui.heading(value);
            });
        });
    } else {
        for row in 0..2 {
            ui.grid(2, 12.0, |ui, col| {
                let (label, value) = &kpi_items[row * 2 + col];
                ui.card(|ui| {
                    ui.caption(label);
                    ui.space(4.0);
                    ui.heading(value);
                });
            });
            if row == 0 {
                ui.space(10.0);
            }
        }
    }

    ui.space(14.0);

    // 24-Hour Listening Activity Heatmap + Weekday Distribution
    section(ui, "Listening Activity Heatmap (24h & Day of Week)", |ui| {
        draw_hour_heatmap(ui, &report.hour_distribution);
        ui.space(10.0);
        draw_weekday_bars(ui, &report.weekday_distribution);
    });

    ui.space(14.0);

    // Top Artists & Top Tracks
    section(ui, "Top Tracks", |ui| {
        if report.top_tracks.is_empty() {
            ui.caption("Start playing music in GlassTube to build your Always-On Local Recap!");
        } else {
            for (idx, t) in report.top_tracks.iter().take(10).enumerate() {
                ui.horizontal(|ui| {
                    ui.strong(&format!("#{:02}", idx + 1));
                    ui.space(6.0);
                    let title_r = ui.label(&truncate_str(&t.title, 34));
                    show_full_text_tooltip(ui, &title_r, &t.title);
                    let artist_r = ui.caption(&format!("• {}", truncate_str(&t.artist, 22)));
                    show_full_text_tooltip(ui, &artist_r, &t.artist);
                    ui.spacer();
                    ui.caption(&format!(
                        "{} plays ({}m)",
                        t.play_count,
                        (t.total_secs / 60).max(1)
                    ));
                    ui.space(6.0);
                    if ui.button("▶").clicked() {
                        let thumb = (!t.video_id.starts_with("local:")).then(|| {
                            format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", t.video_id)
                        });
                        let item = MediaItem {
                            kind: MediaKind::Song,
                            title: t.title.clone(),
                            subtitle: t.artist.clone(),
                            video_id: Some(t.video_id.clone()),
                            thumbnail_url: thumb,
                            ..Default::default()
                        };
                        app.activate_item(&item);
                    }
                });
                ui.space(4.0);
            }
        }
    });

    ui.space(14.0);

    section(ui, "Top Artists", |ui| {
        if report.top_artists.is_empty() {
            ui.caption("No artist statistics recorded for this period yet.");
        } else {
            for (idx, a) in report.top_artists.iter().take(10).enumerate() {
                ui.horizontal(|ui| {
                    ui.strong(&format!("#{:02}", idx + 1));
                    ui.space(6.0);
                    let a_r = ui.strong(&truncate_str(&a.artist, 36));
                    show_full_text_tooltip(ui, &a_r, &a.artist);
                    ui.spacer();
                    ui.caption(&format!(
                        "{} plays • {} min",
                        a.play_count,
                        (a.total_secs / 60).max(1)
                    ));
                });
                ui.space(3.0);
            }
        }
    });

    ui.space(16.0);

    // Listen Together (Jam Rooms) WebSocket Sync Section
    show_jam_room_section(app, ui);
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

fn draw_hour_heatmap(ui: &mut Ui, hours: &[u32; 24]) {
    ui.caption("Hourly Activity (00:00 – 23:00 UTC)");
    ui.space(4.0);
    let max_val = hours.iter().copied().max().unwrap_or(1).max(1) as f32;
    let w = ui.available_width().max(260.0);
    let h = 48.0;
    let r = ui.allocate(vec2(w, h));
    let accent = ui.ctx.theme.accent;
    let bg = ui.surface.strong_fill_color().alpha(0.26);
    let mut p = ui.painter();
    let gap = 3.0;
    let cell_w = ((w - gap * 23.0) / 24.0).max(4.0);
    for (hr, &count) in hours.iter().enumerate() {
        let frac = (count as f32 / max_val).clamp(0.0, 1.0);
        let x = r.min.x + hr as f32 * (cell_w + gap);
        let cell_r = rect(x, r.min.y, cell_w, h);
        p.fill(cell_r, 5.0, bg);
        if count > 0 {
            let fill_h = (h * (0.18 + 0.82 * frac)).min(h);
            let fill_r = rect(x, r.max.y - fill_h, cell_w, fill_h);
            p.fill(fill_r, 5.0, accent.alpha(0.30 + 0.68 * frac));
        }
    }
}

fn draw_weekday_bars(ui: &mut Ui, weekdays: &[u32; 7]) {
    const NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let max_val = weekdays.iter().copied().max().unwrap_or(1).max(1) as f32;
    let accent = ui.ctx.theme.accent;
    let bg = ui.surface.strong_fill_color().alpha(0.26);
    // Compute bar width once before horizontal rows to prevent flex-layout oscillation.
    let bar_w = (ui.available_width() - 108.0).clamp(100.0, 620.0);
    for (idx, &count) in weekdays.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.caption(NAMES[idx]);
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
                    accent.alpha(0.85),
                );
            }
            ui.space(6.0);
            ui.caption(&count.to_string());
        });
    }
}
