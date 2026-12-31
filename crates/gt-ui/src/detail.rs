use gt_core::{AppCommand, DetailPage, MediaKind};
use gt_local::{deduplicate_items, export_csv, export_m3u};
use rust_glass::prelude::*;

use crate::GlassTubeApp;
use crate::artwork::draw_artwork;
use crate::media::{show_media_row, show_shelf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaylistSort {
    #[default]
    Default,
    TitleAsc,
    SubtitleAsc,
}

impl PlaylistSort {
    pub fn label(self) -> &'static str {
        match self {
            PlaylistSort::Default => "Default Order",
            PlaylistSort::TitleAsc => "Title (A–Z)",
            PlaylistSort::SubtitleAsc => "Artist (A–Z)",
        }
    }
}

/// Renders the active Album, Playlist, Artist, or Podcast detail view on top of the main region.
pub fn show_detail_page(app: &mut GlassTubeApp, ui: &mut Ui) {
    ui.horizontal(|ui| {
        if ui.button("← Back").clicked() {
            app.pop_detail();
            return;
        }
        ui.spacer();
        if let Some(detail) = app.active_detail() {
            let bid = detail.browse_id.clone();
            if ui.button("Refresh").clicked() {
                app.detail_loading = true;
                app.send_command(AppCommand::OpenDetail {
                    browse_id: bid,
                    params: None,
                    continuation: None,
                });
            }
        }
    });
    ui.space(10.0);

    if app.detail_loading && app.active_detail().is_none() {
        ui.card(|ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.space(8.0);
                ui.label("Loading from YouTube Music…");
            });
        });
        return;
    }

    let Some(detail) = app.active_detail().cloned() else {
        return;
    };

    show_detail_header(app, ui, &detail);
    ui.space(16.0);

    if !detail.tracks.is_empty() {
        show_detail_tracks(app, ui, &detail);
        ui.space(16.0);
    }

    for (idx, shelf) in detail.shelves.iter().enumerate() {
        show_shelf(app, ui, shelf, idx);
    }

    if let Some(cont) = &detail.continuation {
        ui.horizontal_centered(|ui| {
            if app.detail_loading {
                ui.spinner();
            } else if ui.button("Load More").clicked() {
                app.detail_loading = true;
                app.send_command(AppCommand::OpenDetail {
                    browse_id: detail.browse_id.clone(),
                    params: None,
                    continuation: Some(cont.clone()),
                });
            }
        });
    }
}

fn show_detail_header(app: &mut GlassTubeApp, ui: &mut Ui, detail: &DetailPage) {
    let header = &detail.header;
    ui.card(|ui| {
        ui.horizontal(|ui| {
            draw_artwork(
                ui,
                &mut app.artwork,
                &app.cmd_tx,
                header.thumbnail_url.as_deref(),
                vec2(148.0, 148.0),
                18.0,
                true,
            );
            ui.space(16.0);

            let info_w = (ui.available_width() - 180.0).max(180.0);
            ui.vertical(info_w, |ui| {
                ui.caption(header.kind.label());
                ui.heading(&header.title);
                if !header.subtitle.is_empty() {
                    ui.secondary(&header.subtitle);
                }
                if let Some(sub2) = &header.second_subtitle {
                    ui.caption(sub2);
                }
                if let Some(desc) = &header.description {
                    ui.space(4.0);
                    ui.caption(desc);
                }
                ui.space(10.0);
                ui.horizontal(|ui| {
                    if !detail.tracks.is_empty() {
                        if ui.prominent_button("Play").clicked() {
                            app.send_command(AppCommand::PlayTrackList {
                                items: detail.tracks.clone(),
                                start_index: 0,
                                shuffle: false,
                            });
                        }
                        if ui.button("Shuffle").clicked() {
                            app.send_command(AppCommand::PlayTrackList {
                                items: detail.tracks.clone(),
                                start_index: 0,
                                shuffle: true,
                            });
                        }
                        if ui.button("Cache Offline").clicked() {
                            app.send_command(AppCommand::CachePlaylistOffline(
                                detail.tracks.clone(),
                            ));
                        }
                        if ui.button("Deduplicate").clicked() {
                            let (unique, removed) = deduplicate_items(&detail.tracks);
                            app.replace_active_detail_tracks(unique);
                            ui.ctx.toast(
                                Some(Icon::Check),
                                if removed == 0 {
                                    "No duplicate tracks found.".into()
                                } else {
                                    format!("Removed {removed} duplicate tracks from view.")
                                },
                            );
                        }
                        if ui.button("Copy M3U").clicked() {
                            let m3u = export_m3u(&header.title, &detail.tracks);
                            ui.ctx.copy_text(&m3u);
                            ui.ctx
                                .toast(Some(Icon::Check), "Copied M3U playlist to clipboard.");
                        }
                        if ui.button("Copy CSV").clicked() {
                            let csv = export_csv(&detail.tracks);
                            ui.ctx.copy_text(&csv);
                            ui.ctx
                                .toast(Some(Icon::Check), "Copied CSV playlist to clipboard.");
                        }
                    }

                    if let Some(channel_id) = &header.channel_id
                        && app.is_signed_in()
                    {
                        let subscribed = header.is_subscribed.unwrap_or(false);
                        let label = if subscribed {
                            "Subscribed"
                        } else {
                            "Subscribe"
                        };
                        let clicked = if subscribed {
                            ui.prominent_button(label).clicked()
                        } else {
                            ui.button(label).clicked()
                        };
                        if clicked {
                            app.send_command(AppCommand::ToggleSubscription {
                                channel_id: channel_id.clone(),
                                subscribe: !subscribed,
                            });
                        }
                    }

                    if header.is_editable_playlist
                        && let Some(pl_id) = &header.play_playlist_id
                        && ui.button("Delete Playlist").clicked()
                    {
                        app.send_command(AppCommand::DeletePlaylist {
                            playlist_id: pl_id.clone(),
                        });
                        app.pop_detail();
                    }
                });
            });
        });
    });
}

fn show_detail_tracks(app: &mut GlassTubeApp, ui: &mut Ui, detail: &DetailPage) {
    // Playlist/album search & sort toolbar
    if detail.header.kind == MediaKind::Playlist || detail.tracks.len() > 6 {
        ui.horizontal(|ui| {
            Fill::new().min(160.0).max(340.0).show(ui, |ui| {
                ui.add(
                    TextEdit::new(&mut app.detail_filter_query)
                        .search()
                        .hint("Filter tracks…"),
                );
            });
            ui.spacer();
            for sort_opt in [
                PlaylistSort::Default,
                PlaylistSort::TitleAsc,
                PlaylistSort::SubtitleAsc,
            ] {
                let clicked = if app.detail_sort == sort_opt {
                    ui.prominent_button(sort_opt.label()).clicked()
                } else {
                    ui.button(sort_opt.label()).clicked()
                };
                if clicked {
                    app.detail_sort = sort_opt;
                }
            }
        });
        ui.space(8.0);
    }

    let filter_lower = app.detail_filter_query.trim().to_ascii_lowercase();
    let mut visible: Vec<(usize, &gt_core::MediaItem)> = detail
        .tracks
        .iter()
        .enumerate()
        .filter(|(_, item)| {
            filter_lower.is_empty()
                || item.title.to_ascii_lowercase().contains(&filter_lower)
                || item.subtitle.to_ascii_lowercase().contains(&filter_lower)
        })
        .collect();

    match app.detail_sort {
        PlaylistSort::Default => {}
        PlaylistSort::TitleAsc => {
            visible.sort_by_key(|a| a.1.title.to_lowercase());
        }
        PlaylistSort::SubtitleAsc => {
            visible.sort_by_key(|a| a.1.subtitle.to_lowercase());
        }
    }

    let can_reorder = detail.header.is_editable_playlist
        && app.detail_sort == PlaylistSort::Default
        && filter_lower.is_empty();
    let playlist_id = detail.header.play_playlist_id.as_deref();

    let row_gap = match app.config.list_density {
        gt_core::ListDensity::Comfortable => 6.0,
        gt_core::ListDensity::Compact => 4.0,
    };

    for (display_idx, (orig_idx, item)) in visible.iter().enumerate() {
        if display_idx > 0 {
            ui.space(row_gap);
        }
        show_media_row(app, ui, item, Some(*orig_idx + 1));

        // Reorder & remove controls for user-owned playlists
        if can_reorder
            && let Some(pl_id) = playlist_id
            && let (Some(vid), Some(sv_id)) = (&item.video_id, &item.set_video_id)
        {
            ui.horizontal_right(|ui| {
                if *orig_idx > 0
                    && let Some(prev_sv) = detail.tracks[orig_idx - 1].set_video_id.as_ref()
                    && ui.add(Button::new("Move Up").small().clear()).clicked()
                {
                    app.send_command(AppCommand::MovePlaylistTrack {
                        playlist_id: pl_id.to_string(),
                        set_video_id: sv_id.clone(),
                        before_set_video_id: Some(prev_sv.clone()),
                    });
                }
                if ui.add(Button::new("Remove").small().clear()).clicked() {
                    app.send_command(AppCommand::RemoveFromPlaylist {
                        playlist_id: pl_id.to_string(),
                        video_id: vid.clone(),
                        set_video_id: sv_id.clone(),
                    });
                }
            });
        }
    }
}
