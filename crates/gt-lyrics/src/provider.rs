use gt_core::LyricsDocument;
use gt_db::Database;
use gt_innertube::InnerTubeClient;
use serde::Deserialize;
use tracing::debug;

use crate::lrc::{parse_lrc, plain_text_to_document};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LrcLibRecord {
    synced_lyrics: Option<String>,
    plain_lyrics: Option<String>,
    #[serde(default)]
    instrumental: bool,
}

/// Multi-source lyrics resolver:
/// 1. User's custom saved LRC in local SQLite (`custom_lyrics`).
/// 2. LRCLIB synced karaoke/line-timed lyrics (`https://lrclib.net/api/get` + `/api/search`).
/// 3. Official YouTube Music lyrics via InnerTube (`MPLYt_...`).
pub async fn fetch_lyrics_for_track(
    http: &reqwest::Client,
    innertube: &InnerTubeClient,
    db: Option<&Database>,
    video_id: &str,
    title: &str,
    artist: &str,
    duration_secs: Option<u64>,
) -> Option<LyricsDocument> {
    // 1. Local custom lyrics override
    if let Some(db) = db
        && let Ok(Some(custom)) = db.get_custom_lyrics(video_id).await
    {
        let doc = parse_lrc(video_id, "Custom LRC", &custom);
        return Some(if doc.synced {
            doc
        } else {
            plain_text_to_document(video_id, "Custom Lyrics", &custom)
        });
    }

    // 2. LRCLIB exact / search lookup for synced lyrics
    if let Some(doc) = fetch_lrclib(http, video_id, title, artist, duration_secs).await {
        return Some(doc);
    }

    // 3. Official YouTube Music lyrics fallback
    if let Ok(Some((text, footer))) = innertube.fetch_official_lyrics(video_id).await {
        let source = if footer.is_empty() {
            "YouTube Music".to_string()
        } else {
            footer
        };
        return Some(plain_text_to_document(video_id, &source, &text));
    }

    None
}

async fn fetch_lrclib(
    http: &reqwest::Client,
    video_id: &str,
    title: &str,
    artist: &str,
    duration_secs: Option<u64>,
) -> Option<LyricsDocument> {
    let primary_artist = artist
        .split(['•', ',', '&'])
        .next()
        .unwrap_or(artist)
        .trim();

    let mut req = http
        .get("https://lrclib.net/api/get")
        .header("User-Agent", "GlassTube/0.4 (https://github.com/glasstube)")
        .query(&[("track_name", title), ("artist_name", primary_artist)]);
    if let Some(d) = duration_secs {
        req = req.query(&[("duration", d.to_string())]);
    }

    if let Ok(resp) = req.send().await
        && resp.status().is_success()
        && let Ok(rec) = resp.json::<LrcLibRecord>().await
        && let Some(doc) = record_to_doc(video_id, rec)
    {
        debug!(video_id, "loaded synced lyrics from LRCLIB exact match");
        return Some(doc);
    }

    // Fallback to fuzzy LRCLIB search
    let q = format!("{primary_artist} {title}");
    let resp = http
        .get("https://lrclib.net/api/search")
        .header("User-Agent", "GlassTube/0.4 (https://github.com/glasstube)")
        .query(&[("q", q)])
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let records: Vec<LrcLibRecord> = resp.json().await.ok()?;
    // Prefer the first record that has synced lyrics.
    for rec in &records {
        if let Some(synced) = &rec.synced_lyrics
            && !synced.trim().is_empty()
        {
            return Some(parse_lrc(video_id, "LRCLIB (Synced)", synced));
        }
    }
    records.into_iter().find_map(|r| record_to_doc(video_id, r))
}

fn record_to_doc(video_id: &str, rec: LrcLibRecord) -> Option<LyricsDocument> {
    if rec.instrumental {
        return Some(LyricsDocument {
            video_id: video_id.to_string(),
            source: "LRCLIB".into(),
            synced: false,
            is_instrumental: true,
            lines: Vec::new(),
            raw_lrc: None,
        });
    }
    if let Some(synced) = rec.synced_lyrics
        && !synced.trim().is_empty()
    {
        return Some(parse_lrc(video_id, "LRCLIB (Synced)", &synced));
    }
    if let Some(plain) = rec.plain_lyrics
        && !plain.trim().is_empty()
    {
        return Some(plain_text_to_document(video_id, "LRCLIB", &plain));
    }
    None
}
