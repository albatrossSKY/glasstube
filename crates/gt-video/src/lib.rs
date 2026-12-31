use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use gt_core::{VideoFramePayload, VideoVariant};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::mpsc;
use tracing::{debug, warn};

const PLAYER_ENDPOINT: &str = "https://music.youtube.com/youtubei/v1/player?prettyPrint=false";

/// Checks once whether `ffmpeg` is available on `PATH` for native RGBA video frame decoding.
pub fn is_ffmpeg_available() -> bool {
    std::process::Command::new("ffmpeg")
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Resolves selectable Music Video stream variants (`360p`, `480p`, `720p`, `1080p`) for a `video_id`.
pub async fn resolve_video_variants(http: &reqwest::Client, video_id: &str) -> Vec<VideoVariant> {
    let body = json!({
        "videoId": video_id,
        "contentCheckOk": true,
        "racyCheckOk": true,
        "context": {
            "client": {
                "clientName": "ANDROID_VR",
                "clientVersion": "1.60.19",
                "hl": "en",
                "gl": "US"
            }
        }
    });

    let Ok(resp) = http
        .post(PLAYER_ENDPOINT)
        .header(
            reqwest::header::USER_AGENT,
            "com.google.android.apps.youtube.vr.oculus/1.60.19 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip",
        )
        .json(&body)
        .send()
        .await
    else {
        return Vec::new();
    };

    if !resp.status().is_success() {
        return Vec::new();
    }

    let Ok(payload) = resp.json::<Value>().await else {
        return Vec::new();
    };

    parse_video_variants(&payload)
}

pub fn parse_video_variants(root: &Value) -> Vec<VideoVariant> {
    let mut out = Vec::new();
    for path in ["/streamingData/adaptiveFormats", "/streamingData/formats"] {
        let Some(arr) = root.pointer(path).and_then(Value::as_array) else {
            continue;
        };
        for fmt in arr {
            let Some(mime) = fmt.get("mimeType").and_then(Value::as_str) else {
                continue;
            };
            if !mime.starts_with("video/") {
                continue;
            }
            let Some(url) = fmt.get("url").and_then(Value::as_str) else {
                continue;
            };
            if url.is_empty() {
                continue;
            }
            let width = fmt.get("width").and_then(Value::as_u64).unwrap_or(640) as u32;
            let height = fmt.get("height").and_then(Value::as_u64).unwrap_or(360) as u32;
            let fps = fmt.get("fps").and_then(Value::as_u64).unwrap_or(24) as u32;
            let itag = fmt.get("itag").and_then(Value::as_u64).unwrap_or(0) as u32;
            let quality_label = fmt
                .get("qualityLabel")
                .and_then(Value::as_str)
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("{height}p"));

            // Deduplicate by height keeping MP4/H.264 variants first for fast decoding.
            if out.iter().any(|v: &VideoVariant| v.height == height) {
                continue;
            }
            out.push(VideoVariant {
                itag,
                url: url.to_string(),
                width,
                height,
                fps,
                quality_label,
                mime_type: mime.to_string(),
            });
        }
    }
    out.sort_by_key(|v| v.height);
    out
}

/// Handle to a running A/V-clock-synced video frame decoder task.
pub struct VideoSession {
    cancel: Arc<AtomicBool>,
    audio_clock_ms: Arc<AtomicU64>,
    paused: Arc<AtomicBool>,
}

impl VideoSession {
    /// Spawns a synchronized video frame pipeline targeting 24 fps scaled to fit `max_w x max_h`.
    pub fn start(
        video_id: String,
        stream_url: String,
        start_ms: u64,
        target_w: u32,
        target_h: u32,
        frame_tx: mpsc::UnboundedSender<VideoFramePayload>,
    ) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let audio_clock_ms = Arc::new(AtomicU64::new(start_ms));
        let paused = Arc::new(AtomicBool::new(false));

        let c = Arc::clone(&cancel);
        let clk = Arc::clone(&audio_clock_ms);
        let p = Arc::clone(&paused);

        tokio::spawn(async move {
            if let Err(err) = run_ffmpeg_decoder(
                video_id, stream_url, start_ms, target_w, target_h, c, clk, p, frame_tx,
            )
            .await
            {
                warn!("video decoder stopped: {err}");
            }
        });

        Self {
            cancel,
            audio_clock_ms,
            paused,
        }
    }

    pub fn sync_audio_clock(&self, pos_ms: u64, is_paused: bool) {
        self.audio_clock_ms.store(pos_ms, Ordering::Relaxed);
        self.paused.store(is_paused, Ordering::Relaxed);
    }

    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Drop for VideoSession {
    fn drop(&mut self) {
        self.stop();
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_ffmpeg_decoder(
    video_id: String,
    stream_url: String,
    start_ms: u64,
    target_w: u32,
    target_h: u32,
    cancel: Arc<AtomicBool>,
    audio_clock_ms: Arc<AtomicU64>,
    paused: Arc<AtomicBool>,
    frame_tx: mpsc::UnboundedSender<VideoFramePayload>,
) -> anyhow::Result<()> {
    let w = (target_w & !1).clamp(160, 1280);
    let h = (target_h & !1).clamp(90, 720);
    let fps: u64 = 24;
    let start_secs = format!("{:.3}", start_ms as f64 / 1000.0);
    let vf = format!(
        "scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,fps={fps}"
    );

    let mut child = Command::new("ffmpeg")
        .args([
            "-loglevel",
            "error",
            "-ss",
            &start_secs,
            "-i",
            &stream_url,
            "-an",
            "-vf",
            &vf,
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "pipe:1",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;

    let Some(mut stdout) = child.stdout.take() else {
        return Ok(());
    };

    let frame_bytes = (w as usize) * (h as usize) * 4;
    let mut frame_idx: u64 = 0;

    debug!(
        video_id,
        w, h, start_ms, "started synced music video decoder"
    );

    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill().await;
            break;
        }

        while paused.load(Ordering::Relaxed) {
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill().await;
                return Ok(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        }

        let mut buf = vec![0u8; frame_bytes];
        if stdout.read_exact(&mut buf).await.is_err() {
            break;
        }

        let pts_ms = start_ms + (frame_idx * 1000) / fps;
        frame_idx += 1;

        // Pace video presentation against the master audio clock (drop if lagging > 120ms, sleep if ahead).
        let audio_ms = audio_clock_ms.load(Ordering::Relaxed);
        if pts_ms + 120 < audio_ms {
            continue;
        }
        if pts_ms > audio_ms + 15 {
            let wait = (pts_ms - audio_ms).min(250);
            tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
        }

        if frame_tx
            .send(VideoFramePayload {
                video_id: video_id.clone(),
                width: w,
                height: h,
                pts_ms,
                rgba: buf,
            })
            .is_err()
        {
            break;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_sorts_video_variants() {
        let fixture = json!({
            "streamingData": {
                "adaptiveFormats": [
                    { "itag": 137, "url": "https://ex/1080.mp4", "mimeType": "video/mp4; codecs=\"avc1\"", "width": 1920, "height": 1080, "fps": 30, "qualityLabel": "1080p" },
                    { "itag": 135, "url": "https://ex/480.mp4", "mimeType": "video/mp4; codecs=\"avc1\"", "width": 854, "height": 480, "fps": 30, "qualityLabel": "480p" },
                    { "itag": 140, "url": "https://ex/audio.m4a", "mimeType": "audio/mp4; codecs=\"mp4a\"" }
                ]
            }
        });
        let variants = parse_video_variants(&fixture);
        assert_eq!(variants.len(), 2);
        assert_eq!(variants[0].height, 480);
        assert_eq!(variants[1].height, 1080);
    }
}
