use async_trait::async_trait;
use gt_auth::build_innertube_headers;
use gt_core::{AudioCodec, AudioQuality, AuthSession, ResolvedStream};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, USER_AGENT};
use serde_json::{Value, json};
use url::Url;

use crate::{ResolverError, StreamResolver};

const PLAYER_ENDPOINT_WWW: &str = "https://www.youtube.com/youtubei/v1/player?prettyPrint=false";
const PLAYER_ENDPOINT_MUSIC: &str =
    "https://music.youtube.com/youtubei/v1/player?prettyPrint=false";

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
    use_auth: bool,
}

const CLIENT_CHAIN: [PlayerClientProfile; 4] = [
    // Primary: IOS_PRODUCER returns unrestricted full-file direct AAC/M4A URLs (200 OK past 1 MiB,
    // zero PO-token cutoff, zero JS cipher required, works both signed-in and in guest mode).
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
        use_auth: false,
    },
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
        use_auth: false,
    },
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
        use_auth: false,
    },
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
        use_auth: true,
    },
];

/// Pure-Rust multi-client InnerTube `/player` stream resolver.
pub struct InnerTubePlayerResolver {
    http: reqwest::Client,
}

impl InnerTubePlayerResolver {
    pub fn new(http: reqwest::Client) -> Self {
        Self { http }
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
            let mut h = HeaderMap::new();
            h.insert(USER_AGENT, HeaderValue::from_static(profile.user_agent));
            h.insert(
                HeaderName::from_static("x-youtube-client-name"),
                HeaderValue::from_static(profile.client_id),
            );
            h.insert(
                HeaderName::from_static("x-youtube-client-version"),
                HeaderValue::from_static(profile.client_version),
            );
            h
        };
        // Ensure the profile UA is set for non-WEB clients.
        if !profile.use_auth {
            headers.insert(USER_AGENT, HeaderValue::from_static(profile.user_agent));
        }

        let mut client_obj = serde_json::Map::new();
        client_obj.insert("clientName".into(), json!(profile.client_name));
        client_obj.insert("clientVersion".into(), json!(profile.client_version));
        client_obj.insert("hl".into(), json!("en"));
        client_obj.insert("gl".into(), json!("US"));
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

        let body = json!({
            "videoId": video_id,
            "contentCheckOk": true,
            "racyCheckOk": true,
            "context": {
                "client": Value::Object(client_obj)
            }
        });

        let resp = self
            .http
            .post(profile.endpoint)
            .headers(headers)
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
        let mut last_err = ResolverError::NoPlayableFormat {
            video_id: video_id.to_string(),
        };

        // Try IOS_PRODUCER first (fast, unrestricted full-file direct AAC streams with zero 403s),
        // then fall back to ANDROID_VR, WEB_REMIX (if signed in), and IOS.
        let order: [usize; 4] = if session.is_some() {
            [0, 1, 3, 2]
        } else {
            [0, 1, 2, 3]
        };

        for idx in order {
            match self
                .try_client(CLIENT_CHAIN[idx], video_id, quality, session)
                .await
            {
                Ok(stream) => return Ok(stream),
                Err(err) => last_err = err,
            }
        }

        Err(last_err)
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
        return Err(ResolverError::Unplayable(reason.to_string()));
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
}
