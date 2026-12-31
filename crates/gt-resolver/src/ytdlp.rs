use async_trait::async_trait;
use gt_core::{AudioCodec, AudioQuality, AuthSession, ResolvedStream};
use serde_json::Value;
use tokio::process::Command;

use crate::player::{detect_codec, extract_expire_timestamp};
use crate::{ResolverError, StreamResolver};

/// Optional zero-downtime fallback resolver using `yt-dlp` if present on `PATH`.
///
/// Activated only when direct InnerTube `/player` resolution fails (e.g., if Google rolls out
/// a new SABR / PO-Token requirement before the built-in client profile is updated).
pub struct YtDlpFallbackResolver;

#[async_trait]
impl StreamResolver for YtDlpFallbackResolver {
    fn name(&self) -> &'static str {
        "yt-dlp"
    }

    async fn resolve_audio(
        &self,
        video_id: &str,
        quality: AudioQuality,
        _session: Option<&AuthSession>,
    ) -> Result<ResolvedStream, ResolverError> {
        let format_selector = match quality {
            AudioQuality::High => "bestaudio[ext=m4a]/bestaudio[acodec^=mp4a]/bestaudio",
            AudioQuality::Medium => "bestaudio[ext=m4a][abr<=140]/bestaudio[ext=m4a]/bestaudio",
            AudioQuality::Low => "worstaudio[ext=m4a]/worstaudio",
        };

        let url = format!("https://music.youtube.com/watch?v={video_id}");
        let output = Command::new("yt-dlp")
            .args([
                "-j",
                "--no-playlist",
                "--no-warnings",
                "-f",
                format_selector,
                &url,
            ])
            .output()
            .await
            .map_err(|e| {
                ResolverError::FallbackFailed(format!("yt-dlp not available on PATH ({e})"))
            })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(ResolverError::FallbackFailed(
                stderr.trim().chars().take(200).collect(),
            ));
        }

        let info: Value = serde_json::from_slice(&output.stdout)
            .map_err(|e| ResolverError::FallbackFailed(format!("invalid yt-dlp JSON: {e}")))?;

        let stream_url = info
            .get("url")
            .and_then(Value::as_str)
            .ok_or_else(|| ResolverError::FallbackFailed("yt-dlp returned no stream url".into()))?
            .to_string();

        let acodec = info
            .get("acodec")
            .and_then(Value::as_str)
            .unwrap_or("mp4a.40.2");
        let ext = info.get("ext").and_then(Value::as_str).unwrap_or("m4a");
        let mime_type = format!("audio/{ext}; codecs=\"{acodec}\"");
        let codec = match detect_codec(&mime_type) {
            AudioCodec::Unknown => AudioCodec::Aac,
            c => c,
        };

        let bitrate_bps = info
            .get("abr")
            .and_then(Value::as_f64)
            .map(|kbps| (kbps * 1000.0) as u32)
            .unwrap_or(128_000);
        let sample_rate_hz = info.get("asr").and_then(Value::as_u64).unwrap_or(44_100) as u32;
        let channels = info
            .get("audio_channels")
            .and_then(Value::as_u64)
            .unwrap_or(2) as u16;
        let content_length = info.get("filesize").and_then(Value::as_u64);
        let duration_ms = info
            .get("duration")
            .and_then(Value::as_f64)
            .map(|s| (s * 1000.0) as u64);
        let expires_at_epoch = extract_expire_timestamp(&stream_url);

        Ok(ResolvedStream {
            video_id: video_id.to_string(),
            url: stream_url,
            mime_type,
            codec,
            itag: info
                .get("format_id")
                .and_then(Value::as_str)
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(0),
            bitrate_bps,
            sample_rate_hz,
            bit_depth: None,
            channels,
            content_length,
            duration_ms,
            local_file_path: None,
            loudness_db: None,
            expires_at_epoch,
            playback_tracking_url: None,
            watchtime_tracking_url: None,
            resolver_source: "yt-dlp".to_string(),
        })
    }
}
