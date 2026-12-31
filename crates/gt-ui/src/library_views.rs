use gt_core::{AppCommand, NavSection, PlaylistPrivacy};
use rust_glass::prelude::*;

use crate::GlassTubeApp;
use crate::local_views::{
    LibrarySection, show_local_files_view, show_offline_cache_view, show_smart_playlists_view,
};
use crate::media::{show_shelf, truncate_str};

pub(crate) fn show_library_page(app: &mut GlassTubeApp, ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.heading("Library");
        ui.spacer();
        let imp_label = if app.show_playlist_importer {
            "Close Importer"
        } else {
            "Import Playlist"
        };
        let imp_btn = if app.show_playlist_importer {
            Button::new(imp_label).icon(Icon::Close).small()
        } else {
            Button::new(imp_label).icon(Icon::Download).small().clear()
        };
        if ui.add(imp_btn).clicked() {
            app.show_playlist_importer = !app.show_playlist_importer;
        }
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

    if app.show_playlist_importer {
        ui.space(10.0);
        show_playlist_importer_card(app, ui);
    }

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

fn show_playlist_importer_card(app: &mut GlassTubeApp, ui: &mut Ui) {
    section(
        ui,
        "Import Playlist — Spotify, Apple Music, CSV, M3U or Plain Text",
        |ui| {
            ui.caption(
                "Paste a public Spotify or Apple Music playlist URL, or paste lines like \"Artist - Song\" or CSV.",
            );
            ui.space(6.0);
            ui.add(
                TextEdit::new(&mut app.import_input_buf)
                    .hint("https://open.spotify.com/playlist/...  or  Daft Punk - Digital Love"),
            );
            ui.space(8.0);
            ui.horizontal(|ui| {
                if app.import_loading {
                    ui.spinner();
                    ui.space(6.0);
                    let st = if app.import_status.is_empty() {
                        "Resolving tracks on YouTube Music…"
                    } else {
                        &app.import_status
                    };
                    ui.caption(st);
                } else {
                    if ui.prominent_button("Match on YouTube Music").clicked()
                        && !app.import_input_buf.trim().is_empty()
                    {
                        app.import_loading = true;
                        app.import_status = "Parsing playlist source…".to_string();
                        app.import_preview = None;
                        app.send_command(AppCommand::ImportPlaylistResolve {
                            input: app.import_input_buf.clone(),
                        });
                    }
                    if (!app.import_input_buf.is_empty() || app.import_preview.is_some())
                        && ui.button("Clear").clicked()
                    {
                        app.import_input_buf.clear();
                        app.import_preview = None;
                    }
                }
            });

            if let Some(preview) = app.import_preview.as_mut() {
                ui.space(10.0);
                ui.separator();
                ui.space(8.0);

                let total = preview.rows.len();
                let selected_count = preview
                    .rows
                    .iter()
                    .filter(|r| r.selected && r.matched.is_some())
                    .count();
                ui.horizontal(|ui| {
                    ui.strong(&format!(
                        "{} Match Preview ({selected_count}/{total} selected)",
                        preview.source_label
                    ));
                    ui.spacer();
                    if ui.add(Button::new("Select All").small().clear()).clicked() {
                        for r in &mut preview.rows {
                            if r.matched.is_some() {
                                r.selected = true;
                            }
                        }
                    }
                    if ui.add(Button::new("Select None").small().clear()).clicked() {
                        for r in &mut preview.rows {
                            r.selected = false;
                        }
                    }
                });
                ui.space(6.0);

                ui.horizontal(|ui| {
                    Fill::new().min(180.0).max(340.0).show(ui, |ui| {
                        ui.add(
                            TextEdit::new(&mut preview.playlist_title).hint("Target Playlist Name"),
                        );
                    });
                    for p in [
                        PlaylistPrivacy::Private,
                        PlaylistPrivacy::Unlisted,
                        PlaylistPrivacy::Public,
                    ] {
                        let clicked = if app.import_privacy == p {
                            ui.prominent_button(p.label()).clicked()
                        } else {
                            ui.button(p.label()).clicked()
                        };
                        if clicked {
                            app.import_privacy = p;
                        }
                    }
                });

                ui.space(8.0);
                let list_h = (preview.rows.len() as f32 * 64.0).clamp(110.0, 270.0);
                ScrollArea::new()
                    .id("import_preview_rows")
                    .height(list_h)
                    .show(ui, |ui| {
                        for row in &mut preview.rows {
                            ui.horizontal(|ui| {
                                if row.matched.is_some() {
                                    ui.checkbox(&mut row.selected, "");
                                } else {
                                    ui.caption("✕");
                                }
                                let src = if row.source_artist.is_empty() {
                                    row.source_title.clone()
                                } else {
                                    format!("{} — {}", row.source_artist, row.source_title)
                                };
                                Fill::new().min(120.0).show(ui, |ui| {
                                    ui.caption(&truncate_str(&src, 34));
                                    if let Some(m) = &row.matched {
                                        ui.strong(&truncate_str(
                                            &format!("→ {} · {}", m.title, m.subtitle),
                                            46,
                                        ));
                                    } else {
                                        ui.caption("No match found on YouTube Music");
                                    }
                                });
                                if row.matched.is_some() {
                                    let pct = (row.confidence * 100.0).round() as u32;
                                    ui.caption(&format!("{pct}%"));
                                }
                            });
                            ui.separator();
                        }
                    });

                ui.space(10.0);
                let chosen_items: Vec<gt_core::MediaItem> = preview
                    .rows
                    .iter()
                    .filter(|r| r.selected)
                    .filter_map(|r| r.matched.clone())
                    .collect();
                let target_title = preview.playlist_title.clone();
                let signed_in = app.is_signed_in();

                let mut commit_action: Option<bool> = None; // Some(queue_only)
                ui.horizontal(|ui| {
                    if signed_in
                        && !chosen_items.is_empty()
                        && ui
                            .prominent_button(&format!(
                                "Create YTM Playlist ({} songs)",
                                chosen_items.len()
                            ))
                            .clicked()
                    {
                        commit_action = Some(false);
                    }
                    if !chosen_items.is_empty()
                        && ui
                            .button(&format!("Play / Queue ({} songs)", chosen_items.len()))
                            .clicked()
                    {
                        commit_action = Some(true);
                    }
                });

                if let Some(queue_only) = commit_action {
                    app.send_command(AppCommand::ImportPlaylistCommit {
                        title: target_title,
                        privacy: app.import_privacy,
                        items: chosen_items,
                        queue_only,
                    });
                    app.show_playlist_importer = false;
                }
            }
        },
    );
}
