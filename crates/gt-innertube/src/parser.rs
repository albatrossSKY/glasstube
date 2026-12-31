use gt_core::{
    DetailHeader, DetailPage, FeedPage, LikeRating, MediaItem, MediaKind, MoodChip, SearchFilter,
    SearchPage, Shelf, ShelfLayout,
};
use serde_json::Value;

/// Parses a Home, Explore, or Library browse/continuation response into a typed `FeedPage`.
pub fn parse_feed_page(root: &Value) -> FeedPage {
    let chips = parse_mood_chips(root);
    let mut shelves = collect_shelves(root);
    for shelf in &mut shelves {
        for item in &mut shelf.items {
            apply_fallback_thumbnail(item);
        }
    }
    // Prioritize official YouTube Music shelves ahead of YouTube music-video shelves.
    shelves.sort_by_key(|s| usize::from(is_video_shelf_title(&s.title)));
    let continuation = extract_continuation(root);
    FeedPage {
        chips,
        shelves,
        continuation,
    }
}

/// Parses a Search response into a `SearchPage`.
pub fn parse_search_page(query: &str, filter: SearchFilter, root: &Value) -> SearchPage {
    let mut shelves = Vec::new();

    // Top result card (`musicCardShelfRenderer`) if present in "All" search.
    let mut card_shelves = Vec::new();
    collect_nodes_by_key(root, "musicCardShelfRenderer", &mut card_shelves);
    for card in card_shelves {
        if let Some(item) = parse_card_shelf_top_result(card) {
            let mut items = vec![item];
            if let Some(contents) = card.get("contents").and_then(Value::as_array) {
                for entry in contents {
                    if let Some(list_item) = entry.get("musicResponsiveListItemRenderer")
                        && let Some(parsed) = parse_responsive_list_item(list_item)
                    {
                        items.push(parsed);
                    }
                }
            }
            // If Top Result includes official songs alongside a music video, prefer the official song first.
            if filter != SearchFilter::Videos && items.iter().any(|i| i.kind == MediaKind::Song) {
                items.sort_by_key(|i| usize::from(i.kind == MediaKind::Video));
            }
            let title =
                extract_text(card.pointer("/header/musicCardShelfHeaderBasicRenderer/title"))
                    .unwrap_or_else(|| "Top Result".into());
            shelves.push(Shelf {
                title,
                strapline: None,
                layout: ShelfLayout::List,
                items,
                more_browse_id: None,
                more_browse_params: None,
            });
        }
    }

    shelves.extend(collect_shelves(root));

    // Unless the user explicitly filtered to Videos, always prioritize official YouTube Music
    // (Songs, Albums, Artists, Playlists) over YouTube Music Videos (kept strictly as fallback at bottom).
    if filter != SearchFilter::Videos {
        let has_official_music = shelves.iter().any(|s| {
            !is_video_shelf_title(&s.title) && s.items.iter().any(|i| i.kind != MediaKind::Video)
        });
        if has_official_music {
            for shelf in &mut shelves {
                if !is_video_shelf_title(&shelf.title) {
                    shelf
                        .items
                        .sort_by_key(|i| usize::from(i.kind == MediaKind::Video));
                }
            }
            shelves.sort_by_key(search_shelf_priority);
        }
    }

    for shelf in &mut shelves {
        for item in &mut shelf.items {
            apply_fallback_thumbnail(item);
        }
    }

    let continuation = extract_continuation(root);

    SearchPage {
        query: query.to_string(),
        filter,
        shelves,
        continuation,
    }
}

fn is_video_shelf_title(title: &str) -> bool {
    let lower = title.to_ascii_lowercase();
    lower == "videos"
        || lower.contains("music video")
        || lower.contains("recommended video")
        || lower.ends_with(" videos")
}

fn search_shelf_priority(shelf: &Shelf) -> u8 {
    let lower = shelf.title.to_ascii_lowercase();
    if is_video_shelf_title(&shelf.title) {
        return 9;
    }
    if lower.contains("top result") {
        // If Top Result is purely a YouTube video, demote it below official Songs/Albums!
        if shelf
            .items
            .first()
            .is_some_and(|i| i.kind == MediaKind::Video)
        {
            return 8;
        }
        return 0;
    }
    if lower == "songs" || lower.contains("song") {
        return 1;
    }
    if lower.contains("album") || lower.contains("single") || lower.contains("ep") {
        return 2;
    }
    if lower.contains("artist") {
        return 3;
    }
    if lower.contains("playlist") {
        return 4;
    }
    5
}

/// Parses Album, Playlist, Artist, or Podcast detail responses into a `DetailPage`.
pub fn parse_detail_page(browse_id: &str, root: &Value) -> DetailPage {
    let header = parse_detail_header(browse_id, root);
    let mut shelves = collect_shelves(root);
    let continuation = extract_continuation(root);

    // Pull out the primary track list (album/playlist tracks) when present.
    let mut tracks = Vec::new();
    if let Some(first_list_idx) = shelves
        .iter()
        .position(|s| s.layout == ShelfLayout::List && !s.items.is_empty())
        && (header.kind == MediaKind::Album
            || header.kind == MediaKind::Playlist
            || header.kind == MediaKind::Podcast)
    {
        let shelf = shelves.remove(first_list_idx);
        tracks = shelf.items;
    }

    // Album tracks in YouTube Music omit per-row `thumbnail` (and sometimes artist name)
    // because they share the album's cover art & header artist. Propagate them so every
    // track row, Player Bar, Queue Drawer, and Now Playing screen gets crisp album artwork!
    let album_artist = (header.kind == MediaKind::Album)
        .then(|| extract_header_artist(&header.subtitle))
        .flatten();
    for track in &mut tracks {
        if track.thumbnail_url.is_none() && header.thumbnail_url.is_some() {
            track.thumbnail_url = header.thumbnail_url.clone();
        }
        if header.kind == MediaKind::Album && track.album_browse_id.is_none() {
            track.album_browse_id = Some(browse_id.to_string());
        }
        if track.artist_browse_id.is_none() && header.channel_id.is_some() {
            track.artist_browse_id = header.channel_id.clone();
        }
        apply_fallback_thumbnail(track);

        if let Some(artist) = album_artist.as_deref() {
            let trimmed = track.subtitle.trim();
            if trimmed.is_empty() {
                track.subtitle = artist.to_string();
            } else if looks_like_play_count_only(trimmed)
                && !trimmed
                    .to_ascii_lowercase()
                    .contains(&artist.to_ascii_lowercase())
            {
                track.subtitle = format!("{artist} • {trimmed}");
            }
        }
    }

    for shelf in &mut shelves {
        for item in &mut shelf.items {
            if item.thumbnail_url.is_none()
                && header.kind == MediaKind::Album
                && item.kind.is_playable()
                && header.thumbnail_url.is_some()
            {
                item.thumbnail_url = header.thumbnail_url.clone();
            }
            apply_fallback_thumbnail(item);
        }
    }

    DetailPage {
        browse_id: browse_id.to_string(),
        header,
        tracks,
        shelves,
        continuation,
    }
}

fn apply_fallback_thumbnail(item: &mut MediaItem) {
    if item.thumbnail_url.is_none()
        && let Some(vid) = item.video_id.as_deref()
        && !vid.is_empty()
        && !vid.starts_with("local:")
    {
        item.thumbnail_url = Some(format!("https://i.ytimg.com/vi/{vid}/hqdefault.jpg"));
    }
}

fn extract_header_artist(subtitle: &str) -> Option<String> {
    for part in subtitle.split(['•', '·']) {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        let lower = p.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "album" | "single" | "ep" | "playlist" | "podcast" | "compilation"
        ) || (p.len() == 4 && p.chars().all(|c| c.is_ascii_digit()))
        {
            continue;
        }
        return Some(p.to_string());
    }
    None
}

fn looks_like_play_count_only(subtitle: &str) -> bool {
    let lower = subtitle.to_ascii_lowercase();
    (lower.contains("play") || lower.contains("view"))
        && !subtitle.contains('•')
        && !subtitle.contains('·')
}

/// Parses autocomplete search suggestions from `/youtubei/v1/music/get_search_suggestions`.
pub fn parse_search_suggestions(root: &Value) -> Vec<String> {
    let mut nodes = Vec::new();
    collect_nodes_by_key(root, "searchSuggestionRenderer", &mut nodes);
    let mut out = Vec::new();
    for node in nodes {
        let query = node
            .pointer("/navigationEndpoint/searchEndpoint/query")
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .or_else(|| extract_text(node.get("suggestion")));
        if let Some(q) = query
            && !q.trim().is_empty()
            && !out.contains(&q)
        {
            out.push(q);
        }
    }
    out
}

fn parse_mood_chips(root: &Value) -> Vec<MoodChip> {
    let mut chip_nodes = Vec::new();
    collect_nodes_by_key(root, "chipCloudChipRenderer", &mut chip_nodes);
    let mut chips = Vec::new();
    for chip in chip_nodes {
        let Some(label) = extract_text(chip.get("text")) else {
            continue;
        };
        let browse_ep = chip.pointer("/navigationEndpoint/browseEndpoint");
        let browse_id = browse_ep
            .and_then(|ep| ep.get("browseId"))
            .and_then(Value::as_str)
            .unwrap_or("FEmusic_home")
            .to_string();
        let params = browse_ep
            .and_then(|ep| ep.get("params"))
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let is_selected = chip
            .get("isSelected")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        chips.push(MoodChip {
            label,
            browse_id,
            params,
            is_selected,
        });
    }
    chips
}

fn collect_shelves(root: &Value) -> Vec<Shelf> {
    let mut shelves = Vec::new();
    collect_shelves_recursive(root, &mut shelves);
    shelves
}

fn collect_shelves_recursive(node: &Value, out: &mut Vec<Shelf>) {
    match node {
        Value::Object(map) => {
            if let Some(carousel) = map.get("musicCarouselShelfRenderer") {
                if let Some(shelf) = parse_carousel_shelf(carousel) {
                    out.push(shelf);
                }
                return;
            }
            if let Some(music_shelf) = map.get("musicShelfRenderer") {
                if let Some(shelf) = parse_music_shelf(music_shelf) {
                    out.push(shelf);
                }
                return;
            }
            if let Some(playlist_shelf) = map.get("musicPlaylistShelfRenderer") {
                if let Some(shelf) = parse_playlist_shelf(playlist_shelf) {
                    out.push(shelf);
                }
                return;
            }
            if let Some(grid) = map.get("gridRenderer") {
                if let Some(shelf) = parse_grid_shelf(grid) {
                    out.push(shelf);
                }
                return;
            }
            for child in map.values() {
                collect_shelves_recursive(child, out);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                collect_shelves_recursive(child, out);
            }
        }
        _ => {}
    }
}

fn parse_carousel_shelf(node: &Value) -> Option<Shelf> {
    let header = node.pointer("/header/musicCarouselShelfBasicHeaderRenderer");
    let title =
        extract_text(header.and_then(|h| h.get("title"))).unwrap_or_else(|| "Recommended".into());
    let strapline = extract_text(header.and_then(|h| h.get("strapline")));
    let more_ep = header.and_then(|h| {
        h.pointer("/moreContentButton/buttonRenderer/navigationEndpoint/browseEndpoint")
    });
    let more_browse_id = more_ep
        .and_then(|ep| ep.get("browseId"))
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let more_browse_params = more_ep
        .and_then(|ep| ep.get("params"))
        .and_then(Value::as_str)
        .map(ToString::to_string);

    let contents = node.get("contents").and_then(Value::as_array)?;
    let mut items = Vec::new();
    let mut list_count = 0usize;
    let mut card_count = 0usize;

    for entry in contents {
        if let Some(two_row) = entry.get("musicTwoRowItemRenderer") {
            if let Some(item) = parse_two_row_item(two_row) {
                items.push(item);
                card_count += 1;
            }
        } else if let Some(list_item) = entry.get("musicResponsiveListItemRenderer") {
            if let Some(item) = parse_responsive_list_item(list_item) {
                items.push(item);
                list_count += 1;
            }
        } else if let Some(nav_btn) = entry.get("musicNavigationButtonRenderer")
            && let Some(item) = parse_mood_button(nav_btn)
        {
            items.push(item);
            card_count += 1;
        }
    }

    if items.is_empty() {
        return None;
    }

    let layout = if list_count > card_count {
        ShelfLayout::List
    } else {
        ShelfLayout::Carousel
    };

    Some(Shelf {
        title,
        strapline,
        layout,
        items,
        more_browse_id,
        more_browse_params,
    })
}

fn parse_music_shelf(node: &Value) -> Option<Shelf> {
    let title = extract_text(node.get("title")).unwrap_or_else(|| "Tracks".into());
    let contents = node.get("contents").and_then(Value::as_array)?;
    let mut items = Vec::new();
    for entry in contents {
        if let Some(list_item) = entry.get("musicResponsiveListItemRenderer")
            && let Some(item) = parse_responsive_list_item(list_item)
        {
            items.push(item);
        }
    }
    if items.is_empty() {
        return None;
    }
    let more_ep = node.pointer("/bottomEndpoint/browseEndpoint");
    Some(Shelf {
        title,
        strapline: None,
        layout: ShelfLayout::List,
        items,
        more_browse_id: more_ep
            .and_then(|e| e.get("browseId"))
            .and_then(Value::as_str)
            .map(ToString::to_string),
        more_browse_params: more_ep
            .and_then(|e| e.get("params"))
            .and_then(Value::as_str)
            .map(ToString::to_string),
    })
}

fn parse_playlist_shelf(node: &Value) -> Option<Shelf> {
    let contents = node.get("contents").and_then(Value::as_array)?;
    let mut items = Vec::new();
    for entry in contents {
        if let Some(list_item) = entry.get("musicResponsiveListItemRenderer")
            && let Some(item) = parse_responsive_list_item(list_item)
        {
            items.push(item);
        }
    }
    if items.is_empty() {
        return None;
    }
    Some(Shelf {
        title: "Playlist Tracks".into(),
        strapline: None,
        layout: ShelfLayout::List,
        items,
        more_browse_id: None,
        more_browse_params: None,
    })
}

fn parse_grid_shelf(node: &Value) -> Option<Shelf> {
    let title = extract_text(node.pointer("/header/gridHeaderRenderer/title"))
        .unwrap_or_else(|| "Collection".into());
    let raw_items = node.get("items").and_then(Value::as_array)?;
    let mut items = Vec::new();
    for entry in raw_items {
        if let Some(two_row) = entry.get("musicTwoRowItemRenderer") {
            if let Some(item) = parse_two_row_item(two_row) {
                items.push(item);
            }
        } else if let Some(nav_btn) = entry.get("musicNavigationButtonRenderer")
            && let Some(item) = parse_mood_button(nav_btn)
        {
            items.push(item);
        }
    }
    if items.is_empty() {
        return None;
    }
    Some(Shelf {
        title,
        strapline: None,
        layout: ShelfLayout::Grid,
        items,
        more_browse_id: None,
        more_browse_params: None,
    })
}

fn parse_mood_button(node: &Value) -> Option<MediaItem> {
    let title = extract_text(node.get("buttonText"))?;
    let browse_ep = node.pointer("/clickCommand/browseEndpoint")?;
    let browse_id = browse_ep
        .get("browseId")
        .and_then(Value::as_str)?
        .to_string();
    let browse_params = browse_ep
        .get("params")
        .and_then(Value::as_str)
        .map(ToString::to_string);

    Some(MediaItem {
        kind: MediaKind::MoodGenre,
        title,
        subtitle: "Mood & Genre".into(),
        browse_id: Some(browse_id),
        browse_params,
        ..Default::default()
    })
}

fn parse_two_row_item(node: &Value) -> Option<MediaItem> {
    let title = extract_text(node.get("title"))?;
    let subtitle = extract_text(node.get("subtitle")).unwrap_or_default();
    let thumbnail_url = extract_best_thumbnail(node.get("thumbnailRenderer"));
    let (artist_browse_id, album_browse_id) =
        extract_artist_and_album_browse_ids(node.get("subtitle"));

    let nav = node.get("navigationEndpoint");
    let browse_ep = nav.and_then(|n| n.get("browseEndpoint"));
    let watch_ep = nav.and_then(|n| n.get("watchEndpoint"));
    let watch_pl_ep = nav.and_then(|n| n.get("watchPlaylistEndpoint"));

    let browse_id = browse_ep
        .and_then(|e| e.get("browseId"))
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let browse_params = browse_ep
        .and_then(|e| e.get("params"))
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let video_id = watch_ep
        .and_then(|e| e.get("videoId"))
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let playlist_id = watch_pl_ep
        .and_then(|e| e.get("playlistId"))
        .and_then(Value::as_str)
        .or_else(|| {
            watch_ep
                .and_then(|e| e.get("playlistId"))
                .and_then(Value::as_str)
        })
        .or_else(|| browse_id.as_deref().and_then(|b| b.strip_prefix("VL")))
        .map(ToString::to_string);

    let page_type = browse_ep
        .and_then(|e| {
            e.pointer(
                "/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType",
            )
        })
        .and_then(Value::as_str);

    let video_type = extract_music_video_type(node);
    let kind = infer_media_kind(
        page_type,
        browse_id.as_deref(),
        video_id.as_deref(),
        video_type,
        &subtitle,
    );
    let is_explicit = has_explicit_badge(node);

    Some(MediaItem {
        kind,
        title,
        subtitle,
        video_id,
        browse_id,
        browse_params,
        playlist_id,
        set_video_id: None,
        thumbnail_url,
        duration_text: None,
        is_explicit,
        like_rating: LikeRating::Indifferent,
        library_add_token: None,
        library_remove_token: None,
        artist_browse_id,
        album_browse_id,
    })
}

fn parse_responsive_list_item(node: &Value) -> Option<MediaItem> {
    let flex_cols = node.get("flexColumns").and_then(Value::as_array)?;
    let title = flex_cols
        .first()
        .and_then(|c| c.pointer("/musicResponsiveListItemFlexColumnRenderer/text"))
        .and_then(|t| extract_text(Some(t)))?;

    let mut subtitle_parts = Vec::new();
    let mut artist_browse_id = None;
    let mut album_browse_id = None;
    for col in flex_cols.iter().skip(1) {
        let text_node = col.pointer("/musicResponsiveListItemFlexColumnRenderer/text");
        if let Some(txt) = extract_text(text_node) {
            subtitle_parts.push(txt);
        }
        let (a_id, al_id) = extract_artist_and_album_browse_ids(text_node);
        if artist_browse_id.is_none() {
            artist_browse_id = a_id;
        }
        if album_browse_id.is_none() {
            album_browse_id = al_id;
        }
    }
    let subtitle = subtitle_parts.join(" • ");

    let duration_text = node
        .get("fixedColumns")
        .and_then(Value::as_array)
        .and_then(|cols| cols.first())
        .and_then(|c| c.pointer("/musicResponsiveListItemFixedColumnRenderer/text"))
        .and_then(|t| extract_text(Some(t)));

    let thumbnail_url = extract_best_thumbnail(node.get("thumbnail"));

    // Extract videoId from playlistItemData, overlay play button, or first column run.
    let video_id = node
        .pointer("/playlistItemData/videoId")
        .and_then(Value::as_str)
        .or_else(|| {
            node.pointer(
                "/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId",
            )
            .and_then(Value::as_str)
        })
        .or_else(|| {
            flex_cols.first().and_then(|c| {
                c.pointer(
                    "/musicResponsiveListItemFlexColumnRenderer/text/runs/0/navigationEndpoint/watchEndpoint/videoId",
                )
                .and_then(Value::as_str)
            })
        })
        .map(ToString::to_string);

    let set_video_id = node
        .pointer("/playlistItemData/playlistSetVideoId")
        .and_then(Value::as_str)
        .map(ToString::to_string);

    let nav_browse = node.pointer("/navigationEndpoint/browseEndpoint");
    let browse_id = nav_browse
        .and_then(|e| e.get("browseId"))
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let browse_params = nav_browse
        .and_then(|e| e.get("params"))
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let page_type = nav_browse
        .and_then(|e| {
            e.pointer(
                "/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType",
            )
        })
        .and_then(Value::as_str);

    let playlist_id = node
        .pointer(
            "/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/playlistId",
        )
        .and_then(Value::as_str)
        .or_else(|| browse_id.as_deref().and_then(|b| b.strip_prefix("VL")))
        .map(ToString::to_string);

    let video_type = extract_music_video_type(node);
    let kind = infer_media_kind(
        page_type,
        browse_id.as_deref(),
        video_id.as_deref(),
        video_type,
        &subtitle,
    );
    let is_explicit = has_explicit_badge(node);
    let like_rating = parse_like_status(node);
    let (library_add_token, library_remove_token) = parse_library_feedback_tokens(node);

    Some(MediaItem {
        kind,
        title,
        subtitle,
        video_id,
        browse_id,
        browse_params,
        playlist_id,
        set_video_id,
        thumbnail_url,
        duration_text,
        is_explicit,
        like_rating,
        library_add_token,
        library_remove_token,
        artist_browse_id,
        album_browse_id,
    })
}

fn parse_card_shelf_top_result(node: &Value) -> Option<MediaItem> {
    let title = extract_text(node.get("title"))?;
    let subtitle = extract_text(node.get("subtitle")).unwrap_or_default();
    let thumbnail_url = extract_best_thumbnail(node.get("thumbnail"));
    let (artist_browse_id, album_browse_id) =
        extract_artist_and_album_browse_ids(node.get("subtitle"));
    let nav = node.pointer("/title/runs/0/navigationEndpoint");
    let browse_id = nav
        .and_then(|n| n.pointer("/browseEndpoint/browseId"))
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let video_id = nav
        .and_then(|n| n.pointer("/watchEndpoint/videoId"))
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let page_type = nav
        .and_then(|n| {
            n.pointer("/browseEndpoint/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType")
        })
        .and_then(Value::as_str);

    let video_type = extract_music_video_type(node);
    Some(MediaItem {
        kind: infer_media_kind(
            page_type,
            browse_id.as_deref(),
            video_id.as_deref(),
            video_type,
            &subtitle,
        ),
        title,
        subtitle,
        video_id,
        browse_id,
        thumbnail_url,
        is_explicit: has_explicit_badge(node),
        artist_browse_id,
        album_browse_id,
        ..Default::default()
    })
}

fn extract_artist_and_album_browse_ids(node: Option<&Value>) -> (Option<String>, Option<String>) {
    let Some(runs) = node.and_then(|n| n.get("runs")).and_then(Value::as_array) else {
        return (None, None);
    };
    let mut artist_id = None;
    let mut album_id = None;
    for run in runs {
        let Some(ep) = run.pointer("/navigationEndpoint/browseEndpoint") else {
            continue;
        };
        let Some(bid) = ep.get("browseId").and_then(Value::as_str) else {
            continue;
        };
        let page_type = ep
            .pointer(
                "/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType",
            )
            .and_then(Value::as_str);
        if artist_id.is_none()
            && (matches!(
                page_type,
                Some("MUSIC_PAGE_TYPE_ARTIST" | "MUSIC_PAGE_TYPE_USER_CHANNEL")
            ) || bid.starts_with("UC"))
        {
            artist_id = Some(bid.to_string());
        } else if album_id.is_none()
            && (page_type == Some("MUSIC_PAGE_TYPE_ALBUM") || bid.starts_with("MPREb_"))
        {
            album_id = Some(bid.to_string());
        }
    }
    (artist_id, album_id)
}

fn parse_detail_header(browse_id: &str, root: &Value) -> DetailHeader {
    let header_node = find_first_key(root, "musicResponsiveHeaderRenderer")
        .or_else(|| find_first_key(root, "musicDetailHeaderRenderer"))
        .or_else(|| find_first_key(root, "musicImmersiveHeaderRenderer"))
        .or_else(|| find_first_key(root, "musicVisualHeaderRenderer"))
        .or_else(|| find_first_key(root, "musicEditablePlaylistDetailHeaderRenderer"));

    let actual_header = header_node
        .and_then(|h| {
            h.pointer("/header/musicResponsiveHeaderRenderer")
                .or_else(|| h.pointer("/header/musicDetailHeaderRenderer"))
        })
        .or(header_node);

    let is_editable = find_first_key(root, "musicEditablePlaylistDetailHeaderRenderer").is_some();

    let title = actual_header
        .and_then(|h| extract_text(h.get("title")))
        .unwrap_or_else(|| "Details".into());
    let strapline_artist = actual_header.and_then(|h| extract_text(h.get("straplineTextOne")));
    let raw_subtitle = actual_header
        .and_then(|h| extract_text(h.get("subtitle")))
        .unwrap_or_default();
    let subtitle = match strapline_artist {
        Some(artist)
            if !raw_subtitle
                .to_ascii_lowercase()
                .contains(&artist.to_ascii_lowercase()) =>
        {
            if raw_subtitle.is_empty() {
                artist
            } else {
                format!("{artist} • {raw_subtitle}")
            }
        }
        _ => raw_subtitle,
    };
    let second_subtitle = actual_header.and_then(|h| extract_text(h.get("secondSubtitle")));
    let description = actual_header.and_then(|h| {
        extract_text(h.get("description")).or_else(|| {
            extract_text(h.pointer("/description/musicDescriptionShelfRenderer/description"))
        })
    });
    let thumbnail_url = actual_header.and_then(|h| {
        extract_best_thumbnail(h.get("thumbnail"))
            .or_else(|| extract_best_thumbnail(h.get("foregroundThumbnail")))
    });

    let sub_btn = find_first_key(root, "subscribeButtonRenderer");
    let channel_id = sub_btn
        .and_then(|b| b.get("channelId"))
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .or_else(|| browse_id.starts_with("UC").then(|| browse_id.to_string()));
    let is_subscribed = sub_btn
        .and_then(|b| b.get("subscribed"))
        .and_then(Value::as_bool);

    let play_playlist_id = browse_id
        .strip_prefix("VL")
        .map(ToString::to_string)
        .or_else(|| {
            find_first_key(root, "watchPlaylistEndpoint")
                .and_then(|ep| ep.get("playlistId"))
                .and_then(Value::as_str)
                .map(ToString::to_string)
        });

    let kind = if browse_id.starts_with("UC") {
        MediaKind::Artist
    } else if browse_id.starts_with("MPREb_") {
        MediaKind::Album
    } else if browse_id.starts_with("VL") || browse_id.starts_with("FEmusic_liked") || is_editable {
        MediaKind::Playlist
    } else if browse_id.starts_with("MPSPP") {
        MediaKind::Podcast
    } else {
        MediaKind::Playlist
    };

    DetailHeader {
        kind,
        title,
        subtitle,
        second_subtitle,
        description,
        thumbnail_url,
        play_playlist_id,
        channel_id,
        is_subscribed,
        is_editable_playlist: is_editable,
    }
}

fn extract_music_video_type(node: &Value) -> Option<&str> {
    find_first_key(node, "watchEndpointMusicConfig")
        .and_then(|c| c.get("musicVideoType"))
        .and_then(Value::as_str)
}

fn infer_media_kind(
    page_type: Option<&str>,
    browse_id: Option<&str>,
    video_id: Option<&str>,
    music_video_type: Option<&str>,
    subtitle: &str,
) -> MediaKind {
    if let Some(pt) = page_type {
        match pt {
            "MUSIC_PAGE_TYPE_ALBUM" => return MediaKind::Album,
            "MUSIC_PAGE_TYPE_ARTIST" | "MUSIC_PAGE_TYPE_USER_CHANNEL" => return MediaKind::Artist,
            "MUSIC_PAGE_TYPE_PLAYLIST" => return MediaKind::Playlist,
            "MUSIC_PAGE_TYPE_PODCAST_SHOW_DETAIL_PAGE" => return MediaKind::Podcast,
            _ => {}
        }
    }
    if let Some(bid) = browse_id {
        if bid.starts_with("MPREb_") {
            return MediaKind::Album;
        }
        if bid.starts_with("UC") {
            return MediaKind::Artist;
        }
        if bid.starts_with("VL") || bid.starts_with("FEmusic_liked") {
            return MediaKind::Playlist;
        }
        if bid.starts_with("MPSPP") {
            return MediaKind::Podcast;
        }
    }
    if video_id.is_some() {
        if let Some(mvt) = music_video_type {
            match mvt {
                "MUSIC_VIDEO_TYPE_ATV" => return MediaKind::Song,
                "MUSIC_VIDEO_TYPE_OMV" | "MUSIC_VIDEO_TYPE_UGC" => return MediaKind::Video,
                "MUSIC_VIDEO_TYPE_PODCAST_EPISODE" => return MediaKind::Podcast,
                _ => {}
            }
        }
        let lower = subtitle.to_ascii_lowercase();
        if lower.starts_with("video") || lower.contains(" views") {
            return MediaKind::Video;
        }
        return MediaKind::Song;
    }
    MediaKind::Playlist
}

fn parse_like_status(node: &Value) -> LikeRating {
    let status = find_first_key(node, "likeButtonRenderer")
        .and_then(|b| b.get("likeStatus"))
        .and_then(Value::as_str);
    match status {
        Some("LIKE") => LikeRating::Like,
        Some("DISLIKE") => LikeRating::Dislike,
        _ => LikeRating::Indifferent,
    }
}

fn parse_library_feedback_tokens(node: &Value) -> (Option<String>, Option<String>) {
    let mut toggles = Vec::new();
    collect_nodes_by_key(node, "toggleMenuServiceItemRenderer", &mut toggles);
    for t in toggles {
        let icon = t
            .pointer("/defaultIcon/iconType")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if icon == "LIBRARY_ADD" || icon == "LIBRARY_SAVED" {
            let default_tok = t
                .pointer("/defaultServiceEndpoint/feedbackEndpoint/feedbackToken")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            let toggled_tok = t
                .pointer("/toggledServiceEndpoint/feedbackEndpoint/feedbackToken")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            return if icon == "LIBRARY_ADD" {
                (default_tok, toggled_tok)
            } else {
                (toggled_tok, default_tok)
            };
        }
    }
    (None, None)
}

fn has_explicit_badge(node: &Value) -> bool {
    let mut badges = Vec::new();
    collect_nodes_by_key(node, "musicInlineBadgeRenderer", &mut badges);
    badges.iter().any(|b| {
        b.pointer("/icon/iconType")
            .and_then(Value::as_str)
            .is_some_and(|t| t == "MUSIC_EXPLICIT_BADGE")
    })
}

fn extract_continuation(root: &Value) -> Option<String> {
    find_first_key(root, "nextContinuationData")
        .and_then(|c| c.get("continuation"))
        .and_then(Value::as_str)
        .or_else(|| {
            find_first_key(root, "continuationCommand")
                .and_then(|c| c.get("token"))
                .and_then(Value::as_str)
        })
        .map(ToString::to_string)
}

fn extract_best_thumbnail(node: Option<&Value>) -> Option<String> {
    let node = node?;
    let thumbs = node
        .pointer("/musicThumbnailRenderer/thumbnail/thumbnails")
        .or_else(|| node.pointer("/croppedSquareThumbnailRenderer/thumbnail/thumbnails"))
        .or_else(|| node.pointer("/thumbnail/thumbnails"))
        .or_else(|| node.get("thumbnails"))
        .and_then(Value::as_array)?;
    thumbs
        .last()
        .and_then(|t| t.get("url"))
        .and_then(Value::as_str)
        .map(|url| {
            if url.starts_with("//") {
                format!("https:{url}")
            } else {
                url.to_string()
            }
        })
}

fn extract_text(node: Option<&Value>) -> Option<String> {
    let node = node?;
    if let Some(simple) = node.get("simpleText").and_then(Value::as_str) {
        let trimmed = simple.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    if let Some(runs) = node.get("runs").and_then(Value::as_array) {
        let text: String = runs
            .iter()
            .filter_map(|r| r.get("text").and_then(Value::as_str))
            .collect();
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}

fn find_first_key<'a>(value: &'a Value, target: &str) -> Option<&'a Value> {
    match value {
        Value::Object(map) => {
            if let Some(found) = map.get(target) {
                return Some(found);
            }
            for child in map.values() {
                if let Some(found) = find_first_key(child, target) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            for child in arr {
                if let Some(found) = find_first_key(child, target) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn collect_nodes_by_key<'a>(value: &'a Value, target: &str, out: &mut Vec<&'a Value>) {
    match value {
        Value::Object(map) => {
            if let Some(found) = map.get(target) {
                out.push(found);
            }
            for child in map.values() {
                collect_nodes_by_key(child, target, out);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                collect_nodes_by_key(child, target, out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn parses_home_feed_chips_shelves_and_continuation() {
        let fixture = json!({
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "header": {
                                        "chipCloudRenderer": {
                                            "chips": [{
                                                "chipCloudChipRenderer": {
                                                    "text": { "runs": [{ "text": "Focus" }] },
                                                    "isSelected": false,
                                                    "navigationEndpoint": {
                                                        "browseEndpoint": {
                                                            "browseId": "FEmusic_home",
                                                            "params": "ggMPOg1uX1JOQWZFeDByc2Jm"
                                                        }
                                                    }
                                                }
                                            }]
                                        }
                                    },
                                    "contents": [{
                                        "musicCarouselShelfRenderer": {
                                            "header": {
                                                "musicCarouselShelfBasicHeaderRenderer": {
                                                    "title": { "runs": [{ "text": "Quick picks" }] },
                                                    "strapline": { "runs": [{ "text": "START RADIO FROM A SONG" }] }
                                                }
                                            },
                                            "contents": [{
                                                "musicResponsiveListItemRenderer": {
                                                    "playlistItemData": { "videoId": "dQw4w9WgXcQ" },
                                                    "flexColumns": [
                                                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Midnight City" }] } } },
                                                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "M83" }] } } }
                                                    ],
                                                    "thumbnail": {
                                                        "musicThumbnailRenderer": {
                                                            "thumbnail": { "thumbnails": [{ "url": "https://lh3.googleusercontent.com/art=w544-h544" }] }
                                                        }
                                                    }
                                                }
                                            }]
                                        }
                                    }],
                                    "continuations": [{
                                        "nextContinuationData": { "continuation": "4qmFsgI_NEXT" }
                                    }]
                                }
                            }
                        }
                    }]
                }
            }
        });

        let feed = parse_feed_page(&fixture);
        assert_eq!(feed.chips.len(), 1);
        assert_eq!(feed.chips[0].label, "Focus");
        assert_eq!(feed.shelves.len(), 1);
        assert_eq!(feed.shelves[0].title, "Quick picks");
        assert_eq!(feed.shelves[0].layout, ShelfLayout::List);
        assert_eq!(
            feed.shelves[0].items[0].video_id.as_deref(),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(feed.continuation.as_deref(), Some("4qmFsgI_NEXT"));
    }

    #[test]
    fn parses_album_detail_header_and_tracks() {
        let fixture = json!({
            "contents": {
                "twoColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicResponsiveHeaderRenderer": {
                                            "title": { "runs": [{ "text": "Random Access Memories" }] },
                                            "subtitle": { "runs": [{ "text": "Album • 2013" }] },
                                            "secondSubtitle": { "runs": [{ "text": "13 songs • 74 minutes" }] },
                                            "thumbnail": {
                                                "musicThumbnailRenderer": {
                                                    "thumbnail": { "thumbnails": [{ "url": "https://lh3.googleusercontent.com/ram.jpg" }] }
                                                }
                                            }
                                        }
                                    }]
                                }
                            }
                        }
                    }],
                    "secondaryContents": {
                        "sectionListRenderer": {
                            "contents": [{
                                "musicShelfRenderer": {
                                    "contents": [{
                                        "musicResponsiveListItemRenderer": {
                                            "playlistItemData": { "videoId": "5NV6Rdv1a3I" },
                                            "flexColumns": [
                                                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Get Lucky" }] } } },
                                                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Daft Punk" }] } } }
                                            ],
                                            "fixedColumns": [
                                                { "musicResponsiveListItemFixedColumnRenderer": { "text": { "runs": [{ "text": "6:09" }] } } }
                                            ]
                                        }
                                    }]
                                }
                            }]
                        }
                    }
                }
            }
        });

        let detail = parse_detail_page("MPREb_testalbum", &fixture);
        assert_eq!(detail.header.kind, MediaKind::Album);
        assert_eq!(detail.header.title, "Random Access Memories");
        assert_eq!(detail.tracks.len(), 1);
        assert_eq!(detail.tracks[0].title, "Get Lucky");
        assert_eq!(detail.tracks[0].duration_text.as_deref(), Some("6:09"));
        assert_eq!(
            detail.tracks[0].thumbnail_url.as_deref(),
            Some("https://lh3.googleusercontent.com/ram.jpg")
        );
    }

    #[test]
    fn album_tracks_inherit_header_artwork_and_strapline_artist() {
        let fixture = json!({
            "contents": {
                "twoColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicResponsiveHeaderRenderer": {
                                            "title": { "runs": [{ "text": "Sony Connect Session" }] },
                                            "straplineTextOne": { "runs": [{ "text": "JamisonParker" }] },
                                            "subtitle": { "runs": [{ "text": "Album • 2004" }] },
                                            "thumbnail": {
                                                "musicThumbnailRenderer": {
                                                    "thumbnail": { "thumbnails": [{ "url": "https://lh3.googleusercontent.com/sony-connect=w544-h544" }] }
                                                }
                                            }
                                        }
                                    }]
                                }
                            }
                        }
                    }],
                    "secondaryContents": {
                        "sectionListRenderer": {
                            "contents": [{
                                "musicShelfRenderer": {
                                    "contents": [{
                                        "musicResponsiveListItemRenderer": {
                                            "playlistItemData": { "videoId": "abc12345678" },
                                            "flexColumns": [
                                                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Tearing Through Me" }] } } },
                                                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "677 plays" }] } } }
                                            ],
                                            "fixedColumns": [
                                                { "musicResponsiveListItemFixedColumnRenderer": { "text": { "runs": [{ "text": "3:18" }] } } }
                                            ]
                                        }
                                    }]
                                }
                            }]
                        }
                    }
                }
            }
        });

        let detail = parse_detail_page("MPREb_sonyconnect", &fixture);
        assert_eq!(detail.header.subtitle, "JamisonParker • Album • 2004");
        assert_eq!(detail.tracks.len(), 1);
        assert_eq!(
            detail.tracks[0].thumbnail_url.as_deref(),
            Some("https://lh3.googleusercontent.com/sony-connect=w544-h544")
        );
        assert_eq!(detail.tracks[0].subtitle, "JamisonParker • 677 plays");
    }

    #[test]
    fn parses_search_suggestions_response() {
        let fixture = json!({
            "contents": [{
                "searchSuggestionsSectionRenderer": {
                    "contents": [
                        {
                            "searchSuggestionRenderer": {
                                "suggestion": { "runs": [{ "text": "nujabes luv sic" }] },
                                "navigationEndpoint": { "searchEndpoint": { "query": "nujabes luv sic" } }
                            }
                        },
                        {
                            "searchSuggestionRenderer": {
                                "suggestion": { "runs": [{ "text": "nujabes modal soul" }] }
                            }
                        }
                    ]
                }
            }]
        });

        let suggestions = parse_search_suggestions(&fixture);
        assert_eq!(suggestions, vec!["nujabes luv sic", "nujabes modal soul"]);
    }
}
