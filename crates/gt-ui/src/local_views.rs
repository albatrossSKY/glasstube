use gt_config::AppPaths;
use gt_core::{AppCommand, LibraryTab, LocalTrack, SmartPlaylistRule};
use rust_glass::prelude::*;

use crate::GlassTubeApp;
use crate::media::show_full_text_tooltip;

/// Middle-elides a file path only when it exceeds `max_chars` so both drive/root and filename stay visible.
fn elide_path_middle(path: &str, max_chars: usize) -> String {
    let chars: Vec<char> = path.chars().collect();
    if chars.len() <= max_chars || max_chars < 12 {
        return path.to_string();
    }
    let tail_len = (max_chars * 3 / 5).max(8);
    let head_len = max_chars.saturating_sub(tail_len + 1);
    let head: String = chars[..head_len].iter().collect();
    let tail: String = chars[chars.len() - tail_len..].iter().collect();
    format!("{head}…{tail}")
}

/// Unified sub-views inside the Library page (cloud synced + local/offline/smart).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LibrarySection {
    #[default]
    CloudPlaylists,
    CloudSongs,
    CloudAlbums,
    CloudArtists,
    CloudHistory,
    LocalFiles,
    OfflineCache,
    SmartPlaylists,
}

impl LibrarySection {
    pub const ALL: [LibrarySection; 8] = [
        LibrarySection::CloudPlaylists,
        LibrarySection::CloudSongs,
        LibrarySection::CloudAlbums,
        LibrarySection::CloudArtists,
        LibrarySection::CloudHistory,
        LibrarySection::LocalFiles,
        LibrarySection::OfflineCache,
        LibrarySection::SmartPlaylists,
    ];

    pub fn label(self) -> &'static str {
        match self {
            LibrarySection::CloudPlaylists => "Playlists",
            LibrarySection::CloudSongs => "Songs",
            LibrarySection::CloudAlbums => "Albums",
            LibrarySection::CloudArtists => "Artists",
            LibrarySection::CloudHistory => "History",
            LibrarySection::LocalFiles => "Local Hi-Res",
            LibrarySection::OfflineCache => "Offline Cache",
            LibrarySection::SmartPlaylists => "Smart Playlists",
        }
    }

    pub fn as_cloud_tab(self) -> Option<LibraryTab> {
        match self {
            LibrarySection::CloudPlaylists => Some(LibraryTab::Playlists),
            LibrarySection::CloudSongs => Some(LibraryTab::Songs),
            LibrarySection::CloudAlbums => Some(LibraryTab::Albums),
            LibrarySection::CloudArtists => Some(LibraryTab::Artists),
            LibrarySection::CloudHistory => Some(LibraryTab::History),
            _ => None,
        }
    }
}

/// Renders the Local Hi-Res Files tab (folder scanner, Smart Hybrid FLAC toggle, drag-drop hint).
pub fn show_local_files_view(app: &mut GlassTubeApp, ui: &mut Ui) {
    section(ui, "Local Hi-Res Library & Smart Hybrid Matching", |ui| {
        let mut hybrid = app.config.hybrid_flac_matching;
        if ui
            .toggle(
                &mut hybrid,
                "Smart Hybrid Hi-Res Match (auto-play local FLAC/ALAC when streaming matching YTM tracks)",
            )
            .changed
        {
            app.config.hybrid_flac_matching = hybrid;
            app.mark_config_dirty();
            app.send_command(AppCommand::SetHybridFlacMatching(hybrid));
        }

        ui.space(8.0);
        ui.horizontal(|ui| {
            Fill::new().min(180.0).max(460.0).show(ui, |ui| {
                ui.add(
                    TextEdit::new(&mut app.new_folder_buf)
                        .hint("Paste folder path (e.g. C:\\Music\\FLAC or ~/Music)…"),
                );
            });
            ui.add_enabled(!app.new_folder_buf.trim().is_empty(), |ui| {
                if ui.button("+ Add Folder").clicked() {
                    let path = app.new_folder_buf.trim().to_string();
                    if !app.config.local_folders.contains(&path) {
                        app.config.local_folders.push(path);
                        app.mark_config_dirty();
                    }
                    app.new_folder_buf.clear();
                }
            });
            if let Some(default_music) = AppPaths::default_music_dir()
                && ui.button("Use Music Folder").clicked()
            {
                let s = default_music.to_string_lossy().into_owned();
                if !app.config.local_folders.contains(&s) {
                    app.config.local_folders.push(s);
                    app.mark_config_dirty();
                }
            }
            if ui.prominent_button("Scan Folders").clicked() {
                app.local_scanning = true;
                let folders = app.config.local_folders.clone();
                app.send_command(AppCommand::ScanLocalFolders(folders));
            }
        });

        if !app.config.local_folders.is_empty() {
            ui.space(6.0);
            let mut remove_idx: Option<usize> = None;
            for (idx, folder) in app.config.local_folders.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.caption(folder);
                    ui.spacer();
                    if ui.add(Button::icon_only(Icon::Close)).clicked() {
                        remove_idx = Some(idx);
                    }
                });
            }
            if let Some(i) = remove_idx {
                app.config.local_folders.remove(i);
                app.mark_config_dirty();
            }
        } else {
            ui.space(4.0);
            ui.caption("Tip: Add a folder above, or drag-and-drop any FLAC/ALAC/WAV/MP3 file straight onto GlassTube.");
        }
    });

    ui.space(12.0);

    if app.local_scanning {
        ui.card(|ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.space(8.0);
                ui.label("Scanning local audio library with lofty…");
            });
        });
        return;
    }

    if app.local_tracks.is_empty() {
        ui.card(|ui| {
            ui.strong("No local tracks indexed yet");
            ui.caption("Click 'Use Music Folder' + 'Scan Folders', or drop an audio file anywhere on the window.");
        });
        return;
    }

    let lossless_count = app.local_tracks.iter().filter(|t| t.is_lossless).count();
    ui.horizontal(|ui| {
        Fill::new().min(180.0).max(360.0).show(ui, |ui| {
            ui.add(
                TextEdit::new(&mut app.local_filter_query)
                    .search()
                    .hint("Filter local tracks…"),
            );
        });
        ui.spacer();
        ui.caption(&format!(
            "{} files ({} lossless)",
            app.local_tracks.len(),
            lossless_count
        ));
        if ui.prominent_button("Play All").clicked() {
            let items: Vec<_> = app
                .local_tracks
                .iter()
                .map(LocalTrack::to_media_item)
                .collect();
            app.send_command(AppCommand::PlayTrackList {
                items,
                start_index: 0,
                shuffle: false,
            });
        }
    });

    ui.space(8.0);
    let q = app.local_filter_query.trim().to_ascii_lowercase();
    let tracks: Vec<LocalTrack> = app
        .local_tracks
        .iter()
        .filter(|t| {
            q.is_empty()
                || t.title.to_ascii_lowercase().contains(&q)
                || t.artist.to_ascii_lowercase().contains(&q)
                || t.album
                    .as_deref()
                    .is_some_and(|a| a.to_ascii_lowercase().contains(&q))
        })
        .cloned()
        .collect();

    ui.card(|ui| {
        for (idx, t) in tracks.iter().take(120).enumerate() {
            if idx > 0 {
                ui.separator();
            }
            ui.horizontal(|ui| {
                let item = t.to_media_item();
                let play_r = ui.add(Button::icon_only(Icon::Play));
                show_full_text_tooltip(ui, &play_r, &format!("Play \"{}\"", t.title));
                if play_r.clicked() {
                    app.send_command(AppCommand::PlayTrack(item.clone()));
                }

                Fill::new().min(180.0).show(ui, |ui| {
                    let avail_w = ui.available_width().max(180.0).floor();
                    let title_r = ui.strong(&t.title);
                    show_full_text_tooltip(ui, &title_r, &t.title);
                    let artist_line = match &t.album {
                        Some(alb) if !alb.trim().is_empty() => format!("{} · {alb}", t.artist),
                        _ => t.artist.clone(),
                    };
                    let artist_r = ui.caption(&artist_line);
                    show_full_text_tooltip(ui, &artist_r, &artist_line);

                    let path_budget = ((avail_w - 36.0) / 6.6).clamp(24.0, 140.0) as usize;
                    let path_label = elide_path_middle(&t.path, path_budget);
                    let path_r =
                        ui.add(Button::new(&path_label).icon(Icon::Folder).small().clear());
                    show_full_text_tooltip(ui, &path_r, &format!("Show in folder: {}", t.path));
                    if path_r.clicked() {
                        app.send_command(AppCommand::RevealLocalFile(t.path.clone()));
                    }
                });

                let badge = match (t.is_lossless, t.bit_depth) {
                    (true, Some(bd)) => format!(
                        "{} {bd}b/{:.1}k",
                        t.codec.label(),
                        t.sample_rate_hz as f32 / 1000.0
                    ),
                    _ => format!(
                        "{} {:.1}k",
                        t.codec.label(),
                        t.sample_rate_hz as f32 / 1000.0
                    ),
                };
                ui.caption(&badge);
                let reveal_r = ui.add(Button::icon_only(Icon::Folder));
                show_full_text_tooltip(ui, &reveal_r, "Show file in folder");
                if reveal_r.clicked() {
                    app.send_command(AppCommand::RevealLocalFile(t.path.clone()));
                }
                let copy_r = ui.add(Button::icon_only(Icon::Copy));
                show_full_text_tooltip(ui, &copy_r, "Copy local file path");
                if copy_r.clicked() {
                    ui.ctx.copy_text(&t.path);
                    ui.ctx
                        .toast(Some(Icon::Check), "Copied local file path to clipboard.");
                }
                let queue_r = ui.add(Button::icon_only(Icon::Plus));
                show_full_text_tooltip(ui, &queue_r, "Play Next");
                if queue_r.clicked() {
                    app.send_command(AppCommand::QueueAddNext(item));
                }
            });
        }
    });
}

/// Renders the Offline Cache & Downloads manager tab.
pub fn show_offline_cache_view(app: &mut GlassTubeApp, ui: &mut Ui) {
    section(ui, "Smart Offline Cache & Downloads", |ui| {
        let stats = app.offline_stats.clone();
        let used_mb = stats.total_bytes as f64 / (1024.0 * 1024.0);
        let quota_mb = (stats.quota_bytes.max(1)) as f64 / (1024.0 * 1024.0);
        let frac = (used_mb / quota_mb).clamp(0.0, 1.0) as f32;

        ui.horizontal(|ui| {
            ui.strong(&format!(
                "{used_mb:.1} MB / {quota_mb:.0} MB used ({} downloads, {} total cached)",
                stats.pinned_entries, stats.total_entries
            ));
            ui.spacer();
            let open_folder_r = ui.add(Button::new("Open Folder").icon(Icon::Folder));
            show_full_text_tooltip(ui, &open_folder_r, "Open offline downloads folder");
            if open_folder_r.clicked() {
                app.send_command(AppCommand::OpenOfflineCacheFolder);
            }
            if ui.button("Refresh").clicked() {
                app.send_command(AppCommand::LoadOfflineCache);
            }
            if ui.button("Clear Unpinned").clicked() {
                app.send_command(AppCommand::ClearUnpinnedOfflineCache);
            }
        });
        ui.space(6.0);
        ui.progress(frac);
    });

    ui.space(12.0);
    let entries = app.offline_entries.clone();
    if entries.is_empty() {
        ui.card(|ui| {
            ui.strong("No offline tracks cached yet");
            ui.caption("Click the Download button on the Player Bar or 'Cache Offline' on any Playlist to save tracks for offline playback.");
        });
        return;
    }

    ui.horizontal(|ui| {
        if ui.prominent_button("Play All Offline").clicked() {
            let items: Vec<_> = entries.iter().map(|e| e.to_media_item()).collect();
            app.send_command(AppCommand::PlayTrackList {
                items,
                start_index: 0,
                shuffle: false,
            });
        }
        if ui
            .add(Button::new("Open Downloads Folder").icon(Icon::Folder))
            .clicked()
        {
            app.send_command(AppCommand::OpenOfflineCacheFolder);
        }
    });
    ui.space(8.0);

    ui.card(|ui| {
        for (idx, entry) in entries.iter().enumerate() {
            if idx > 0 {
                ui.separator();
            }
            ui.horizontal(|ui| {
                let item = entry.to_media_item();
                let play_r = ui.add(Button::icon_only(Icon::Play));
                show_full_text_tooltip(ui, &play_r, &format!("Play \"{}\"", entry.title));
                if play_r.clicked() {
                    app.send_command(AppCommand::PlayTrack(item));
                }

                // Full-width track title, full artist/subtitle, and clickable local file link.
                Fill::new().min(180.0).show(ui, |ui| {
                    let avail_w = ui.available_width().max(180.0).floor();
                    let title_r = ui.strong(&entry.title);
                    show_full_text_tooltip(ui, &title_r, &entry.title);

                    if !entry.artist.trim().is_empty() {
                        let artist_r = ui.caption(&entry.artist);
                        show_full_text_tooltip(ui, &artist_r, &entry.artist);
                    }

                    let path_budget = ((avail_w - 36.0) / 6.6).clamp(24.0, 140.0) as usize;
                    let path_label = elide_path_middle(&entry.file_path, path_budget);
                    let path_r =
                        ui.add(Button::new(&path_label).icon(Icon::Folder).small().clear());
                    show_full_text_tooltip(
                        ui,
                        &path_r,
                        &format!("Show local file in folder:\n{}", entry.file_path),
                    );
                    if path_r.clicked() {
                        app.send_command(AppCommand::RevealLocalFile(entry.file_path.clone()));
                    }
                });

                let tag = if entry.pinned { "Pinned" } else { "Pre-cache" };
                ui.caption(&format!(
                    "{tag} · {} · {:.1} MB",
                    entry.codec.label(),
                    entry.size_bytes as f64 / (1024.0 * 1024.0)
                ));
                let reveal_r = ui.add(Button::icon_only(Icon::Folder));
                show_full_text_tooltip(ui, &reveal_r, "Show file in folder");
                if reveal_r.clicked() {
                    app.send_command(AppCommand::RevealLocalFile(entry.file_path.clone()));
                }
                let copy_r = ui.add(Button::icon_only(Icon::Copy));
                show_full_text_tooltip(ui, &copy_r, "Copy local file path");
                if copy_r.clicked() {
                    ui.ctx.copy_text(&entry.file_path);
                    ui.ctx
                        .toast(Some(Icon::Check), "Copied local file path to clipboard.");
                }
                let del_r = ui.add(Button::icon_only(Icon::Trash));
                show_full_text_tooltip(ui, &del_r, "Remove from offline cache");
                if del_r.clicked() {
                    app.send_command(AppCommand::RemoveOfflineEntry(entry.video_id.clone()));
                }
            });
        }
    });
}

/// Renders SQLite-backed Smart Playlists (built-in + custom dynamic rule builder).
pub fn show_smart_playlists_view(app: &mut GlassTubeApp, ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.strong("Dynamic Smart Playlists (SQLite Rules)");
        ui.spacer();
        let label = if app.show_new_smart_playlist {
            "Cancel"
        } else {
            "+ New Smart Playlist"
        };
        if ui.prominent_button(label).clicked() {
            app.show_new_smart_playlist = !app.show_new_smart_playlist;
        }
        if ui.button("Refresh").clicked() {
            app.send_command(AppCommand::LoadSmartPlaylists);
        }
    });

    if app.show_new_smart_playlist {
        ui.space(8.0);
        ui.card(|ui| {
            ui.strong("Build Custom Smart Playlist");
            ui.space(6.0);
            ui.add(TextEdit::new(&mut app.smart_pl_name).hint("Smart playlist name…"));
            ui.space(6.0);
            ui.add(
                TextEdit::new(&mut app.smart_pl_artist)
                    .hint("Optional: Artist contains (e.g. Daft Punk)…"),
            );
            ui.space(6.0);
            ui.toggle(
                &mut app.smart_pl_lossless_only,
                "Lossless files only (FLAC/ALAC/WAV)",
            );
            ui.toggle(&mut app.smart_pl_recent_30d, "Played in last 30 days");
            ui.space(8.0);
            ui.add_enabled(!app.smart_pl_name.trim().is_empty(), |ui| {
                if ui.prominent_button("Create Smart Playlist").clicked() {
                    let mut rules = Vec::new();
                    if app.smart_pl_lossless_only {
                        rules.push(SmartPlaylistRule::LosslessOnly);
                    }
                    if app.smart_pl_recent_30d {
                        rules.push(SmartPlaylistRule::PlayedWithinDays(30));
                    }
                    if !app.smart_pl_artist.trim().is_empty() {
                        rules.push(SmartPlaylistRule::ArtistContains(
                            app.smart_pl_artist.trim().to_string(),
                        ));
                    }
                    if rules.is_empty() {
                        rules.push(SmartPlaylistRule::LosslessOnly);
                    }
                    app.send_command(AppCommand::CreateSmartPlaylist {
                        name: app.smart_pl_name.trim().to_string(),
                        rules,
                    });
                    app.smart_pl_name.clear();
                    app.smart_pl_artist.clear();
                    app.show_new_smart_playlist = false;
                }
            });
        });
    }

    ui.space(10.0);
    let playlists = app.smart_playlists.clone();
    if playlists.is_empty() {
        ui.card(|ui| {
            ui.caption("Click Refresh to evaluate Smart Playlists.");
        });
        return;
    }

    for pl in playlists {
        ui.card(|ui| {
            ui.horizontal(|ui| {
                ui.strong(&pl.name);
                ui.caption(&format!("{} tracks", pl.matched_items.len()));
                ui.spacer();
                ui.add_enabled(!pl.matched_items.is_empty(), |ui| {
                    if ui.prominent_button("Play").clicked() {
                        app.send_command(AppCommand::PlayTrackList {
                            items: pl.matched_items.clone(),
                            start_index: 0,
                            shuffle: false,
                        });
                    }
                    if ui.button("Shuffle").clicked() {
                        app.send_command(AppCommand::PlayTrackList {
                            items: pl.matched_items.clone(),
                            start_index: 0,
                            shuffle: true,
                        });
                    }
                });
                if !pl.id.starts_with("builtin_")
                    && ui.add(Button::icon_only(Icon::Trash)).clicked()
                {
                    app.send_command(AppCommand::DeleteSmartPlaylist(pl.id.clone()));
                }
            });
            let rule_desc = pl
                .rules
                .iter()
                .map(SmartPlaylistRule::describe)
                .collect::<Vec<_>>()
                .join("  AND  ");
            ui.caption(&rule_desc);
        });
        ui.space(8.0);
    }
}
