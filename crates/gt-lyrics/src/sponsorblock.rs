use gt_core::{SponsorCategory, SponsorSegment};
use serde::Deserialize;

const SPONSORBLOCK_ENDPOINT: &str = "https://sponsor.ajay.app/api/skipSegments";
const CATEGORIES_JSON: &str =
    r#"["music_offtopic","intro","outro","sponsor","selfpromo","interaction","preview","filler"]"#;

#[derive(Deserialize)]
struct ApiSegment {
    #[serde(rename = "UUID")]
    uuid: String,
    category: String,
    segment: [f64; 2],
}

/// Fetches community-curated SponsorBlock skip segments for a YouTube video ID.
pub async fn fetch_sponsor_segments(http: &reqwest::Client, video_id: &str) -> Vec<SponsorSegment> {
    let resp = http
        .get(SPONSORBLOCK_ENDPOINT)
        .query(&[("videoID", video_id), ("categories", CATEGORIES_JSON)])
        .send()
        .await;

    let Ok(resp) = resp else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }

    let Ok(raw) = resp.text().await else {
        return Vec::new();
    };
    parse_sponsorblock_json(&raw)
}

pub fn parse_sponsorblock_json(raw: &str) -> Vec<SponsorSegment> {
    let Ok(items) = serde_json::from_str::<Vec<ApiSegment>>(raw) else {
        return Vec::new();
    };
    let mut segments: Vec<SponsorSegment> = items
        .into_iter()
        .filter_map(|item| {
            let category = SponsorCategory::from_api_str(&item.category)?;
            let start_ms = (item.segment[0].max(0.0) * 1000.0) as u64;
            let end_ms = (item.segment[1].max(0.0) * 1000.0) as u64;
            (end_ms > start_ms).then_some(SponsorSegment {
                uuid: item.uuid,
                category,
                start_ms,
                end_ms,
            })
        })
        .collect();
    segments.sort_by_key(|s| s.start_ms);
    segments
}

/// Returns the matching `SponsorSegment` if `position_ms` is currently inside a skippable segment.
pub fn active_skip_target(
    segments: &[SponsorSegment],
    position_ms: u64,
) -> Option<&SponsorSegment> {
    segments
        .iter()
        .find(|seg| position_ms >= seg.start_ms && position_ms + 300 < seg.end_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sponsorblock_segments_and_finds_skip_target() {
        let json = r#"[
            {"UUID":"u1","category":"music_offtopic","segment":[0.0,18.5]},
            {"UUID":"u2","category":"outro","segment":[210.0,245.2]}
        ]"#;
        let segs = parse_sponsorblock_json(json);
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].category, SponsorCategory::MusicOfftopic);
        assert_eq!(segs[0].end_ms, 18_500);

        let hit = active_skip_target(&segs, 5_000).expect("should hit intro skit");
        assert_eq!(hit.uuid, "u1");
        assert!(active_skip_target(&segs, 60_000).is_none());
    }
}
