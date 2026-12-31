use std::collections::HashSet;

use gt_core::MediaItem;

use crate::matcher::normalize_music_text;

/// Deduplicates a playlist by exact `video_id` or normalized `(title, primary_artist)` key.
/// Returns `(unique_items, removed_count)`.
pub fn deduplicate_items(items: &[MediaItem]) -> (Vec<MediaItem>, usize) {
    let mut seen_vids = HashSet::new();
    let mut seen_keys = HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    let mut removed = 0usize;

    for item in items {
        if let Some(vid) = &item.video_id
            && !seen_vids.insert(vid.clone())
        {
            removed += 1;
            continue;
        }
        let key = (
            normalize_music_text(&item.title),
            normalize_music_text(item.subtitle.split('•').next().unwrap_or("")),
        );
        if !key.0.is_empty() && !seen_keys.insert(key) {
            removed += 1;
            continue;
        }
        out.push(item.clone());
    }

    (out, removed)
}

/// Exports a playlist into standard Extended M3U (`#EXTM3U`) format.
pub fn export_m3u(playlist_title: &str, items: &[MediaItem]) -> String {
    let mut out = format!("#EXTM3U\n#PLAYLIST:{playlist_title}\n");
    for item in items {
        let artist = item.subtitle.split('•').next().unwrap_or("").trim();
        let display = if artist.is_empty() {
            item.title.clone()
        } else {
            format!("{artist} - {}", item.title)
        };
        let uri = match &item.video_id {
            Some(vid) if vid.starts_with("local:") => vid.trim_start_matches("local:").to_string(),
            Some(vid) => format!("https://music.youtube.com/watch?v={vid}"),
            None => continue,
        };
        out.push_str(&format!("#EXTINF:-1,{display}\n{uri}\n"));
    }
    out
}

/// Exports a playlist into RFC-4180 CSV (`Title,Artist,VideoId,URL`) compatible with Spotify/Apple tools.
pub fn export_csv(items: &[MediaItem]) -> String {
    let mut out = String::from("Title,Artist,VideoId,URL\n");
    for item in items {
        let artist = item.subtitle.split('•').next().unwrap_or("").trim();
        let vid = item.video_id.as_deref().unwrap_or("");
        let url = if vid.starts_with("local:") {
            vid.trim_start_matches("local:").to_string()
        } else if !vid.is_empty() {
            format!("https://music.youtube.com/watch?v={vid}")
        } else {
            String::new()
        };
        out.push_str(&format!(
            "{},{},{},{}\n",
            csv_escape(&item.title),
            csv_escape(artist),
            csv_escape(vid),
            csv_escape(&url)
        ));
    }
    out
}

/// Parses an imported M3U or CSV track list into `(title, artist)` search pairs.
pub fn parse_m3u_or_csv(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let trimmed = text.trim();
    if trimmed.starts_with("#EXTM3U") {
        for line in trimmed.lines() {
            if let Some(rest) = line.strip_prefix("#EXTINF:")
                && let Some((_, display)) = rest.split_once(',')
            {
                if let Some((artist, title)) = display.split_once(" - ") {
                    out.push((title.trim().to_string(), artist.trim().to_string()));
                } else {
                    out.push((display.trim().to_string(), String::new()));
                }
            }
        }
        return out;
    }

    for (idx, line) in trimmed.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if idx == 0 && line.to_ascii_lowercase().starts_with("title,") {
            continue;
        }
        let cols: Vec<&str> = line.split(',').collect();
        if cols.len() >= 2 {
            let title = cols[0].trim().trim_matches('"').to_string();
            let artist = cols[1].trim().trim_matches('"').to_string();
            if !title.is_empty() {
                out.push((title, artist));
            }
        }
    }
    out
}

fn csv_escape(s: &str) -> String {
    if s.contains([',', '"', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use gt_core::MediaKind;

    use super::*;

    fn sample_item(vid: &str, title: &str, artist: &str) -> MediaItem {
        MediaItem {
            kind: MediaKind::Song,
            title: title.into(),
            subtitle: artist.into(),
            video_id: Some(vid.into()),
            ..Default::default()
        }
    }

    #[test]
    fn deduplicates_and_roundtrips_m3u_and_csv() {
        let items = vec![
            sample_item("v1", "Resonance", "HOME"),
            sample_item("v1", "Resonance", "HOME"),
            sample_item("v2", "Resonance (Official Audio)", "HOME"),
            sample_item("v3", "Nightcall", "Kavinsky"),
        ];
        let (unique, removed) = deduplicate_items(&items);
        assert_eq!(unique.len(), 2);
        assert_eq!(removed, 2);

        let m3u = export_m3u("Synthwave", &unique);
        assert!(m3u.contains("#EXTM3U"));
        let parsed_m3u = parse_m3u_or_csv(&m3u);
        assert_eq!(parsed_m3u.len(), 2);
        assert_eq!(parsed_m3u[0], ("Resonance".into(), "HOME".into()));

        let csv = export_csv(&unique);
        let parsed_csv = parse_m3u_or_csv(&csv);
        assert_eq!(parsed_csv.len(), 2);
        assert_eq!(parsed_csv[1], ("Nightcall".into(), "Kavinsky".into()));
    }
}
