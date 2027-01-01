use std::collections::HashMap;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use gt_auth::build_innertube_headers;
use gt_core::{AudioCodec, AudioQuality, AuthSession, ResolvedStream};
use parking_lot::RwLock;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, USER_AGENT};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

use crate::{ResolverError, StreamResolver};

const PLAYER_ENDPOINT_WWW: &str = "https://www.youtube.com/youtubei/v1/player?prettyPrint=false";
const PLAYER_ENDPOINT_MUSIC: &str =
    "https://music.youtube.com/youtubei/v1/player?prettyPrint=false";

/// Consecutive failures before a client profile enters soft cooldown (deprioritized behind healthy clients).
const COOLDOWN_FAILURE_THRESHOLD: u32 = 3;
/// Duration of soft cooldown when a client profile repeatedly fails.
const CLIENT_COOLDOWN_SECS: u64 = 90;

#[derive(Clone, Copy)]
struct PlayerClientProfile {
    label: &'static str,
    endpoint: &'static str,
    client_name: &'static str,
    client_id: &'static str,
    client_version: &'static str,
    user_agent: &'static str,
    device_make: Option<&'static str>,
    device_model: Option<&'static str>,
    os_name: Option<&'static str>,
    os_version: Option<&'static str>,
    embed_url: Option<&'static str>,
    use_auth: bool,
}

const CLIENT_CHAIN: [PlayerClientProfile; 6] = [
    // 1. Primary: IOS_PRODUCER returns unrestricted full-file direct AAC/M4A URLs (200 OK past 1 MiB,
    //    zero PO-token cutoff, zero JS cipher required, works both signed-in and in guest mode).
    PlayerClientProfile {
        label: "InnerTube/IOS_PRODUCER",
        endpoint: PLAYER_ENDPOINT_WWW,
        client_name: "IOS_PRODUCER",
        client_id: "92",
        client_version: "0.147.945",
        user_agent: "com.google.ios.youtubeproducer/0.147.945 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)",
        device_make: Some("Apple"),
        device_model: Some("iPhone16,2"),
        os_name: Some("iPhone"),
        os_version: Some("18.3.2.22D82"),
        embed_url: None,
        use_auth: false,
    },
    // 2. ANDROID_VR: Quest 3 YouTube Music client with direct non-ciphered audio streams.
    PlayerClientProfile {
        label: "InnerTube/ANDROID_VR",
        endpoint: PLAYER_ENDPOINT_MUSIC,
        client_name: "ANDROID_VR",
        client_id: "28",
        client_version: "1.60.19",
        user_agent: "com.google.android.apps.youtube.vr.oculus/1.60.19 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip",
        device_make: Some("Oculus"),
        device_model: Some("Quest 3"),
        os_name: Some("Android"),
        os_version: Some("12L"),
        embed_url: None,
        use_auth: false,
    },
    // 3. TVHTML5_SIMPLY_EMBEDDED_PLAYER: Resilient embedded TV client that bypasses many mobile/web challenges.
    PlayerClientProfile {
        label: "InnerTube/TV_EMBED",
        endpoint: PLAYER_ENDPOINT_WWW,
        client_name: "TVHTML5_SIMPLY_EMBEDDED_PLAYER",
        client_id: "85",
        client_version: "2.0",
        user_agent: "Mozilla/5.0 (SMART-TV; Linux; Tizen 6.5) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 TV Safari/537.36",
        device_make: None,
        device_model: None,
        os_name: None,
        os_version: None,
        embed_url: Some("https://music.youtube.com/"),
        use_auth: false,
    },
    // 4. ANDROID_MUSIC: Native YouTube Music mobile client (auth-capable when signed in).
    PlayerClientProfile {
        label: "InnerTube/ANDROID_MUSIC",
        endpoint: PLAYER_ENDPOINT_MUSIC,
        client_name: "ANDROID_MUSIC",
        client_id: "21",
        client_version: "7.27.52",
        user_agent: "com.google.android.apps.youtube.music/7.27.52 (Linux; U; Android 14; Pixel 8 Pro Build/AP2A.240805.005) gzip",
        device_make: Some("Google"),
        device_model: Some("Pixel 8 Pro"),
        os_name: Some("Android"),
        os_version: Some("14"),
        embed_url: None,
        use_auth: true,
    },
    // 5. IOS: Standard YouTube iOS client fallback.
    PlayerClientProfile {
        label: "InnerTube/IOS",
        endpoint: PLAYER_ENDPOINT_WWW,
        client_name: "IOS",
        client_id: "5",
        client_version: "21.26.4",
        user_agent: "com.google.ios.youtube/21.26.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)",
        device_make: Some("Apple"),
        device_model: Some("iPhone16,2"),
        os_name: Some("iPhone"),
        os_version: Some("18.3.2.22D82"),
        embed_url: None,
        use_auth: false,
    },
    // 6. WEB_REMIX: Authenticated desktop YouTube Music web client (uses SAPISIDHASH cookies).
    PlayerClientProfile {
        label: "InnerTube/WEB_REMIX",
        endpoint: PLAYER_ENDPOINT_MUSIC,
        client_name: "WEB_REMIX",
        client_id: "67",
        client_version: "1.20260707.12.00",
        user_agent: gt_auth::sapisid::DESKTOP_USER_AGENT,
        device_make: None,
        device_model: None,
        os_name: None,
        os_version: None,
        embed_url: None,
        use_auth: true,
    },
];

/// Returns a User-Agent matching the YouTube InnerTube client that signed `url`.
/// Shared by `gt-resolver`, `gt-audio`, `gt-local`, and `gt-cast` so Google CDN edge nodes
/// accept byte-range fetches without `403 Forbidden` mismatches.
pub fn matching_user_agent(url: &str) -> &'static str {
    if url.contains("c=IOS_PRODUCER") {
        "com.google.ios.youtubeproducer/0.147.945 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)"
    } else if url.contains("c=ANDROID_VR") {
        "com.google.android.apps.youtube.vr.oculus/1.60.19 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip"
    } else if url.contains("c=ANDROID_MUSIC") {
        "com.google.android.apps.youtube.music/7.27.52 (Linux; U; Android 14; Pixel 8 Pro Build/AP2A.240805.005) gzip"
    } else if url.contains("c=TVHTML5_SIMPLY_EMBEDDED_PLAYER") {
        "Mozilla/5.0 (SMART-TV; Linux; Tizen 6.5) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 TV Safari/537.36"
    } else if url.contains("c=IOS") {
        "com.google.ios.youtube/21.26.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)"
    } else {
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/133.0.0.0 Safari/537.36"
    }
}

/// Snapshot of a single InnerTube player client's runtime reliability metrics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientHealthSnapshot {
    pub label: String,
    pub successes: u64,
    pub failures: u64,
    pub consecutive_failures: u32,
    pub in_cooldown: bool,
    pub last_latency_ms: Option<u64>,
    pub last_error: Option<String>,
}

#[derive(Debug, Default, Clone)]
struct ClientHealthEntry {
    successes: u64,
    failures: u64,
    consecutive_failures: u32,
    cooldown_until: Option<Instant>,
    last_latency_ms: Option<u64>,
    last_error: Option<String>,
}

/// Pure-Rust multi-client InnerTube `/player` stream resolver with `visitorData` caching
/// and per-client adaptive cooldown tracking.
pub struct InnerTubePlayerResolver {
    http: reqwest::Client,
    /// Optional local/mock endpoint override for deterministic HTTP fallback integration testing.
    endpoint_override: Option<String>,
    visitor_data: RwLock<Option<String>>,
    health: RwLock<HashMap<&'static str, ClientHealthEntry>>,
}

impl InnerTubePlayerResolver {
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            http,
            endpoint_override: None,
            visitor_data: RwLock::new(None),
            health: RwLock::new(HashMap::new()),
        }
    }

    /// Creates a resolver whose InnerTube POST requests are directed to `endpoint_url`
    /// (used for deterministic mock-server fallback & resilience testing).
    pub fn with_endpoint_override(http: reqwest::Client, endpoint_url: impl Into<String>) -> Self {
        Self {
            http,
            endpoint_override: Some(endpoint_url.into()),
            visitor_data: RwLock::new(None),
            health: RwLock::new(HashMap::new()),
        }
    }

    /// Returns per-client success/failure/cooldown telemetry for diagnostics dashboards.
    pub fn client_health_snapshots(&self) -> Vec<ClientHealthSnapshot> {
        let now = Instant::now();
        let guard = self.health.read();
        CLIENT_CHAIN
            .iter()
            .map(|p| {
                let entry = guard.get(p.label).cloned().unwrap_or_default();
                let in_cooldown = entry.cooldown_until.is_some_and(|until| until > now);
                ClientHealthSnapshot {
                    label: p.label.to_string(),
                    successes: entry.successes,
                    failures: entry.failures,
                    consecutive_failures: entry.consecutive_failures,
                    in_cooldown,
                    last_latency_ms: entry.last_latency_ms,
                    last_error: entry.last_error,
                }
            })
            .collect()
    }

    /// Marks the client identified by `resolver_source` as degraded after a stream edge failure
    /// (such as HTTP `403` / `410` or non-audio HTML response) so an immediate retry prefers another client.
    pub fn record_stream_edge_failure(&self, resolver_source: &str, reason: &str) {
        let Some(profile) = CLIENT_CHAIN.iter().find(|p| p.label == resolver_source) else {
            return;
        };
        let mut guard = self.health.write();
        let entry = guard.entry(profile.label).or_default();
        entry.failures += 1;
        entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
        entry.last_error = Some(reason.to_string());
        // Edge-level 403/410 rejection immediately triggers a brief cooldown so retry switches client!
        entry.cooldown_until = Some(Instant::now() + Duration::from_secs(CLIENT_COOLDOWN_SECS));
    }

    /// Returns the currently cached YouTube `visitorData` token (if captured from InnerTube).
    pub fn cached_visitor_data(&self) -> Option<String> {
        self.visitor_data.read().clone()
    }

    fn record_attempt_success(&self, label: &'static str, latency_ms: u64) {
        let mut guard = self.health.write();
        let entry = guard.entry(label).or_default();
        entry.successes += 1;
        entry.consecutive_failures = 0;
        entry.cooldown_until = None;
        entry.last_latency_ms = Some(latency_ms);
        entry.last_error = None;
    }

    fn record_attempt_failure(&self, label: &'static str, latency_ms: u64, err: &str) {
        let mut guard = self.health.write();
        let entry = guard.entry(label).or_default();
        entry.failures += 1;
        entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
        entry.last_latency_ms = Some(latency_ms);
        entry.last_error = Some(err.to_string());
        if entry.consecutive_failures >= COOLDOWN_FAILURE_THRESHOLD {
            entry.cooldown_until = Some(Instant::now() + Duration::from_secs(CLIENT_COOLDOWN_SECS));
        }
    }

    fn ordered_client_indices(&self, has_session: bool) -> Vec<usize> {
        // Base preference order:
        // Signed-in: IOS_PRODUCER -> ANDROID_VR -> ANDROID_MUSIC -> TV_EMBED -> WEB_REMIX -> IOS
        // Guest:     IOS_PRODUCER -> ANDROID_VR -> TV_EMBED -> IOS -> ANDROID_MUSIC -> WEB_REMIX
        let base: [usize; 6] = if has_session {
            [0, 1, 3, 2, 5, 4]
        } else {
            [0, 1, 2, 4, 3, 5]
        };

        let now = Instant::now();
        let guard = self.health.read();
        let mut healthy = Vec::with_capacity(base.len());
        let mut cooled = Vec::new();
        for idx in base {
            let label = CLIENT_CHAIN[idx].label;
            let in_cd = guard
                .get(label)
                .and_then(|e| e.cooldown_until)
                .is_some_and(|until| until > now);
            if in_cd {
                cooled.push(idx);
            } else {
                healthy.push(idx);
            }
        }
        healthy.extend(cooled);
        healthy
    }

    async fn try_client(
        &self,
        profile: PlayerClientProfile,
        video_id: &str,
        quality: AudioQuality,
        session: Option<&AuthSession>,
    ) -> Result<ResolvedStream, ResolverError> {
        let mut headers = if profile.use_auth
            && let Some(sess) = session
            && let Ok(h) = build_innertube_headers(sess)
        {
            h
        } else {
            HeaderMap::new()
        };

        headers.insert(USER_AGENT, HeaderValue::from_static(profile.user_agent));
        headers.insert(
            HeaderName::from_static("x-youtube-client-name"),
            HeaderValue::from_static(profile.client_id),
        );
        headers.insert(
            HeaderName::from_static("x-youtube-client-version"),
            HeaderValue::from_static(profile.client_version),
        );

        let cached_vd = self.visitor_data.read().clone();
        if let Some(ref vd) = cached_vd
            && let Ok(hv) = HeaderValue::from_str(vd)
        {
            headers.insert(HeaderName::from_static("x-goog-visitor-id"), hv);
        }

        let mut client_obj = serde_json::Map::new();
        client_obj.insert("clientName".into(), json!(profile.client_name));
        client_obj.insert("clientVersion".into(), json!(profile.client_version));
        client_obj.insert("hl".into(), json!("en"));
        client_obj.insert("gl".into(), json!("US"));
        if let Some(ref vd) = cached_vd {
            client_obj.insert("visitorData".into(), json!(vd));
        }
        if let Some(make) = profile.device_make {
            client_obj.insert("deviceMake".into(), json!(make));
        }
        if let Some(model) = profile.device_model {
            client_obj.insert("deviceModel".into(), json!(model));
        }
        if let Some(os) = profile.os_name {
            client_obj.insert("osName".into(), json!(os));
        }
        if let Some(os_ver) = profile.os_version {
            client_obj.insert("osVersion".into(), json!(os_ver));
        }

        let mut context_obj = serde_json::Map::new();
        context_obj.insert("client".into(), Value::Object(client_obj));
        if let Some(embed) = profile.embed_url {
            context_obj.insert("thirdParty".into(), json!({ "embedUrl": embed }));
        }

        let body = json!({
            "videoId": video_id,
            "contentCheckOk": true,
            "racyCheckOk": true,
            "context": Value::Object(context_obj)
        });

        let endpoint = self
            .endpoint_override
            .as_deref()
            .unwrap_or(profile.endpoint);

        let resp = self
            .http
            .post(endpoint)
            .headers(headers)
            .timeout(Duration::from_secs(12))
            .json(&body)
            .send()
            .await?;

        if !resp.status().is_success() {
            return Err(ResolverError::Unplayable(format!(
                "{} returned HTTP {}",
                profile.label,
                resp.status()
            )));
        }

        let payload: Value = resp.json().await?;
        if let Some(vd) = payload
            .pointer("/responseContext/visitorData")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            *self.visitor_data.write() = Some(vd.to_string());
        }

        parse_player_response(video_id, quality, profile.label, &payload)
    }
}

#[async_trait]
impl StreamResolver for InnerTubePlayerResolver {
    fn name(&self) -> &'static str {
        "InnerTubePlayer"
    }

    async fn resolve_audio(
        &self,
        video_id: &str,
        quality: AudioQuality,
        session: Option<&AuthSession>,
    ) -> Result<ResolvedStream, ResolverError> {
        let order = self.ordered_client_indices(session.is_some());
        let mut attempts: Vec<String> = Vec::with_capacity(order.len());
        let mut first_meaningful_err: Option<ResolverError> = None;

        for idx in order {
            let profile = CLIENT_CHAIN[idx];
            let started = Instant::now();
            match self.try_client(profile, video_id, quality, session).await {
                Ok(stream) => {
                    self.record_attempt_success(
                        profile.label,
                        started.elapsed().as_millis() as u64,
                    );
                    return Ok(stream);
                }
                Err(err) => {
                    let ms = started.elapsed().as_millis() as u64;
                    let msg = err.to_string();
                    self.record_attempt_failure(profile.label, ms, &msg);
                    attempts.push(format!("{}: {msg}", profile.label));
                    if first_meaningful_err.is_none() {
                        first_meaningful_err = Some(err);
                    }
                }
            }
        }

        if let Some(primary) = first_meaningful_err {
            return Err(ResolverError::Unplayable(format!(
                "{primary} [tried {} clients: {}]",
                attempts.len(),
                attempts.join("; ")
            )));
        }

        Err(ResolverError::NoPlayableFormat {
            video_id: video_id.to_string(),
        })
    }
}

/// Parses a `/youtubei/v1/player` JSON response and selects the best playable audio format.
pub fn parse_player_response(
    video_id: &str,
    quality: AudioQuality,
    resolver_source: &str,
    root: &Value,
) -> Result<ResolvedStream, ResolverError> {
    if let Some(status) = root
        .pointer("/playabilityStatus/status")
        .and_then(Value::as_str)
        && status != "OK"
    {
        let reason = root
            .pointer("/playabilityStatus/reason")
            .and_then(Value::as_str)
            .unwrap_or(status);
        return Err(ResolverError::Unplayable(format!("{status}: {reason}")));
    }

    let loudness_db = root
        .pointer("/playerConfig/audioConfig/loudnessDb")
        .and_then(Value::as_f64)
        .map(|v| v as f32);

    let playback_tracking_url = root
        .pointer("/playbackTracking/videostatsPlaybackUrl/baseUrl")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let watchtime_tracking_url = root
        .pointer("/playbackTracking/videostatsWatchtimeUrl/baseUrl")
        .and_then(Value::as_str)
        .map(ToString::to_string);

    let mut candidates = Vec::new();
    for list_path in ["/streamingData/adaptiveFormats", "/streamingData/formats"] {
        if let Some(formats) = root.pointer(list_path).and_then(Value::as_array) {
            for fmt in formats {
                if let Some(parsed) = parse_format_candidate(fmt) {
                    candidates.push(parsed);
                }
            }
        }
    }

    let chosen =
        select_best_format(candidates, quality).ok_or_else(|| ResolverError::NoPlayableFormat {
            video_id: video_id.to_string(),
        })?;

    let expires_at_epoch = extract_expire_timestamp(&chosen.url);

    Ok(ResolvedStream {
        video_id: video_id.to_string(),
        url: chosen.url,
        mime_type: chosen.mime_type,
        codec: chosen.codec,
        itag: chosen.itag,
        bitrate_bps: chosen.bitrate_bps,
        sample_rate_hz: chosen.sample_rate_hz,
        bit_depth: None,
        channels: chosen.channels,
        content_length: chosen.content_length,
        duration_ms: chosen.duration_ms,
        local_file_path: None,
        loudness_db,
        expires_at_epoch,
        playback_tracking_url,
        watchtime_tracking_url,
        resolver_source: resolver_source.to_string(),
    })
}

#[derive(Debug, Clone)]
struct FormatCandidate {
    url: String,
    mime_type: String,
    codec: AudioCodec,
    itag: u32,
    bitrate_bps: u32,
    sample_rate_hz: u32,
    channels: u16,
    content_length: Option<u64>,
    duration_ms: Option<u64>,
    is_audio_only: bool,
}

fn parse_format_candidate(node: &Value) -> Option<FormatCandidate> {
    let mime_type = node.get("mimeType").and_then(Value::as_str)?.to_string();
    let is_audio_only = mime_type.starts_with("audio/");
    if !is_audio_only && !mime_type.contains("mp4a") {
        return None;
    }

    // Direct URL only (ciphered-only formats are skipped so fallback resolvers can take over cleanly).
    let url = node.get("url").and_then(Value::as_str)?.to_string();
    if url.is_empty() {
        return None;
    }

    let codec = detect_codec(&mime_type);
    let itag = node.get("itag").and_then(Value::as_u64).unwrap_or(0) as u32;
    let bitrate_bps = node
        .get("averageBitrate")
        .or_else(|| node.get("bitrate"))
        .and_then(Value::as_u64)
        .unwrap_or(128_000) as u32;
    let sample_rate_hz = node
        .get("audioSampleRate")
        .and_then(parse_json_u64)
        .unwrap_or(44_100) as u32;
    let channels = node
        .get("audioChannels")
        .and_then(Value::as_u64)
        .unwrap_or(2) as u16;
    let content_length = node.get("contentLength").and_then(parse_json_u64);
    let duration_ms = node.get("approxDurationMs").and_then(parse_json_u64);

    Some(FormatCandidate {
        url,
        mime_type,
        codec,
        itag,
        bitrate_bps,
        sample_rate_hz,
        channels,
        content_length,
        duration_ms,
        is_audio_only,
    })
}

fn select_best_format(
    candidates: Vec<FormatCandidate>,
    quality: AudioQuality,
) -> Option<FormatCandidate> {
    // Prefer Symphonia pure-Rust native codecs (AAC in MP4/M4A, Vorbis, FLAC, MP3)
    // so playback works identically on Windows, Linux, and macOS with zero C dependencies.
    let natively_decodable = |c: &FormatCandidate| {
        matches!(
            c.codec,
            AudioCodec::Aac
                | AudioCodec::Flac
                | AudioCodec::Alac
                | AudioCodec::Mp3
                | AudioCodec::Vorbis
        )
    };

    let mut pool: Vec<FormatCandidate> = candidates
        .into_iter()
        .filter(|c| c.is_audio_only && natively_decodable(c))
        .collect();

    if pool.is_empty() {
        return None;
    }

    pool.sort_by_key(|c| c.bitrate_bps);

    match quality {
        AudioQuality::High => pool.pop(),
        AudioQuality::Low => Some(pool.remove(0)),
        AudioQuality::Medium => {
            // Pick closest to ~128 kbps
            pool.into_iter()
                .min_by_key(|c| c.bitrate_bps.abs_diff(128_000))
        }
    }
}

pub fn detect_codec(mime_type: &str) -> AudioCodec {
    let lower = mime_type.to_ascii_lowercase();
    if lower.contains("mp4a") {
        AudioCodec::Aac
    } else if lower.contains("opus") {
        AudioCodec::Opus
    } else if lower.contains("vorbis") {
        AudioCodec::Vorbis
    } else if lower.contains("flac") {
        AudioCodec::Flac
    } else if lower.contains("alac") {
        AudioCodec::Alac
    } else if lower.contains("mpeg") || lower.contains("mp3") {
        AudioCodec::Mp3
    } else {
        AudioCodec::Unknown
    }
}

pub fn extract_expire_timestamp(stream_url: &str) -> Option<i64> {
    let parsed = Url::parse(stream_url).ok()?;
    parsed
        .query_pairs()
        .find(|(k, _)| k == "expire")
        .and_then(|(_, v)| v.parse::<i64>().ok())
}

fn parse_json_u64(v: &Value) -> Option<u64> {
    v.as_u64()
        .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    #[test]
    fn selects_quality_tier_and_extracts_loudness_and_expiry() {
        let fixture = json!({
            "playabilityStatus": { "status": "OK" },
            "playerConfig": {
                "audioConfig": { "loudnessDb": 2.4 }
            },
            "playbackTracking": {
                "videostatsPlaybackUrl": { "baseUrl": "https://music.youtube.com/api/stats/playback?ei=abc" }
            },
            "streamingData": {
                "adaptiveFormats": [
                    {
                        "itag": 139,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=139&expire=1900000000",
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.5\"",
                        "averageBitrate": 48000,
                        "audioSampleRate": "22050",
                        "audioChannels": 2,
                        "contentLength": "950000",
                        "approxDurationMs": "212000"
                    },
                    {
                        "itag": 140,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=140&expire=1900000000",
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "averageBitrate": 129000,
                        "audioSampleRate": "44100",
                        "audioChannels": 2,
                        "contentLength": "3450000",
                        "approxDurationMs": "212000"
                    },
                    {
                        "itag": 141,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=141&expire=1900000000",
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "averageBitrate": 256000,
                        "audioSampleRate": "44100",
                        "audioChannels": 2,
                        "contentLength": "6850000",
                        "approxDurationMs": "212000"
                    },
                    {
                        "itag": 251,
                        "url": "https://rr1.googlevideo.com/videoplayback?itag=251&expire=1900000000",
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "averageBitrate": 160000,
                        "audioSampleRate": "48000",
                        "audioChannels": 2
                    }
                ]
            }
        });

        let high = parse_player_response("vid1", AudioQuality::High, "test", &fixture)
            .expect("resolve high");
        assert_eq!(high.itag, 141);
        assert_eq!(high.codec, AudioCodec::Aac);
        assert_eq!(high.sample_rate_hz, 44_100);
        assert_eq!(high.expires_at_epoch, Some(1_900_000_000));
        assert_eq!(high.loudness_db, Some(2.4));
        assert!(high.loudness_gain() < 1.0);
        assert!(high.playback_tracking_url.is_some());

        let med = parse_player_response("vid1", AudioQuality::Medium, "test", &fixture)
            .expect("resolve medium");
        assert_eq!(med.itag, 140);

        let low = parse_player_response("vid1", AudioQuality::Low, "test", &fixture)
            .expect("resolve low");
        assert_eq!(low.itag, 139);
    }

    #[tokio::test]
    async fn fallback_chain_recovers_from_login_required_captures_visitor_data_and_cools_down() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen_clients = Arc::new(RwLock::new(Vec::<(String, Option<String>)>::new()));
        let seen_bg = Arc::clone(&seen_clients);

        let server = tokio::spawn(async move {
            for _ in 0..16 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let seen_c = Arc::clone(&seen_bg);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let visitor = req.lines().find_map(|l| {
                        let lo = l.to_ascii_lowercase();
                        lo.strip_prefix("x-goog-visitor-id:")
                            .map(|_| l.split_once(':').unwrap().1.trim().to_string())
                    });
                    let body_str = req.split("\r\n\r\n").nth(1).unwrap_or("{}");
                    let body: Value = serde_json::from_str(body_str).unwrap_or(json!({}));
                    let cname = body
                        .pointer("/context/client/clientName")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    seen_c.write().push((cname.clone(), visitor));

                    let resp_json = match cname.as_str() {
                        "IOS_PRODUCER" => json!({
                            "responseContext": { "visitorData": "CgtWT19URVNUX1ZEXzAx" },
                            "playabilityStatus": {
                                "status": "LOGIN_REQUIRED",
                                "reason": "Sign in to confirm you're not a bot"
                            }
                        }),
                        "ANDROID_VR" => json!({
                            "playabilityStatus": { "status": "OK" },
                            "streamingData": {
                                "adaptiveFormats": [{
                                    "itag": 140,
                                    "signatureCipher": "s=encrypted_only",
                                    "mimeType": "audio/mp4; codecs=\"mp4a.40.2\""
                                }]
                            }
                        }),
                        _ => json!({
                            "responseContext": { "visitorData": "CgtWT19URVNUX1ZEXzAx" },
                            "playabilityStatus": { "status": "OK" },
                            "streamingData": {
                                "adaptiveFormats": [{
                                    "itag": 140,
                                    "url": "https://rr1.googlevideo.com/videoplayback?itag=140&c=TVHTML5_SIMPLY_EMBEDDED_PLAYER&expire=1950000000",
                                    "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                                    "averageBitrate": 128000,
                                    "audioSampleRate": "44100",
                                    "audioChannels": 2
                                }]
                            }
                        }),
                    };
                    let body_bytes = resp_json.to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body_bytes.len(),
                        body_bytes
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let resolver = InnerTubePlayerResolver::with_endpoint_override(
            reqwest::Client::new(),
            format!("http://{addr}/youtubei/v1/player"),
        );

        // 1st resolution: IOS_PRODUCER returns LOGIN_REQUIRED (captures visitorData),
        // ANDROID_VR returns cipher-only -> TV_EMBED succeeds!
        let s1 = resolver
            .resolve_audio("testvid", AudioQuality::High, None)
            .await
            .expect("fallback should succeed via TV_EMBED");
        assert_eq!(s1.resolver_source, "InnerTube/TV_EMBED");
        assert_eq!(
            resolver.cached_visitor_data().as_deref(),
            Some("CgtWT19URVNUX1ZEXzAx")
        );

        // Trigger 2 more failures on IOS_PRODUCER + ANDROID_VR so both hit soft cooldown (threshold=3)
        let _ = resolver
            .resolve_audio("testvid2", AudioQuality::High, None)
            .await
            .expect("2nd resolve");
        let _ = resolver
            .resolve_audio("testvid3", AudioQuality::High, None)
            .await
            .expect("3rd resolve");

        let count_before_4th = seen_clients.read().len();
        let s4 = resolver
            .resolve_audio("testvid4", AudioQuality::High, None)
            .await
            .expect("4th resolve");
        assert_eq!(s4.resolver_source, "InnerTube/TV_EMBED");

        // On the 4th request, TV_EMBED must be tried FIRST (only 1 HTTP request!) and carry visitorData!
        let log = seen_clients.read().clone();
        assert_eq!(log.len(), count_before_4th + 1);
        assert_eq!(log.last().unwrap().0, "TVHTML5_SIMPLY_EMBEDDED_PLAYER");
        assert_eq!(
            log.last().unwrap().1.as_deref(),
            Some("CgtWT19URVNUX1ZEXzAx")
        );

        let snapshots = resolver.client_health_snapshots();
        let ios_snap = snapshots
            .iter()
            .find(|s| s.label == "InnerTube/IOS_PRODUCER")
            .unwrap();
        assert!(ios_snap.in_cooldown);
        assert_eq!(ios_snap.consecutive_failures, 3);

        server.abort();
    }
}
