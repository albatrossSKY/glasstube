use gt_core::{DislikeStats, TrackChapter};
use serde::Deserialize;

/// Extracts chapter timestamps (`0:00 Intro`, `04:32 Track 2`, `1:12:05 Closing Set`)
/// from a YouTube video/DJ mix/podcast description.
pub fn parse_chapters_from_description(description: &str) -> Vec<TrackChapter> {
    let mut chapters = Vec::new();

    for line in description.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some((start_ms, title)) = extract_chapter_line(trimmed) {
            chapters.push(TrackChapter {
                title,
                start_ms,
                end_ms: None,
            });
        }
    }

    chapters.sort_by_key(|c| c.start_ms);
    chapters.dedup_by_key(|c| c.start_ms);

    // YouTube requires at least 2 chapters to treat description timestamps as chapters.
    if chapters.len() < 2 {
        return Vec::new();
    }

    for i in 0..chapters.len() - 1 {
        chapters[i].end_ms = Some(chapters[i + 1].start_ms);
    }

    chapters
}

fn extract_chapter_line(line: &str) -> Option<(u64, String)> {
    // Match timestamp at start of line (`00:00 - Title`, `[04:12] Title`, `1:02:15 Title`)
    let cleaned = line.trim_start_matches(['[', '(', '•', '-', ' ']);
    let mut end_ts = 0usize;
    for (idx, ch) in cleaned.char_indices() {
        if ch.is_ascii_digit() || ch == ':' {
            end_ts = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    if end_ts < 4 {
        return None;
    }
    let ts_str = &cleaned[..end_ts];
    let ms = parse_hms_ms(ts_str)?;
    let title = cleaned[end_ts..]
        .trim_start_matches([']', ')', '-', '–', '—', ':', '|', ' '])
        .trim();
    if title.is_empty() {
        return None;
    }
    Some((ms, title.to_string()))
}

fn parse_hms_ms(ts: &str) -> Option<u64> {
    let parts: Vec<&str> = ts.split(':').collect();
    match parts.as_slice() {
        [m, s] => {
            let mins: u64 = m.parse().ok()?;
            let secs: u64 = s.parse().ok()?;
            (secs < 60).then_some((mins * 60 + secs) * 1000)
        }
        [h, m, s] => {
            let hrs: u64 = h.parse().ok()?;
            let mins: u64 = m.parse().ok()?;
            let secs: u64 = s.parse().ok()?;
            (mins < 60 && secs < 60).then_some((hrs * 3600 + mins * 60 + secs) * 1000)
        }
        _ => None,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RydResponse {
    likes: Option<u64>,
    dislikes: Option<u64>,
    rating: Option<f32>,
    view_count: Option<u64>,
}

/// Fetches community Like / Dislike stats from Return YouTube Dislike API.
pub async fn fetch_dislike_stats(http: &reqwest::Client, video_id: &str) -> Option<DislikeStats> {
    let resp = http
        .get("https://returnyoutubedislikeapi.com/votes")
        .query(&[("videoId", video_id)])
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let data: RydResponse = resp.json().await.ok()?;
    Some(DislikeStats {
        likes: data.likes.unwrap_or(0),
        dislikes: data.dislikes.unwrap_or(0),
        rating: data.rating.unwrap_or(5.0),
        view_count: data.view_count.unwrap_or(0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dj_mix_chapters_with_hours_and_minutes() {
        let desc = "\
Boiler Room Live Set
0:00 - Opening Ambience
05:30 - Midnight Groove
1:02:15 Encore Remix
";
        let chapters = parse_chapters_from_description(desc);
        assert_eq!(chapters.len(), 3);
        assert_eq!(chapters[0].title, "Opening Ambience");
        assert_eq!(chapters[0].start_ms, 0);
        assert_eq!(chapters[0].end_ms, Some(330_000));
        assert_eq!(chapters[2].start_ms, 3_735_000);
        assert_eq!(chapters[2].title, "Encore Remix");
    }
}
