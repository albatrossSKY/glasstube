use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gt_auth::sapisid::DESKTOP_USER_AGENT;
use gt_core::{
    ImportMatchRow, ImportPreviewState, ImportTrackSource, MediaItem, MediaKind, SearchFilter,
};
use reqwest::header::USER_AGENT;
use serde_json::Value;
use tokio::sync::Semaphore;

use crate::InnerTubeClient;

const MAX_IMPORT_TRACKS: usize = 120;

/// Extracts a Spotify playlist ID from `https://open.spotify.com/playlist/<id>` or `spotify:playlist:<id>`.
pub fn extract_spotify_playlist_id(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if let Some(rest) = trimmed.strip_prefix("spotify:playlist:") {
        let id = rest.split([':', '?', '/', ' ']).next().unwrap_or("");
        if id.len() >= 10 && id.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Some(id.to_string());
        }
    }
    if let Some(pos) = trimmed.find("open.spotify.com/")
        && let Some(after) = trimmed[pos..].find("/playlist/")
    {
        let start = pos + after + "/playlist/".len();
        let id = trimmed[start..]
            .split(['?', '/', '#', '&', ' ', '\n', '\r'])
            .next()
            .unwrap_or("");
        if id.len() >= 10 && id.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Some(id.to_string());
        }
    }
    None
}

/// Returns `true` if `input` looks like a public Apple Music playlist or album share URL.
pub fn is_apple_music_url(input: &str) -> bool {
    let t = input.trim();
    (t.starts_with("https://music.apple.com/") || t.starts_with("http://music.apple.com/"))
        && !t.contains('\n')
}

/// Parses Spotify's public `/embed/playlist/<id>` HTML (`__NEXT_DATA__` JSON payload).
pub fn parse_spotify_embed_html(html: &str) -> Option<(String, Vec<ImportTrackSource>)> {
    let marker = "id=\"__NEXT_DATA__\"";
    let idx = html.find(marker)?;
    let after_tag = &html[idx..];
    let json_start = after_tag.find('>')? + 1;
    let json_end = after_tag[json_start..].find("</script>")?;
    let json_str = &after_tag[json_start..json_start + json_end];
    let root: Value = serde_json::from_str(json_str).ok()?;

    let entity = root
        .pointer("/props/pageProps/state/data/entity")
        .or_else(|| root.pointer("/props/pageProps/state/data/playlist"))?;

    let title = entity
        .get("name")
        .or_else(|| entity.get("title"))
        .and_then(Value::as_str)
        .unwrap_or("Imported Spotify Playlist")
        .trim()
        .to_string();

    let list = entity.get("trackList").and_then(Value::as_array)?;
    let mut tracks = Vec::new();
    for entry in list.iter().take(MAX_IMPORT_TRACKS) {
        let track_title = entry
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let artist = entry
            .get("subtitle")
            .and_then(Value::as_str)
            .map(|s| s.replace('\u{a0}', " "))
            .unwrap_or_default()
            .trim()
            .to_string();
        if !track_title.is_empty() {
            tracks.push(ImportTrackSource {
                title: track_title.to_string(),
                artist,
            });
        }
    }
    if tracks.is_empty() {
        None
    } else {
        Some((title, tracks))
    }
}

/// Parses public Apple Music playlist HTML via `<script type="application/ld+json">` structured data.
pub fn parse_apple_music_html(html: &str) -> Option<(String, Vec<ImportTrackSource>)> {
    let mut cursor = html;
    while let Some(pos) = cursor.find("application/ld+json") {
        let after = &cursor[pos..];
        let Some(gt) = after.find('>') else { break };
        let body_start = gt + 1;
        let Some(end) = after[body_start..].find("</script>") else {
            break;
        };
        let raw_json = after[body_start..body_start + end].trim();
        if let Ok(val) = serde_json::from_str::<Value>(raw_json)
            && let Some(parsed) = extract_ld_json_playlist(&val)
        {
            return Some(parsed);
        }
        cursor = &after[body_start + end..];
    }
    None
}

fn extract_ld_json_playlist(val: &Value) -> Option<(String, Vec<ImportTrackSource>)> {
    let title = val
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("Imported Apple Music Playlist")
        .trim()
        .to_string();

    let tracks_arr = val
        .get("track")
        .or_else(|| val.get("tracks"))
        .and_then(Value::as_array)?;

    let mut out = Vec::new();
    for item in tracks_arr.iter().take(MAX_IMPORT_TRACKS) {
        let t_name = item
            .get("name")
            .and_then(Value::as_str)
            .map(unescape_basic_html)
            .unwrap_or_default();
        let artist = item
            .pointer("/byArtist/0/name")
            .or_else(|| item.pointer("/byArtist/name"))
            .or_else(|| item.get("byArtist"))
            .and_then(Value::as_str)
            .map(unescape_basic_html)
            .unwrap_or_default();
        if !t_name.is_empty() {
            out.push(ImportTrackSource {
                title: t_name,
                artist,
            });
        }
    }
    if out.is_empty() {
        None
    } else {
        Some((unescape_basic_html(&title), out))
    }
}

fn unescape_basic_html(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .trim()
        .to_string()
}

/// Parses plain-text, CSV, or M3U track lists into `(playlist_title, tracks)`:
/// - `Artist - Song` / `Artist — Song` / `1. Artist - Song`
/// - `Song by Artist`
/// - `Title,Artist` CSV (auto-skips header rows)
/// - `#EXTINF:...,Artist - Song` M3U playlists
pub fn parse_plain_text_tracks(input: &str) -> (String, Vec<ImportTrackSource>) {
    let mut title = "Imported Playlist".to_string();
    let mut tracks = Vec::new();
    let mut csv_title_first = true;

    for raw_line in input.lines() {
        if tracks.len() >= MAX_IMPORT_TRACKS {
            break;
        }
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(pl_name) = line.strip_prefix("#PLAYLIST:") {
            let n = pl_name.trim();
            if !n.is_empty() {
                title = n.to_string();
            }
            continue;
        }
        if let Some(extinf) = line.strip_prefix("#EXTINF:") {
            if let Some((_, rest)) = extinf.split_once(',')
                && let Some(t) = parse_single_line_track(rest.trim())
            {
                tracks.push(t);
            }
            continue;
        }
        if line.starts_with('#')
            || line.starts_with("http://")
            || line.starts_with("https://")
            || line.starts_with("file://")
        {
            continue;
        }

        // Detect CSV header row (`title,artist` or `artist,title` or `track name,artist name`)
        let lower = line.to_ascii_lowercase();
        if lower.contains(',')
            && (lower.starts_with("title,")
                || lower.starts_with("track,")
                || lower.starts_with("track name,")
                || lower.starts_with("song,"))
        {
            csv_title_first = true;
            continue;
        }
        if lower.contains(',')
            && (lower.starts_with("artist,") || lower.starts_with("artist name,"))
        {
            csv_title_first = false;
            continue;
        }

        // Strip leading numbering like "1. " or "04) "
        let cleaned = strip_leading_index(line);

        // Dash-separated ("Artist - Title" or "Artist — Title")
        if let Some(t) = parse_single_line_track(cleaned) {
            tracks.push(t);
            continue;
        }

        // CSV fallback (`Title,Artist` or `Artist,Title`)
        if cleaned.contains(',') {
            let cols = split_csv_row(cleaned);
            if cols.len() >= 2 {
                let (c0, c1) = (cols[0].trim(), cols[1].trim());
                if !c0.is_empty() && !c1.is_empty() {
                    let (t, a) = if csv_title_first { (c0, c1) } else { (c1, c0) };
                    tracks.push(ImportTrackSource {
                        title: t.to_string(),
                        artist: a.to_string(),
                    });
                    continue;
                }
            }
        }

        // Bare song query line
        if cleaned.len() >= 2 {
            tracks.push(ImportTrackSource {
                title: cleaned.to_string(),
                artist: String::new(),
            });
        }
    }

    (title, tracks)
}

fn strip_leading_index(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i > 0 && i < bytes.len() && (bytes[i] == b'.' || bytes[i] == b')') {
        s[i + 1..].trim_start()
    } else {
        s
    }
}

fn parse_single_line_track(s: &str) -> Option<ImportTrackSource> {
    for sep in [" - ", " — ", " – ", " | "] {
        if let Some((left, right)) = s.split_once(sep) {
            let artist = left.trim();
            let title = right.trim();
            if !artist.is_empty() && !title.is_empty() {
                return Some(ImportTrackSource {
                    title: title.to_string(),
                    artist: artist.to_string(),
                });
            }
        }
    }
    if let Some((left, right)) = s.rsplit_once(" by ") {
        let title = left.trim();
        let artist = right.trim();
        if !title.is_empty() && !artist.is_empty() {
            return Some(ImportTrackSource {
                title: title.to_string(),
                artist: artist.to_string(),
            });
        }
    }
    None
}

fn split_csv_row(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for ch in line.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => {
                out.push(std::mem::take(&mut cur));
            }
            _ => cur.push(ch),
        }
    }
    out.push(cur);
    out
}

fn tokenize(s: &str) -> HashSet<String> {
    s.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|tok| {
            !tok.is_empty()
                && !matches!(
                    *tok,
                    "feat" | "ft" | "official" | "audio" | "video" | "remastered" | "remaster"
                )
        })
        .map(str::to_string)
        .collect()
}

fn token_jaccard(a: &str, b: &str) -> f32 {
    let ta = tokenize(a);
    let tb = tokenize(b);
    if ta.is_empty() || tb.is_empty() {
        return 0.0;
    }
    let inter = ta.intersection(&tb).count() as f32;
    let union = ta.union(&tb).count() as f32;
    if union <= 0.0 { 0.0 } else { inter / union }
}

/// Computes normalized fuzzy confidence score (`0.0..=1.0`) for a YouTube Music candidate against
/// a source track `(title, artist)`, prioritizing official `MediaKind::Song` ATV tracks.
pub fn fuzzy_match_score(src_title: &str, src_artist: &str, candidate: &MediaItem) -> f32 {
    let title_sim = token_jaccard(src_title, &candidate.title);
    let title_sub_bonus = if candidate
        .title
        .to_ascii_lowercase()
        .contains(&src_title.to_ascii_lowercase())
        || src_title
            .to_ascii_lowercase()
            .contains(&candidate.title.to_ascii_lowercase())
    {
        0.16
    } else {
        0.0
    };

    let (cand_artist, _) = candidate.split_artist_and_meta();
    let artist_sim = if src_artist.trim().is_empty() {
        0.75
    } else {
        token_jaccard(src_artist, &cand_artist).max(token_jaccard(src_artist, &candidate.subtitle))
    };

    let kind_bonus = if candidate.kind == MediaKind::Song {
        0.08
    } else {
        0.0
    };

    (title_sim * 0.58 + title_sub_bonus + artist_sim * 0.34 + kind_bonus).clamp(0.0, 1.0)
}

/// End-to-end playlist importer: parses Spotify URL, Apple Music URL, or plain-text/CSV/M3U list,
/// then concurrently searches YouTube Music (bounded concurrency = 4) and returns match preview rows.
pub async fn resolve_playlist_import<F>(
    http: &reqwest::Client,
    innertube: Arc<InnerTubeClient>,
    input: &str,
    on_progress: F,
) -> Result<ImportPreviewState, String>
where
    F: Fn(usize, usize, String) + Send + Sync + 'static,
{
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("Paste a Spotify URL, Apple Music URL, or list of tracks first.".into());
    }

    let (source_label, playlist_title, source_tracks) = if let Some(sp_id) =
        extract_spotify_playlist_id(trimmed)
    {
        on_progress(0, 0, "Fetching public Spotify playlist…".into());
        let embed_url = format!("https://open.spotify.com/embed/playlist/{sp_id}");
        let html = http
            .get(&embed_url)
            .header(USER_AGENT, DESKTOP_USER_AGENT)
            .send()
            .await
            .map_err(|e| format!("Failed fetching Spotify playlist: {e}"))?
            .text()
            .await
            .map_err(|e| format!("Failed reading Spotify response: {e}"))?;
        let (title, tracks) = parse_spotify_embed_html(&html).ok_or_else(|| {
            "Could not read tracks from Spotify link (make sure the playlist is Public)."
                .to_string()
        })?;
        ("Spotify".to_string(), title, tracks)
    } else if is_apple_music_url(trimmed) {
        on_progress(0, 0, "Fetching public Apple Music playlist…".into());
        let html = http
            .get(trimmed)
            .header(USER_AGENT, DESKTOP_USER_AGENT)
            .send()
            .await
            .map_err(|e| format!("Failed fetching Apple Music playlist: {e}"))?
            .text()
            .await
            .map_err(|e| format!("Failed reading Apple Music response: {e}"))?;
        let (title, tracks) = parse_apple_music_html(&html).ok_or_else(|| {
            "Could not extract tracks from Apple Music link (ensure the playlist is Public)."
                .to_string()
        })?;
        ("Apple Music".to_string(), title, tracks)
    } else {
        let (title, tracks) = parse_plain_text_tracks(trimmed);
        if tracks.is_empty() {
            return Err(
                    "No tracks found. Paste lines like \"Artist - Song\", CSV, M3U, or a public Spotify / Apple Music playlist link.".into()
                );
        }
        ("Text / CSV".to_string(), title, tracks)
    };

    let total = source_tracks.len();
    on_progress(0, total, format!("Matching 0 / {total} on YouTube Music…"));

    let sem = Arc::new(Semaphore::new(4));
    let done = Arc::new(AtomicUsize::new(0));
    let progress_cb = Arc::new(on_progress);
    let mut handles = Vec::with_capacity(total);

    for (idx, src) in source_tracks.into_iter().enumerate() {
        let permit_sem = Arc::clone(&sem);
        let api = Arc::clone(&innertube);
        let done_ctr = Arc::clone(&done);
        let cb = Arc::clone(&progress_cb);

        handles.push(tokio::spawn(async move {
            let _permit = permit_sem.acquire_owned().await;
            let query = if src.artist.is_empty() {
                src.title.clone()
            } else {
                format!("{} {}", src.artist, src.title)
            };

            let mut best: Option<(MediaItem, f32)> = None;
            if let Ok(page) = api.search(&query, SearchFilter::Songs, None).await {
                for shelf in page.shelves {
                    for item in shelf.items {
                        if item.video_id.is_some() && item.kind.is_playable() {
                            let score = fuzzy_match_score(&src.title, &src.artist, &item);
                            if best.as_ref().is_none_or(|(_, s)| score > *s) {
                                best = Some((item, score));
                            }
                        }
                    }
                }
            }

            let finished = done_ctr.fetch_add(1, Ordering::Relaxed) + 1;
            cb(
                finished,
                total,
                format!("Matched {finished} / {total} on YouTube Music…"),
            );

            let (matched, confidence) = match best {
                Some((item, score)) => (Some(item), score),
                None => (None, 0.0),
            };
            let selected = matched.is_some() && confidence >= 0.30;
            (
                idx,
                ImportMatchRow {
                    source_title: src.title,
                    source_artist: src.artist,
                    matched,
                    confidence,
                    selected,
                },
            )
        }));
    }

    let mut indexed_rows = Vec::with_capacity(total);
    for h in handles {
        if let Ok(pair) = h.await {
            indexed_rows.push(pair);
        }
    }
    indexed_rows.sort_by_key(|(idx, _)| *idx);
    let rows = indexed_rows.into_iter().map(|(_, r)| r).collect();

    Ok(ImportPreviewState {
        playlist_title,
        source_label,
        rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_spotify_apple_and_plain_text_playlist_sources() {
        assert_eq!(
            extract_spotify_playlist_id(
                "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=abc123"
            )
            .as_deref(),
            Some("37i9dQZF1DXcBWIGoYBM5M")
        );
        assert_eq!(
            extract_spotify_playlist_id("spotify:playlist:37i9dQZF1DXcBWIGoYBM5M").as_deref(),
            Some("37i9dQZF1DXcBWIGoYBM5M")
        );
        assert!(is_apple_music_url(
            "https://music.apple.com/us/playlist/todays-hits/pl.f4d106fed2bd41149aaacabb233eb5eb"
        ));

        let spotify_html = r#"<html><script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"state":{"data":{"entity":{"name":"Late Night Synth","trackList":[{"title":"Resonance","subtitle":"HOME"},{"title":"Midnight City","subtitle":"M83"}]}}}}}}</script></html>"#;
        let (sp_title, sp_tracks) = parse_spotify_embed_html(spotify_html).expect("spotify html");
        assert_eq!(sp_title, "Late Night Synth");
        assert_eq!(sp_tracks.len(), 2);
        assert_eq!(sp_tracks[0].title, "Resonance");
        assert_eq!(sp_tracks[0].artist, "HOME");

        let apple_html = r#"<html><script type="application/ld+json">{"@type":"MusicPlaylist","name":"Indie Essentials","track":[{"@type":"MusicRecording","name":"Disarm","byArtist":[{"name":"Smashing Pumpkins"}]}]}</script></html>"#;
        let (am_title, am_tracks) = parse_apple_music_html(apple_html).expect("apple html");
        assert_eq!(am_title, "Indie Essentials");
        assert_eq!(am_tracks.len(), 1);
        assert_eq!(am_tracks[0].artist, "Smashing Pumpkins");

        let text = "#PLAYLIST:Roadtrip Mix\n1. Daft Punk - Digital Love\nAruarian Dance by Nujabes\nTitle,Artist\n\"Instant Crush\",\"Daft Punk\"\n";
        let (txt_title, txt_tracks) = parse_plain_text_tracks(text);
        assert_eq!(txt_title, "Roadtrip Mix");
        assert_eq!(txt_tracks.len(), 3);
        assert_eq!(txt_tracks[0].artist, "Daft Punk");
        assert_eq!(txt_tracks[0].title, "Digital Love");
        assert_eq!(txt_tracks[1].artist, "Nujabes");
        assert_eq!(txt_tracks[2].title, "Instant Crush");

        let cand_good = MediaItem {
            kind: MediaKind::Song,
            title: "Digital Love".into(),
            subtitle: "Daft Punk • Discovery".into(),
            video_id: Some("4whD6uAryMs".into()),
            ..Default::default()
        };
        let cand_bad = MediaItem {
            kind: MediaKind::Video,
            title: "Unrelated Piano Cover".into(),
            subtitle: "Random Channel".into(),
            video_id: Some("xxxxxxxxxxx".into()),
            ..Default::default()
        };
        assert!(
            fuzzy_match_score("Digital Love", "Daft Punk", &cand_good)
                > fuzzy_match_score("Digital Love", "Daft Punk", &cand_bad) + 0.5
        );
    }
}
