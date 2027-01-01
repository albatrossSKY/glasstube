use gt_core::{AppCommand, LibraryTab, MediaItem, MediaKind, NavSection};
use rust_glass::context::Order;
use rust_glass::input::Key;
use rust_glass::prelude::*;

use crate::GlassTubeApp;
use crate::media::truncate_str;

/// Active floating Liquid Glass context menu opened via right-click on any track, card, or queue row.
#[derive(Debug, Clone)]
pub struct ContextMenuState {
    pub item: MediaItem,
    pub anchor: Vec2,
    pub show_playlist_picker: bool,
    pub queue_id: Option<u64>,
    pub opened_frame: u64,
}

/// Builds a canonical YouTube Music share URL for a track, playlist, album, or artist item.
pub fn youtube_music_share_url(item: &MediaItem) -> Option<String> {
    if let Some(vid) = item.video_id.as_deref().filter(|s| !s.is_empty()) {
        return Some(format!("https://music.youtube.com/watch?v={vid}"));
    }
    if let Some(pl) = item.playlist_id.as_deref().filter(|s| !s.is_empty()) {
        let clean = pl.strip_prefix("VL").unwrap_or(pl);
        return Some(format!("https://music.youtube.com/playlist?list={clean}"));
    }
    if let Some(bid) = item.browse_id.as_deref().filter(|s| !s.is_empty()) {
        if let Some(clean) = bid.strip_prefix("VL") {
            return Some(format!("https://music.youtube.com/playlist?list={clean}"));
        }
        return Some(format!("https://music.youtube.com/browse/{bid}"));
    }
    None
}

/// Extracts `(playlist_id, display_title)` pairs from the user's loaded Library Playlists feed.
fn user_playlists(app: &GlassTubeApp) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Some(feed) = app.library_feeds.get(&LibraryTab::Playlists) else {
        return out;
    };
    for shelf in &feed.shelves {
        for item in &shelf.items {
            let pid = item
                .playlist_id
                .as_deref()
                .or(item.browse_id.as_deref())
                .map(|raw| raw.strip_prefix("VL").unwrap_or(raw))
                .filter(|s| !s.is_empty() && *s != "LM" && *s != "SE");
            if let Some(id) = pid
                && !out.iter().any(|(existing, _)| existing == id)
            {
                out.push((id.to_string(), item.title.clone()));
            }
        }
    }
    out
}

/// Renders the floating Liquid Glass right-click context menu if open.
pub fn show_context_menu(app: &mut GlassTubeApp, ctx: &mut Context) {
    let Some(menu) = app.context_menu.clone() else {
        return;
    };

    // Close on Escape immediately.
    if ctx.input.take_key(Key::Escape) {
        app.context_menu = None;
        return;
    }

    let item = &menu.item;
    let is_playable = item.kind.is_playable() && item.video_id.is_some();
    let is_collection = !is_playable
        && matches!(
            item.kind,
            MediaKind::Album | MediaKind::Playlist | MediaKind::Podcast
        )
        && (item.browse_id.is_some() || item.playlist_id.is_some());
    let (artist_name, _) = item.split_artist_and_meta();
    let has_artist = item.artist_browse_id.is_some()
        || ((is_playable || is_collection)
            && !artist_name.is_empty()
            && artist_name != item.kind.label());
    let has_album = item.album_browse_id.is_some();
    let share_url = youtube_music_share_url(item);
    let can_add_playlist = is_playable && app.is_signed_in();

    let mut row_count = 0usize;
    if is_playable {
        row_count += 6; // Play Now, Play Next, Add to Queue, Start Radio, Download Offline, Track Overrides
        if can_add_playlist {
            row_count += 1;
        }
    } else if is_collection {
        row_count += 4; // Play Album/Playlist, Shuffle, Download Offline, Open Details
    } else {
        row_count += 1; // Open Details
    }
    if has_artist {
        row_count += 1;
    }
    if has_album {
        row_count += 1;
    }
    if menu.queue_id.is_some() {
        row_count += 1;
    }
    if share_url.is_some() {
        row_count += 1;
    }

    let menu_w = 256.0_f32.min((ctx.screen.width() - 24.0).max(190.0));
    let spacing = ctx.theme.spacing;
    // Account accurately for panel padding, title + optional subtitle, top separator,
    // optional bottom share separator, every small action button, and safe bottom margin.
    let btn_h = (ctx.theme.control_height * 0.85).max(30.0);
    let header_h = if item.subtitle.is_empty() { 48.0 } else { 70.0 };
    let top_sep_h = 14.0 + spacing * 2.0;
    let share_sep_h = if share_url.is_some() {
        6.0 + spacing * 2.0
    } else {
        0.0
    };
    let picker_extra = if menu.show_playlist_picker && can_add_playlist {
        142.0
    } else {
        0.0
    };
    let est_h = (24.0
        + header_h
        + top_sep_h
        + share_sep_h
        + row_count as f32 * (btn_h + spacing)
        + picker_extra
        + 10.0)
        .min((ctx.screen.height() - 24.0).max(180.0));

    let pad = 12.0;
    let x = menu
        .anchor
        .x
        .clamp(pad, (ctx.screen.max.x - menu_w - pad).max(pad));
    let y = menu
        .anchor
        .y
        .clamp(pad, (ctx.screen.max.y - est_h - pad).max(pad));
    let menu_rect = rect(x, y, menu_w, est_h);

    // Dismiss if the user clicks outside the menu on any frame after it opened.
    let pointer_outside = ctx.input.pointer.is_none_or(|p| !menu_rect.contains(p));
    if app.frame_counter > menu.opened_frame
        && pointer_outside
        && (ctx.input.pressed || ctx.input.secondary_clicked)
    {
        app.context_menu = None;
        return;
    }

    let mut close_menu = false;

    Panel::new("glass_context_menu", menu_rect)
        .order(Order::Popup)
        .corner(Corner::Radius(16.0))
        .padding(12.0)
        .show(ctx, |ui| {
            // Compact item header
            ui.strong(&truncate_str(&item.title, 26));
            if !item.subtitle.is_empty() {
                ui.caption(&truncate_str(&item.subtitle, 30));
            }
            ui.space(6.0);
            ui.separator();
            ui.space(6.0);

            if is_playable {
                if menu_action_button(ui, Icon::Play, "Play Now") {
                    app.activate_item(item);
                    close_menu = true;
                }
                if menu_action_button(ui, Icon::Plus, "Play Next") {
                    app.send_command(AppCommand::QueueAddNext(item.clone()));
                    ui.ctx.toast(
                        Some(Icon::Plus),
                        format!("Playing next: {}", truncate_str(&item.title, 32)),
                    );
                    close_menu = true;
                }
                if menu_action_button(ui, Icon::Layers, "Add to Queue") {
                    app.send_command(AppCommand::QueueAddLast(item.clone()));
                    ui.ctx.toast(
                        Some(Icon::Layers),
                        format!("Added to queue: {}", truncate_str(&item.title, 32)),
                    );
                    close_menu = true;
                }
                if menu_action_button(ui, Icon::Flash, "Start Song Radio") {
                    let mut radio_seed = item.clone();
                    if let Some(vid) = &radio_seed.video_id {
                        radio_seed.playlist_id = Some(format!("RDAMVM{vid}"));
                    }
                    app.activate_item(&radio_seed);
                    ui.ctx.toast(
                        Some(Icon::Flash),
                        format!("Started radio from {}", truncate_str(&item.title, 28)),
                    );
                    close_menu = true;
                }

                if can_add_playlist {
                    let label = if menu.show_playlist_picker {
                        "Add to Playlist  ▾"
                    } else {
                        "Add to Playlist…  ▸"
                    };
                    if menu_action_button(ui, Icon::Music, label)
                        && let Some(cm) = app.context_menu.as_mut()
                    {
                        cm.show_playlist_picker = !cm.show_playlist_picker;
                        if cm.show_playlist_picker
                            && !app.library_feeds.contains_key(&LibraryTab::Playlists)
                        {
                            app.library_loading = true;
                            app.send_command(AppCommand::LoadLibrary {
                                tab: LibraryTab::Playlists,
                                continuation: None,
                            });
                        }
                    }

                    if menu.show_playlist_picker {
                        let playlists = user_playlists(app);
                        ui.space(2.0);
                        ui.card(|ui| {
                            if playlists.is_empty() {
                                if app.library_loading {
                                    ui.horizontal(|ui| {
                                        ui.spinner();
                                        ui.space(6.0);
                                        ui.caption("Loading playlists…");
                                    });
                                } else {
                                    ui.caption("No editable playlists found yet.");
                                    if ui.add(Button::new("Refresh").small().clear()).clicked() {
                                        app.library_loading = true;
                                        app.send_command(AppCommand::LoadLibrary {
                                            tab: LibraryTab::Playlists,
                                            continuation: None,
                                        });
                                    }
                                }
                            } else {
                                ScrollArea::new()
                                    .id("ctx_menu_playlists")
                                    .height(106.0)
                                    .show(ui, |ui| {
                                        for (pl_id, pl_title) in &playlists {
                                            let pl_label = truncate_str(pl_title, 24);
                                            if ui
                                                .add(Button::new(&pl_label).small().clear())
                                                .clicked()
                                                && let Some(vid) = item.video_id.clone()
                                            {
                                                app.send_command(AppCommand::AddToPlaylist {
                                                    playlist_id: pl_id.clone(),
                                                    video_id: vid,
                                                });
                                                ui.ctx.toast(
                                                    Some(Icon::Check),
                                                    format!(
                                                        "Added to {}",
                                                        truncate_str(pl_title, 28)
                                                    ),
                                                );
                                                close_menu = true;
                                            }
                                        }
                                    });
                            }
                        });
                        ui.space(4.0);
                    }
                }

                if menu_action_button(ui, Icon::Download, "Download Offline") {
                    app.send_command(AppCommand::CacheTrackOffline(item.clone()));
                    ui.ctx.toast(
                        Some(Icon::Download),
                        format!("Caching offline: {}", truncate_str(&item.title, 28)),
                    );
                    close_menu = true;
                }

                if menu_action_button(ui, Icon::Sliders, "Track EQ & Trim") {
                    if app
                        .active_track
                        .as_ref()
                        .and_then(|t| t.video_id.as_deref())
                        != item.video_id.as_deref()
                    {
                        app.activate_item(item);
                    }
                    app.show_immersive = false;
                    app.navigate_to(NavSection::SoundLab);
                    close_menu = true;
                }
            } else if is_collection {
                let kind_label = item.kind.label();
                if menu_action_button(ui, Icon::Play, &format!("Play {kind_label}")) {
                    app.send_command(AppCommand::TriggerCollection {
                        browse_id: item.browse_id.clone(),
                        playlist_id: item.playlist_id.clone(),
                        title: item.title.clone(),
                        shuffle: false,
                        cache_offline: false,
                    });
                    close_menu = true;
                }
                if menu_action_button(ui, Icon::Flash, &format!("Shuffle {kind_label}")) {
                    app.send_command(AppCommand::TriggerCollection {
                        browse_id: item.browse_id.clone(),
                        playlist_id: item.playlist_id.clone(),
                        title: item.title.clone(),
                        shuffle: true,
                        cache_offline: false,
                    });
                    close_menu = true;
                }
                if menu_action_button(ui, Icon::Download, &format!("Download {kind_label}")) {
                    app.send_command(AppCommand::TriggerCollection {
                        browse_id: item.browse_id.clone(),
                        playlist_id: item.playlist_id.clone(),
                        title: item.title.clone(),
                        shuffle: false,
                        cache_offline: true,
                    });
                    ui.ctx.toast(
                        Some(Icon::Download),
                        format!(
                            "Downloading {}: {}",
                            kind_label,
                            truncate_str(&item.title, 26)
                        ),
                    );
                    close_menu = true;
                }
                if menu_action_button(ui, Icon::ChevronRight, "Open Details") {
                    app.activate_item(item);
                    close_menu = true;
                }
            } else if menu_action_button(ui, Icon::ChevronRight, "Open Details") {
                app.activate_item(item);
                close_menu = true;
            }

            if has_artist && menu_action_button(ui, Icon::User, "Go to Artist") {
                app.show_immersive = false;
                app.open_artist_link(item.artist_browse_id.clone(), &artist_name);
                close_menu = true;
            }

            if has_album
                && let Some(album_bid) = item.album_browse_id.clone()
                && menu_action_button(ui, Icon::Music, "Go to Album")
            {
                app.show_immersive = false;
                app.open_detail(album_bid, None);
                close_menu = true;
            }

            if let Some(qid) = menu.queue_id
                && menu_action_button(ui, Icon::Close, "Remove from Queue")
            {
                app.send_command(AppCommand::QueueRemove(qid));
                close_menu = true;
            }

            if let Some(url) = &share_url {
                ui.space(2.0);
                ui.separator();
                ui.space(2.0);
                if menu_action_button(ui, Icon::Link, "Copy YouTube Music Link") {
                    ui.ctx.copy_text(url);
                    ui.ctx
                        .toast(Some(Icon::Check), "Copied YouTube Music link to clipboard.");
                    close_menu = true;
                }
            }
        });

    if close_menu {
        app.context_menu = None;
    }
}

fn menu_action_button(ui: &mut Ui, icon: Icon, label: &str) -> bool {
    let w = ui.available_width().max(120.0);
    ui.add(Button::new(label).icon(icon).small().clear().width(w))
        .clicked()
}

#[cfg(test)]
mod tests {
    use gt_core::MediaKind;

    use super::*;

    #[test]
    fn share_url_handles_video_playlist_and_browse_ids() {
        let song = MediaItem {
            kind: MediaKind::Song,
            video_id: Some("dQw4w9WgXcQ".into()),
            ..Default::default()
        };
        assert_eq!(
            youtube_music_share_url(&song).as_deref(),
            Some("https://music.youtube.com/watch?v=dQw4w9WgXcQ")
        );

        let pl = MediaItem {
            kind: MediaKind::Playlist,
            browse_id: Some("VLPL12345".into()),
            ..Default::default()
        };
        assert_eq!(
            youtube_music_share_url(&pl).as_deref(),
            Some("https://music.youtube.com/playlist?list=PL12345")
        );

        let album = MediaItem {
            kind: MediaKind::Album,
            browse_id: Some("MPREb_abc".into()),
            ..Default::default()
        };
        assert_eq!(
            youtube_music_share_url(&album).as_deref(),
            Some("https://music.youtube.com/browse/MPREb_abc")
        );
    }
}
