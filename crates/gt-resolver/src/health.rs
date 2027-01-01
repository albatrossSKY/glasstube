use std::time::Instant;

use chrono::Utc;
use gt_core::{AudioQuality, AuthSession, PlaybackHealthReport};
pub use gt_core::{classify_playback_error, format_anonymized_diagnostics, redact_sensitive_text};

use crate::{CompositeResolver, matching_user_agent};

/// Public, non-geo-blocked YouTube videos used to verify live stream resolution and audio delivery.
pub const DEFAULT_HEALTH_PROBE_VIDEOS: &[&str] = &["M7lc1UVf-VE", "aqz-KE-bpKQ"];

/// Checks whether the first bytes of a downloaded stream look like a valid audio container
/// (WebM/Matroska EBML, MP4/M4A ISO-BMFF, Ogg, FLAC, RIFF/WAV, or ADTS/MPEG audio)
/// and NOT an HTML error/consent/captcha page.
pub fn looks_like_audio_container(bytes: &[u8]) -> bool {
    if bytes.len() < 12 {
        return false;
    }
    let trimmed = bytes
        .iter()
        .skip_while(|b| b.is_ascii_whitespace())
        .take(16)
        .copied()
        .collect::<Vec<u8>>();
    if trimmed.starts_with(b"<") || trimmed.starts_with(b"{") {
        return false;
    }
    // WebM / Matroska EBML header: 1A 45 DF A3
    if bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return true;
    }
    // ISO-BMFF / MP4 / M4A box header
    let box_type = &bytes[4..8];
    if matches!(
        box_type,
        b"ftyp" | b"styp" | b"sidx" | b"moov" | b"moof" | b"mdat" | b"free"
    ) {
        return true;
    }
    // OggS / FLAC / RIFF WAV / ID3 / ADTS AAC / MP3 sync
    if bytes.starts_with(b"OggS")
        || bytes.starts_with(b"fLaC")
        || bytes.starts_with(b"RIFF")
        || bytes.starts_with(b"ID3")
        || (bytes[0] == 0xFF && (bytes[1] & 0xE0) == 0xE0)
    {
        return true;
    }
    false
}

/// Runs a live end-to-end playback health probe:
/// 1. Forces a fresh stream resolution against YouTube InnerTube (`ANDROID_VR` → `IOS` → `WEB_REMIX` → `yt-dlp`).
/// 2. Fetches the first 64 KB via HTTP Range (`bytes=0-65535`).
/// 3. Validates the audio container header magic bytes (WebM / MP4 / Ogg / FLAC / AAC).
pub async fn run_playback_health_check(
    http: &reqwest::Client,
    resolver: &CompositeResolver,
    session: Option<&AuthSession>,
    probe_video_id: Option<&str>,
) -> PlaybackHealthReport {
    let checked_at_utc = Utc::now().to_rfc3339();
    let candidates: Vec<&str> = match probe_video_id {
        Some(v) if !v.trim().is_empty() => vec![v.trim()],
        _ => DEFAULT_HEALTH_PROBE_VIDEOS.to_vec(),
    };

    let mut last_report = PlaybackHealthReport {
        healthy: false,
        checked_at_utc: checked_at_utc.clone(),
        probe_video_id: candidates[0].to_string(),
        summary: "Playback health check did not complete.".into(),
        ..Default::default()
    };

    for &video_id in &candidates {
        // Allow up to 2 attempts per candidate: if the first resolved URL fails on the audio edge
        // (e.g. HTTP 403/410 or HTML block), report the failing client so attempt 2 switches clients!
        for edge_attempt in 0..2 {
            let start = Instant::now();
            let resolved = match resolver
                .resolve(video_id, AudioQuality::High, session, true)
                .await
            {
                Ok(stream) => stream,
                Err(err) => {
                    let err_str = err.to_string();
                    let (cat, guidance) = classify_playback_error(&err_str);
                    last_report = PlaybackHealthReport {
                        healthy: false,
                        checked_at_utc: checked_at_utc.clone(),
                        probe_video_id: video_id.to_string(),
                        latency_ms: start.elapsed().as_millis() as u64,
                        summary: format!("Stream resolution failed: {err_str}"),
                        error_category: Some(cat.to_string()),
                        guidance: Some(guidance.to_string()),
                        ..Default::default()
                    };
                    break;
                }
            };

            let ua = matching_user_agent(&resolved.url);
            let req = if resolved.url.contains("googlevideo.com") {
                let sep = if resolved.url.contains('?') { '&' } else { '?' };
                let ranged_url = format!("{}{sep}range=0-65535", resolved.url);
                http.get(&ranged_url).header("User-Agent", ua)
            } else {
                http.get(&resolved.url)
                    .header("Range", "bytes=0-65535")
                    .header("User-Agent", ua)
            };

            match req.send().await {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    let bytes = resp.bytes().await.unwrap_or_default();
                    let latency_ms = start.elapsed().as_millis() as u64;
                    let container_valid = looks_like_audio_container(&bytes);
                    let http_ok = status == 200 || status == 206;
                    let healthy = http_ok && bytes.len() >= 1024 && container_valid;

                    if healthy {
                        return PlaybackHealthReport {
                            healthy: true,
                            checked_at_utc,
                            probe_video_id: video_id.to_string(),
                            resolver_source: Some(resolved.resolver_source.clone()),
                            codec: Some(resolved.codec.label().to_string()),
                            itag: Some(resolved.itag),
                            bitrate_kbps: Some(resolved.bitrate_bps / 1000),
                            http_status: Some(status),
                            bytes_probed: bytes.len(),
                            container_valid: true,
                            latency_ms,
                            summary: format!(
                                "Healthy — resolved {} ({} kbps, itag {}) via {} and verified {} KB audio header in {} ms.",
                                resolved.codec.label(),
                                resolved.bitrate_bps / 1000,
                                resolved.itag,
                                resolved.resolver_source,
                                bytes.len() / 1024,
                                latency_ms
                            ),
                            error_category: None,
                            guidance: None,
                        };
                    }

                    let reason = if !http_ok {
                        format!("Audio edge returned HTTP {status}")
                    } else if bytes.len() < 1024 {
                        format!(
                            "Audio edge returned only {} bytes (expected ≥ 1024)",
                            bytes.len()
                        )
                    } else {
                        "Audio edge returned non-audio container bytes (possible HTML block)".into()
                    };
                    resolver.report_stream_failure(video_id, &resolved.resolver_source, &reason);
                    let (cat, guidance) = classify_playback_error(&reason);
                    last_report = PlaybackHealthReport {
                        healthy: false,
                        checked_at_utc: checked_at_utc.clone(),
                        probe_video_id: video_id.to_string(),
                        resolver_source: Some(resolved.resolver_source),
                        codec: Some(resolved.codec.label().to_string()),
                        itag: Some(resolved.itag),
                        bitrate_kbps: Some(resolved.bitrate_bps / 1000),
                        http_status: Some(status),
                        bytes_probed: bytes.len(),
                        container_valid,
                        latency_ms,
                        summary: reason,
                        error_category: Some(cat.to_string()),
                        guidance: Some(guidance.to_string()),
                    };
                    if edge_attempt == 0 && (status == 403 || status == 410 || !container_valid) {
                        continue;
                    }
                    break;
                }
                Err(err) => {
                    let err_str = err.to_string();
                    let (cat, guidance) = classify_playback_error(&err_str);
                    last_report = PlaybackHealthReport {
                        healthy: false,
                        checked_at_utc: checked_at_utc.clone(),
                        probe_video_id: video_id.to_string(),
                        resolver_source: Some(resolved.resolver_source),
                        codec: Some(resolved.codec.label().to_string()),
                        itag: Some(resolved.itag),
                        bitrate_kbps: Some(resolved.bitrate_bps / 1000),
                        latency_ms: start.elapsed().as_millis() as u64,
                        summary: format!("Audio Range probe network error: {err_str}"),
                        error_category: Some(cat.to_string()),
                        guidance: Some(guidance.to_string()),
                        ..Default::default()
                    };
                    break;
                }
            }
        }
    }

    last_report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_webm_mp4_ogg_and_rejects_html_magic_bytes() {
        let mut webm = vec![0x1A, 0x45, 0xDF, 0xA3];
        webm.extend_from_slice(&[0u8; 32]);
        assert!(looks_like_audio_container(&webm));

        let mut mp4 = vec![0x00, 0x00, 0x00, 0x18];
        mp4.extend_from_slice(b"ftypdash");
        mp4.extend_from_slice(&[0u8; 20]);
        assert!(looks_like_audio_container(&mp4));

        let mut ogg = b"OggS".to_vec();
        ogg.extend_from_slice(&[0u8; 32]);
        assert!(looks_like_audio_container(&ogg));

        assert!(!looks_like_audio_container(
            b"<!DOCTYPE html><html><body>403 Forbidden</body></html>"
        ));
        assert!(!looks_like_audio_container(b"{\"error\":\"blocked\"}"));
        assert!(!looks_like_audio_container(b"tiny"));
    }
}
