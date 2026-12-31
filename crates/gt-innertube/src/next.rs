use gt_core::{MediaItem, MediaKind, RadioChip, WatchPlaylist};
use serde_json::Value;

/// Parses a YouTube Music `/youtubei/v1/next` response into an Up Next `WatchPlaylist`
/// including YouTube Music's dynamic Radio Tuning Chips (`All`, `Familiar`, `Discover`, etc.).
pub fn parse_watch_playlist(root: &Value) -> WatchPlaylist {
    let mut tracks = Vec::new();
    let mut chips = Vec::new();

    let mut panel_videos = Vec::new();
    collect_nodes_by_key(root, "playlistPanelVideoRenderer", &mut panel_videos);
    for node in panel_videos {
        if let Some(item) = parse_panel_video(node) {
            tracks.push(item);
        }
    }
    // Keep the seed track at index 0, and prioritize official YouTube Music studio tracks
    // ahead of YouTube videos in Up Next radio recommendations.
    if tracks.len() > 2 {
        tracks[1..].sort_by_key(|t| usize::from(t.kind == MediaKind::Video));
    }

    let mut chip_nodes = Vec::new();
    collect_nodes_by_key(root, "chipCloudChipRenderer", &mut chip_nodes);
    for chip in chip_nodes {
        let Some(label) = extract_text(chip.get("text")) else {
            continue;
        };
        let params = chip
            .pointer("/navigationEndpoint/queueUpdateCommand/fetchContentsParams")
            .or_else(|| chip.pointer("/navigationEndpoint/watchEndpoint/params"))
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let is_selected = chip
            .get("isSelected")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        chips.push(RadioChip {
            label,
            params,
            is_selected,
        });
    }

    let playlist_id = find_first_key(root, "playlistPanelRenderer")
        .and_then(|p| p.get("playlistId"))
        .and_then(Value::as_str)
        .map(ToString::to_string);

    let continuation = find_first_key(root, "nextRadioContinuationData")
        .or_else(|| find_first_key(root, "nextContinuationData"))
        .and_then(|c| c.get("continuation"))
        .and_then(Value::as_str)
        .map(ToString::to_string);

    WatchPlaylist {
        tracks,
        chips,
        playlist_id,
        continuation,
    }
}

fn parse_panel_video(node: &Value) -> Option<MediaItem> {
    let video_id = node
        .get("videoId")
        .and_then(Value::as_str)
        .or_else(|| {
            node.pointer("/navigationEndpoint/watchEndpoint/videoId")
                .and_then(Value::as_str)
        })?
        .to_string();

    let title = extract_text(node.get("title"))?;
    let subtitle = extract_text(node.get("shortBylineText"))
        .or_else(|| extract_text(node.get("longBylineText")))
        .unwrap_or_default();
    let duration_text = extract_text(node.get("lengthText"));
    let thumbnail_url = node
        .pointer("/thumbnail/thumbnails")
        .and_then(Value::as_array)
        .and_then(|arr| arr.last())
        .and_then(|t| t.get("url"))
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .or_else(|| Some(format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg")));

    let playlist_id = node
        .pointer("/navigationEndpoint/watchEndpoint/playlistId")
        .and_then(Value::as_str)
        .map(ToString::to_string);

    let set_video_id = node
        .get("playlistSetVideoId")
        .and_then(Value::as_str)
        .map(ToString::to_string);

    let video_type = node
        .pointer("/navigationEndpoint/watchEndpoint/watchEndpointMusicSupportedConfigs/watchEndpointMusicConfig/musicVideoType")
        .and_then(Value::as_str);
    let kind = match video_type {
        Some("MUSIC_VIDEO_TYPE_OMV" | "MUSIC_VIDEO_TYPE_UGC") => MediaKind::Video,
        Some("MUSIC_VIDEO_TYPE_PODCAST_EPISODE") => MediaKind::Podcast,
        _ => MediaKind::Song,
    };

    Some(MediaItem {
        kind,
        title,
        subtitle,
        video_id: Some(video_id),
        playlist_id,
        set_video_id,
        thumbnail_url,
        duration_text,
        ..Default::default()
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
    fn parses_watch_playlist_and_radio_chips() {
        let fixture = json!({
            "contents": {
                "singleColumnMusicWatchNextResultsRenderer": {
                    "tabbedRenderer": {
                        "watchNextTabbedResultsRenderer": {
                            "tabs": [{
                                "tabRenderer": {
                                    "content": {
                                        "musicQueueRenderer": {
                                            "header": {
                                                "chipCloudRenderer": {
                                                    "chips": [
                                                        {
                                                            "chipCloudChipRenderer": {
                                                                "text": { "runs": [{ "text": "All" }] },
                                                                "isSelected": true
                                                            }
                                                        },
                                                        {
                                                            "chipCloudChipRenderer": {
                                                                "text": { "runs": [{ "text": "Discover" }] },
                                                                "isSelected": false,
                                                                "navigationEndpoint": {
                                                                    "queueUpdateCommand": {
                                                                        "fetchContentsParams": "wAEB8gECGAE%3D"
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    ]
                                                }
                                            },
                                            "content": {
                                                "playlistPanelRenderer": {
                                                    "playlistId": "RDAMVM8GW6sLrK40k",
                                                    "contents": [{
                                                        "playlistPanelVideoRenderer": {
                                                            "videoId": "8GW6sLrK40k",
                                                            "title": { "runs": [{ "text": "Resonance" }] },
                                                            "shortBylineText": { "runs": [{ "text": "HOME" }] },
                                                            "lengthText": { "runs": [{ "text": "3:32" }] }
                                                        }
                                                    }],
                                                    "continuations": [{
                                                        "nextRadioContinuationData": { "continuation": "RAD_NEXT_1" }
                                                    }]
                                                }
                                            }
                                        }
                                    }
                                }
                            }]
                        }
                    }
                }
            }
        });

        let wp = parse_watch_playlist(&fixture);
        assert_eq!(wp.playlist_id.as_deref(), Some("RDAMVM8GW6sLrK40k"));
        assert_eq!(wp.tracks.len(), 1);
        assert_eq!(wp.tracks[0].title, "Resonance");
        assert_eq!(wp.chips.len(), 2);
        assert_eq!(wp.chips[1].label, "Discover");
        assert_eq!(wp.chips[1].params.as_deref(), Some("wAEB8gECGAE%3D"));
        assert_eq!(wp.continuation.as_deref(), Some("RAD_NEXT_1"));
    }
}
