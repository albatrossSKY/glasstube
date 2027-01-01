use gt_core::{
    AppCommand, LikeRating, ListDensity, MediaItem, MediaKind, MoodChip, PlaybackStatus, Shelf,
    ShelfLayout,
};
use rust_glass::context::Cursor;
use rust_glass::prelude::*;

use crate::GlassTubeApp;
use crate::artwork::draw_artwork;

const CAROUSEL_IDS: [&str; 32] = [
    "shelf_0", "shelf_1", "shelf_2", "shelf_3", "shelf_4", "shelf_5", "shelf_6", "shelf_7",
    "shelf_8", "shelf_9", "shelf_10", "shelf_11", "shelf_12", "shelf_13", "shelf_14", "shelf_15",
    "shelf_16", "shelf_17", "shelf_18", "shelf_19", "shelf_20", "shelf_21", "shelf_22", "shelf_23",
    "shelf_24", "shelf_25", "shelf_26", "shelf_27", "shelf_28", "shelf_29", "shelf_30", "shelf_31",
];

/// Renders a horizontal strip of YouTube Music mood/genre filter chips.
pub fn show_mood_chips(
    app: &mut GlassTubeApp,
    ui: &mut Ui,
    chips: &[MoodChip],
    id_prefix: &'static str,
) {
    if chips.is_empty() {
        return;
    }
    ScrollArea::horizontal()
        .id(id_prefix)
        .height(44.0)
        .fade_sides(16.0, 16.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let mut clicked_params: Option<Option<String>> = None;
                for chip in chips {
                    let is_active = chip.is_selected
                        || (app.home_chip_params.is_some() && app.home_chip_params == chip.params);
                    let resp = if is_active {
                        ui.prominent_button(&chip.label)
                    } else {
                        ui.button(&chip.label)
                    };
                    if resp.clicked() {
                        if is_active {
                            clicked_params = Some(None);
                        } else {
                            clicked_params = Some(chip.params.clone());
                        }
                    }
                }
                if let Some(next_params) = clicked_params {
                    app.home_chip_params = next_params.clone();
                    app.home_loading = true;
                    app.send_command(AppCommand::LoadHome {
                        chip_params: next_params,
                        continuation: None,
                    });
                }
            });
        });
    ui.space(8.0);
}

/// Renders a `Shelf` using its appropriate layout (`Carousel`, `Grid`, or responsive Track Tile Grid),
/// with an optional one-click "Play All" button whenever the shelf contains playable tracks.
pub fn show_shelf(app: &mut GlassTubeApp, ui: &mut Ui, shelf: &Shelf, shelf_idx: usize) {
    let playable_count = shelf
        .items
        .iter()
        .filter(|i| i.kind.is_playable() && i.video_id.is_some())
        .count();

    ui.horizontal(|ui| {
        Fill::new().min(120.0).show(ui, |ui| {
            if let Some(strap) = &shelf.strapline {
                ui.caption(strap);
            }
            ui.subheading(&shelf.title);
        });
        if playable_count >= 2 {
            let play_all_r = ui.add(Button::new("Play All").icon(Icon::Play).small().clear());
            show_full_text_tooltip(ui, &play_all_r, "Queue and play all songs in this section");
            if play_all_r.clicked() {
                app.play_shelf_tracks(shelf.items.clone());
            }
        }
        if let Some(more_id) = &shelf.more_browse_id
            && ui.add(Button::new("See all").small().clear()).clicked()
        {
            app.open_detail(more_id.clone(), shelf.more_browse_params.clone());
        }
    });
    ui.space(8.0);

    let all_mood_tiles =
        !shelf.items.is_empty() && shelf.items.iter().all(|i| i.kind == MediaKind::MoodGenre);

    if all_mood_tiles {
        show_mood_tile_grid(app, ui, &shelf.items);
    } else {
        match shelf.layout {
            ShelfLayout::Carousel => show_carousel(app, ui, &shelf.items, shelf_idx),
            ShelfLayout::Grid => show_grid(app, ui, &shelf.items),
            ShelfLayout::List => show_item_list(app, ui, &shelf.items),
        }
    }

    ui.space(20.0);
}

fn show_mood_tile_grid(app: &mut GlassTubeApp, ui: &mut Ui, items: &[MediaItem]) {
    let cols = if ui.available_width() >= 720.0 {
        4
    } else if ui.available_width() >= 480.0 {
        3
    } else {
        2
    };
    let mut start = 0;
    while start < items.len() {
        let end = (start + cols).min(items.len());
        let slice = &items[start..end];
        ui.grid(cols, 10.0, |ui, col| {
            if let Some(item) = slice.get(col) {
                let label = truncate_str(&item.title, 22);
                let resp = ui.button(&label);
                show_full_text_tooltip(ui, &resp, &item.title);
                if resp.clicked() {
                    app.activate_item(item);
                }
            }
        });
        ui.space(8.0);
        start = end;
    }
}

fn show_carousel(app: &mut GlassTubeApp, ui: &mut Ui, items: &[MediaItem], shelf_idx: usize) {
    let id = CAROUSEL_IDS[shelf_idx % CAROUSEL_IDS.len()];
    ScrollArea::horizontal()
        .id(id)
        .height(214.0)
        .fade_sides(18.0, 18.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                for item in items {
                    ui.vertical(152.0, |ui| {
                        show_media_card_body(app, ui, item, 144.0);
                    });
                }
            });
        });
}

fn show_grid(app: &mut GlassTubeApp, ui: &mut Ui, items: &[MediaItem]) {
    let avail = ui.available_width();
    let cols = if avail >= 860.0 {
        5
    } else if avail >= 680.0 {
        4
    } else if avail >= 500.0 {
        3
    } else {
        2
    };
    let mut chunk_start = 0;
    while chunk_start < items.len() {
        let end = (chunk_start + cols).min(items.len());
        let slice = &items[chunk_start..end];
        ui.grid(cols, 12.0, |ui, col| {
            if let Some(item) = slice.get(col) {
                show_media_card_body(app, ui, item, 140.0);
            }
        });
        ui.space(10.0);
        chunk_start = end;
    }
}

/// Renders a clean, borderless album/artist/playlist cover card (no heavy pill around titles)
/// with hover accent highlight, subtle cover play/open badge, and crisp readable subtitle.
fn show_media_card_body(app: &mut GlassTubeApp, ui: &mut Ui, item: &MediaItem, art_dim: f32) {
    let scale = ui.ctx.theme.body_size / 14.0;
    let title_sz = 14.5 * scale;
    let sub_sz = 12.8 * scale;

    let art_resp = draw_artwork(
        ui,
        &mut app.artwork,
        &app.cmd_tx,
        item.thumbnail_url.as_deref(),
        vec2(art_dim, art_dim),
        16.0,
        false,
    );

    let is_active = app
        .active_track
        .as_ref()
        .is_some_and(|t| t.video_id.is_some() && t.video_id == item.video_id);
    let is_playing = app.playback.status == PlaybackStatus::Playing;

    if art_resp.hovered || is_active {
        if art_resp.hovered {
            ui.ctx.cursor = Cursor::Pointer;
        }
        let accent = ui.ctx.theme.accent;
        let badge_r = Rect::from_center_size(art_resp.rect.center(), vec2(40.0, 40.0));
        {
            let mut p = ui.painter();
            p.fill(art_resp.rect, 16.0, Color::black(0.24));
            p.fill(
                badge_r,
                Corner::Capsule,
                if is_active {
                    accent.alpha(0.90)
                } else {
                    Color::black(0.58)
                },
            );
            if !is_active {
                p.icon(
                    badge_r.center(),
                    17.0,
                    if item.kind.is_playable() {
                        Icon::Play
                    } else {
                        Icon::ChevronRight
                    },
                    Color::WHITE,
                );
            }
        }
        if is_active {
            paint_live_eq_bars(
                ui,
                badge_r.shrink(11.0),
                is_playing,
                app.viz_phase,
                &app.viz_smoothed,
                Color::WHITE,
            );
        }
    }

    ui.space(6.0);

    // Borderless semibold title directly below cover art
    let title_style = TextStyle::new(title_sz)
        .weight(Weight::Semibold)
        .truncate(art_dim);
    let title_layout = ui.layout_text(&item.title, &title_style);
    let title_resp =
        ui.allocate_response(vec2(art_dim, title_layout.size.y.max(18.0)), Sense::Click);
    let title_color = if title_resp.hovered || art_resp.hovered || is_active {
        if title_resp.hovered || art_resp.hovered {
            ui.ctx.cursor = Cursor::Pointer;
        }
        ui.ctx.theme.accent
    } else {
        ui.surface.text_color()
    };
    ui.painter()
        .text(title_resp.rect.min, &title_layout, title_color);
    show_full_text_tooltip(ui, &title_resp, &item.title);

    // Right-click opens Liquid Glass context menu anywhere on the cover card
    if ui.ctx.input.secondary_clicked
        && let Some(pos) = ui.ctx.input.pointer
        && (art_resp.rect.contains(pos) || title_resp.rect.contains(pos))
    {
        app.open_context_menu(item.clone(), pos, None);
    }

    if art_resp.clicked() || title_resp.clicked() {
        app.activate_item(item);
    }

    if !item.subtitle.is_empty() {
        let sub_style = TextStyle::new(sub_sz).truncate(art_dim);
        let sub_layout = ui.layout_text(&item.subtitle, &sub_style);
        let sub_rect = ui.allocate(vec2(art_dim, sub_layout.size.y.max(16.0)));
        let sub_color = if ui.ctx.theme.dark {
            Color::rgba(1.0, 1.0, 1.0, 0.72)
        } else {
            Color::rgba(0.0, 0.0, 0.0, 0.68)
        };
        ui.painter().text(sub_rect.min, &sub_layout, sub_color);
        if ui.ctx.input.pointer.is_some_and(|p| sub_rect.contains(p)) {
            tooltip(ui.ctx, title_resp.id.with("sub"), sub_rect, &item.subtitle);
        }
    }
}

/// Renders a shelf's song list as a responsive 1–3 column Liquid Glass track tile grid,
/// eliminating wasted horizontal space while giving artwork, artists, and albums room to breathe.
fn show_item_list(app: &mut GlassTubeApp, ui: &mut Ui, items: &[MediaItem]) {
    let avail = ui.available_width();
    let cols = if avail >= 980.0 {
        3
    } else if avail >= 620.0 {
        2
    } else {
        1
    };
    let row_gap = match app.config.list_density {
        ListDensity::Comfortable => 10.0,
        ListDensity::Compact => 6.0,
    };

    let mut chunk_start = 0;
    while chunk_start < items.len() {
        let end = (chunk_start + cols).min(items.len());
        let slice = &items[chunk_start..end];
        ui.grid(cols, 12.0, |ui, col| {
            if let Some(item) = slice.get(col) {
                show_track_tile(app, ui, item, None, true);
            }
        });
        if end < items.len() {
            ui.space(row_gap);
        }
        chunk_start = end;
    }
}

/// Renders a single track/media row (used in Album/Playlist detail pages, Local Hi-Res, Offline Cache)
/// using the unified borderless Liquid Glass track tile design with optional track number & duration.
pub fn show_media_row(
    app: &mut GlassTubeApp,
    ui: &mut Ui,
    item: &MediaItem,
    track_number: Option<usize>,
) {
    show_track_tile(app, ui, item, track_number, false);
}

/// Unified borderless Liquid Glass track tile / row renderer:
/// - Translucent frosted glass backing with subtle specular border & hover/active glow (no heavy black slab)
/// - Larger artwork (`56px` Comfortable / `44px` Compact) with hover Play overlay
/// - Crisp borderless semibold title (`15px`), high-contrast clickable Artist link (`13.5px`),
///   and clickable Album / metadata line (`12px`, Comfortable)
/// - Compact right-aligned `+` (Play Next) and `♥` (Like) glass buttons
fn show_track_tile(
    app: &mut GlassTubeApp,
    ui: &mut Ui,
    item: &MediaItem,
    track_number: Option<usize>,
    is_grid_tile: bool,
) {
    let is_active = app
        .active_track
        .as_ref()
        .is_some_and(|t| t.video_id.is_some() && t.video_id == item.video_id);
    let compact = app.config.list_density == ListDensity::Compact;
    let scale = ui.ctx.theme.body_size / 14.0;

    let tile_h = if compact {
        (62.0 * scale).round()
    } else if is_grid_tile {
        (82.0 * scale).round()
    } else {
        (74.0 * scale).round()
    };
    let art_dim = if compact {
        (44.0 * scale).round()
    } else if is_grid_tile {
        (56.0 * scale).round()
    } else {
        (50.0 * scale).round()
    };
    let pad_x = 12.0;
    let tile_w = ui.available_width().max(180.0);

    let tile_resp = ui.allocate_response(vec2(tile_w, tile_h), Sense::Click);
    let r = tile_resp.rect;

    let has_download_btn = item.kind.is_playable()
        && item
            .video_id
            .as_deref()
            .is_some_and(|vid| !vid.starts_with("local:"));
    let has_queue_btn = item.kind.is_playable() && item.video_id.is_some();
    let has_like_btn = item.video_id.is_some() && app.is_signed_in();
    let btn_count =
        usize::from(has_download_btn) + usize::from(has_queue_btn) + usize::from(has_like_btn);
    let btn_size = (ui.ctx.theme.control_height * 0.80).round();
    let actions_w = if btn_count == 0 {
        0.0
    } else {
        btn_size * btn_count as f32 + (btn_count.saturating_sub(1) as f32) * 8.0 + 4.0
    };
    let actions_rect = rect(
        (r.max.x - pad_x - actions_w).max(r.min.x),
        r.center().y - btn_size * 0.5,
        actions_w,
        btn_size,
    );

    let pointer = ui.ctx.input.pointer;
    let ptr_in_tile = pointer.is_some_and(|p| r.contains(p));
    let ptr_in_actions = actions_w > 0.0 && pointer.is_some_and(|p| actions_rect.contains(p));
    let tile_hovered = (tile_resp.hovered || ptr_in_tile) && !ptr_in_actions;

    // Translucent Liquid Glass surface (lets dynamic album backdrop glow softly through!)
    let dark = ui.ctx.theme.dark;
    let accent = ui.ctx.theme.accent;
    let corner = Corner::Radius(15.0);
    let (bg, border, border_w) = if is_active {
        (
            accent.alpha(if dark { 0.20 } else { 0.16 }),
            accent.alpha(0.72),
            1.4,
        )
    } else if tile_hovered {
        (
            if dark {
                Color::rgba(1.0, 1.0, 1.0, 0.125)
            } else {
                Color::rgba(1.0, 1.0, 1.0, 0.72)
            },
            accent.alpha(0.38),
            1.1,
        )
    } else if is_grid_tile {
        (
            if dark {
                Color::rgba(1.0, 1.0, 1.0, 0.062)
            } else {
                Color::rgba(1.0, 1.0, 1.0, 0.46)
            },
            if dark {
                Color::rgba(1.0, 1.0, 1.0, 0.105)
            } else {
                Color::rgba(0.0, 0.0, 0.0, 0.08)
            },
            1.0,
        )
    } else {
        (
            if dark {
                Color::rgba(1.0, 1.0, 1.0, 0.032)
            } else {
                Color::rgba(1.0, 1.0, 1.0, 0.30)
            },
            if dark {
                Color::rgba(1.0, 1.0, 1.0, 0.065)
            } else {
                Color::rgba(0.0, 0.0, 0.0, 0.06)
            },
            0.8,
        )
    };

    {
        let mut p = ui.painter();
        p.fill(r, corner, bg);
        p.stroke(r, corner, border_w, border);
    }

    // Optional track number on Album / Playlist detail lists
    let mut left_x = r.min.x + pad_x;
    if let Some(num) = track_number {
        let num_str = format!("{num:>2}");
        let num_style = TextStyle::new(13.0 * scale).weight(Weight::Medium);
        let num_layout = ui.layout_text(&num_str, &num_style);
        let num_y = r.center().y - num_layout.size.y * 0.5;
        let num_col = if is_active {
            accent
        } else {
            ui.surface.secondary_color()
        };
        ui.painter().text(vec2(left_x, num_y), &num_layout, num_col);
        left_x += 26.0 * scale;
    }

    // Artwork square directly inside tile
    let art_rect = rect(left_x, r.center().y - art_dim * 0.5, art_dim, art_dim);
    let art_radius = (art_dim * 0.20).clamp(8.0, 12.0);
    if let Some(url) = item.thumbnail_url.as_deref() {
        app.artwork.ensure_requested(&app.cmd_tx, url, false);
        if let Some(img_id) = app.artwork.get_image(url) {
            ui.painter().image(
                art_rect,
                art_radius,
                img_id,
                rect(0.0, 0.0, 1.0, 1.0),
                Color::WHITE,
            );
        } else {
            paint_art_placeholder(ui, art_rect, art_radius);
        }
    } else {
        paint_art_placeholder(ui, art_rect, art_radius);
    }

    // Subtle circular Play or live animated 3-bar EQ indicator over cover art on hover / active playback
    let is_playing = app.playback.status == PlaybackStatus::Playing;
    if tile_hovered || is_active {
        let badge_dim = (art_dim * 0.56).clamp(24.0, 32.0);
        let badge_r = Rect::from_center_size(art_rect.center(), vec2(badge_dim, badge_dim));
        {
            let mut p = ui.painter();
            p.fill(art_rect, art_radius, Color::black(0.30));
            p.fill(
                badge_r,
                Corner::Capsule,
                if is_active {
                    accent.alpha(0.90)
                } else {
                    Color::black(0.62)
                },
            );
            if !is_active {
                p.icon(badge_r.center(), badge_dim * 0.50, Icon::Play, Color::WHITE);
            }
        }
        if is_active {
            paint_live_eq_bars(
                ui,
                badge_r.shrink(badge_dim * 0.26),
                is_playing,
                app.viz_phase,
                &app.viz_smoothed,
                Color::WHITE,
            );
        }
    }

    // Optional right-aligned duration text (shown on detail/list rows when room permits)
    let show_dur = !is_grid_tile && item.duration_text.is_some() && tile_w >= 420.0;
    let dur_reserve = if show_dur { 48.0 * scale } else { 0.0 };
    if show_dur && let Some(dur) = item.duration_text.as_deref() {
        let dur_style = TextStyle::new(13.0 * scale);
        let dur_layout = ui.layout_text(dur, &dur_style);
        let dur_x = (actions_rect.min.x - dur_layout.size.x - 12.0).max(art_rect.max.x + 80.0);
        let dur_y = r.center().y - dur_layout.size.y * 0.5;
        let dur_col = ui.surface.secondary_color();
        ui.painter().text(vec2(dur_x, dur_y), &dur_layout, dur_col);
    }

    // Text column bounds (pixel-accurate truncation; never collides with actions!)
    let text_x = art_rect.max.x + 12.0;
    let text_max_x =
        (r.max.x - pad_x - actions_w - dur_reserve - if actions_w > 0.0 { 10.0 } else { 0.0 })
            .max(text_x + 64.0);
    let text_w = (text_max_x - text_x).max(64.0);

    // Line 1: Crisp borderless song title
    let mut display_title = item.title.clone();
    if item.is_explicit {
        display_title.push_str("  [E]");
    }
    let title_sz = if compact { 14.0 * scale } else { 15.0 * scale };
    let title_style = TextStyle::new(title_sz)
        .weight(Weight::Semibold)
        .truncate(text_w);
    let title_layout = ui.layout_text(&display_title, &title_style);

    // Line 2 & 3: Larger high-contrast clickable Artist + Album/Meta line
    let (artist, meta) = item.split_artist_and_meta();
    let artist_sz = if compact { 12.6 * scale } else { 13.6 * scale };
    let artist_style = TextStyle::new(artist_sz)
        .weight(Weight::Medium)
        .truncate(text_w);
    let artist_layout = ui.layout_text(&artist, &artist_style);

    let show_meta_line = !compact && !meta.is_empty();
    let meta_sz = 12.0 * scale;
    let meta_style = TextStyle::new(meta_sz).truncate(text_w);
    let meta_layout = show_meta_line.then(|| ui.layout_text(&meta, &meta_style));

    // Vertically center the 2- or 3-line text stack cleanly inside the tile
    let line_gap = if compact { 2.0 } else { 2.5 };
    let total_text_h = title_layout.size.y
        + line_gap
        + artist_layout.size.y
        + meta_layout.as_ref().map_or(0.0, |ml| line_gap + ml.size.y);
    let start_y = r.center().y - total_text_h * 0.5;

    let title_pos = vec2(text_x, start_y);
    let title_rect = Rect::from_min_size(title_pos, title_layout.size);

    let artist_pos = vec2(text_x, title_rect.max.y + line_gap);
    let artist_rect = Rect::from_min_size(artist_pos, artist_layout.size);

    let meta_rect = meta_layout.as_ref().map(|ml| {
        let pos = vec2(text_x, artist_rect.max.y + line_gap);
        Rect::from_min_size(pos, ml.size)
    });

    let artist_clickable =
        item.kind.is_playable() && !artist.is_empty() && artist != item.kind.label();
    let artist_hovered =
        artist_clickable && !ptr_in_actions && pointer.is_some_and(|p| artist_rect.contains(p));
    let album_clickable = item.album_browse_id.is_some() && meta_rect.is_some();
    let album_hovered = album_clickable
        && !ptr_in_actions
        && meta_rect.is_some_and(|mr| pointer.is_some_and(|p| mr.contains(p)));

    let title_color = if is_active {
        accent
    } else {
        ui.surface.text_color()
    };
    let artist_color = if artist_hovered {
        accent
    } else if dark {
        Color::rgba(1.0, 1.0, 1.0, 0.82)
    } else {
        Color::rgba(0.0, 0.0, 0.0, 0.78)
    };
    let meta_color = if album_hovered {
        accent
    } else if dark {
        Color::rgba(1.0, 1.0, 1.0, 0.56)
    } else {
        Color::rgba(0.0, 0.0, 0.0, 0.55)
    };

    {
        let mut p = ui.painter();
        p.text(title_pos, &title_layout, title_color);
        p.text(artist_pos, &artist_layout, artist_color);
        if artist_hovered {
            p.line(
                vec2(artist_rect.min.x, artist_rect.max.y),
                vec2(artist_rect.max.x, artist_rect.max.y),
                1.0,
                accent.alpha(0.85),
            );
        }
        if let (Some(ml), Some(mr)) = (meta_layout.as_ref(), meta_rect) {
            p.text(mr.min, ml, meta_color);
            if album_hovered {
                p.line(
                    vec2(mr.min.x, mr.max.y),
                    vec2(mr.max.x, mr.max.y),
                    1.0,
                    accent.alpha(0.85),
                );
            }
        }
    }

    // Hover cursor & rich contextual tooltips
    if tile_hovered {
        ui.ctx.cursor = Cursor::Pointer;
        if artist_hovered {
            tooltip(
                ui.ctx,
                tile_resp.id.with("artist"),
                artist_rect,
                &format!("Go to artist: {artist}"),
            );
        } else if album_hovered && let Some(mr) = meta_rect {
            tooltip(
                ui.ctx,
                tile_resp.id.with("album"),
                mr,
                &format!("Go to album: {meta}"),
            );
        } else if pointer.is_some_and(|p| title_rect.contains(p)) {
            tooltip(ui.ctx, tile_resp.id.with("title"), title_rect, &item.title);
        } else if let Some(mr) = meta_rect
            && pointer.is_some_and(|p| mr.contains(p))
        {
            tooltip(ui.ctx, tile_resp.id.with("meta"), mr, &meta);
        }
    }

    // Compact right-hand action buttons (`↓` Download, `+` Play Next, `♥` Like)
    if actions_w > 0.0 {
        ui.row_in_rect(tile_resp.id.with("acts"), actions_rect, |ui| {
            if has_download_btn && let Some(vid) = &item.video_id {
                let is_downloaded = app
                    .offline_entries
                    .iter()
                    .any(|e| e.video_id == *vid && e.pinned);
                let dl_btn = if is_downloaded {
                    Button::icon_only(Icon::Check).small().prominent()
                } else {
                    Button::icon_only(Icon::Download).small().clear()
                };
                let d_r = ui.add(dl_btn);
                ui.ctx.access_label(
                    d_r.id,
                    if is_downloaded {
                        "Downloaded Offline"
                    } else {
                        "Download Offline"
                    },
                );
                show_full_text_tooltip(
                    ui,
                    &d_r,
                    if is_downloaded {
                        "Downloaded offline (click to view in Offline Cache)"
                    } else {
                        "Download for offline playback"
                    },
                );
                if d_r.clicked() {
                    if is_downloaded {
                        app.navigate_to(gt_core::NavSection::Library);
                        app.library_section = crate::LibrarySection::OfflineCache;
                        app.send_command(AppCommand::LoadOfflineCache);
                    } else {
                        let mut dl_item = item.clone();
                        if track_number.is_some()
                            && let Some(detail) = app.detail_stack.last()
                            && detail.header.kind == MediaKind::Album
                        {
                            let alb = detail.header.title.trim();
                            if !alb.is_empty()
                                && !dl_item
                                    .subtitle
                                    .to_ascii_lowercase()
                                    .contains(&alb.to_ascii_lowercase())
                            {
                                if dl_item.subtitle.trim().is_empty() {
                                    dl_item.subtitle = alb.to_string();
                                } else {
                                    dl_item.subtitle = format!("{} · {alb}", dl_item.subtitle);
                                }
                            }
                        }
                        ui.ctx.toast(
                            Some(Icon::Download),
                            format!("Downloading \"{}\"…", dl_item.title),
                        );
                        app.send_command(AppCommand::CacheTrackOffline(dl_item));
                    }
                }
            }
            if has_queue_btn {
                let q_r = ui.add(Button::icon_only(Icon::Plus).small().clear());
                ui.ctx.access_label(q_r.id, "Play Next");
                show_full_text_tooltip(ui, &q_r, "Play Next");
                if q_r.clicked() {
                    app.send_command(AppCommand::QueueAddNext(item.clone()));
                }
            }
            if has_like_btn && let Some(vid) = &item.video_id {
                let liked = item.like_rating == LikeRating::Like;
                let heart_btn = if liked {
                    Button::icon_only(Icon::Heart).small().prominent()
                } else {
                    Button::icon_only(Icon::Heart).small().clear()
                };
                let h_r = ui.add(heart_btn);
                ui.ctx
                    .access_label(h_r.id, if liked { "Unlike Track" } else { "Like Track" });
                show_full_text_tooltip(ui, &h_r, if liked { "Remove Like" } else { "Like" });
                if h_r.clicked() {
                    let next = if liked {
                        LikeRating::Indifferent
                    } else {
                        LikeRating::Like
                    };
                    app.send_command(AppCommand::RateTrack {
                        video_id: vid.clone(),
                        rating: next,
                    });
                }
            }
        });
    }

    // Right-click opens Liquid Glass context menu anywhere on the track tile
    if ui.ctx.input.secondary_clicked
        && let Some(pos) = pointer
        && r.contains(pos)
    {
        app.open_context_menu(item.clone(), pos, None);
    }

    // Route clicks: Artist link -> Album link -> Play / Activate Track
    if tile_resp.clicked() && !ptr_in_actions {
        if artist_hovered {
            app.open_artist_link(item.artist_browse_id.clone(), &artist);
        } else if album_hovered && let Some(album_bid) = item.album_browse_id.clone() {
            app.open_detail(album_bid, None);
        } else {
            app.activate_item(item);
        }
    }
}

/// Paints a crisp animated 3-bar equalizer indicator driven by real-time audio spectrum bands
/// and phase motion when playing (settling cleanly to low calm bars when paused).
pub fn paint_live_eq_bars(
    ui: &mut Ui,
    bounds: Rect,
    is_playing: bool,
    phase: f32,
    bands: &[f32; 32],
    color: Color,
) {
    let w = bounds.width().max(9.0);
    let h = bounds.height().max(8.0);
    let gap = (w * 0.16).clamp(1.5, 3.0);
    let bar_w = ((w - gap * 2.0) / 3.0).max(2.0);

    let levels = if is_playing {
        let bass = (bands[1] + bands[2] + bands[3]) / 3.0;
        let mid = (bands[8] + bands[10] + bands[12]) / 3.0;
        let high = (bands[18] + bands[21] + bands[24]) / 3.0;
        [
            (0.24 + bass * 0.72 + (phase * 3.1).sin().abs() * 0.32).clamp(0.20, 1.0),
            (0.28 + mid * 0.76 + (phase * 4.3 + 1.4).sin().abs() * 0.36).clamp(0.24, 1.0),
            (0.22 + high * 0.78 + (phase * 3.7 + 2.7).sin().abs() * 0.30).clamp(0.18, 1.0),
        ]
    } else {
        [0.26, 0.42, 0.30]
    };

    let mut p = ui.painter();
    for (i, lvl) in levels.iter().enumerate() {
        let bh = (h * lvl).max(2.5);
        let x = bounds.min.x + i as f32 * (bar_w + gap);
        let bar_rect = rect(x, bounds.max.y - bh, bar_w, bh);
        p.fill(bar_rect, Corner::Capsule, color);
    }
}

fn paint_art_placeholder(ui: &mut Ui, rect: Rect, radius: f32) {
    let fill = ui.surface.strong_fill_color();
    let icon_color = ui.surface.secondary_color();
    let accent = ui.ctx.theme.accent.alpha(0.28);
    let mut p = ui.painter();
    p.gradient(rect, radius, accent, fill, vec2(0.2, 1.0));
    p.icon(
        rect.center(),
        (rect.width().min(rect.height()) * 0.38).clamp(14.0, 28.0),
        Icon::Music,
        icon_color,
    );
}

/// Shows a Liquid Glass hover tooltip with the full unabridged text when hovering over `resp`.
pub fn show_full_text_tooltip(ui: &mut Ui, resp: &Response, full_text: &str) {
    if full_text.is_empty() {
        return;
    }
    let hovered = resp.hovered || ui.ctx.input.pointer.is_some_and(|p| resp.rect.contains(p));
    if hovered {
        tooltip(ui.ctx, resp.id, resp.rect, full_text);
    }
}

pub fn truncate_str(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}
