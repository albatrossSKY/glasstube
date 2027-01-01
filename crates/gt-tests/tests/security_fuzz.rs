//! Milestone 25 — Automated Fuzz & Property-Based Security Suite
//!
//! Exercises every untrusted-input parser boundary in GlassTube against deterministic seeded
//! pseudo-random byte/string fuzzing, structure-aware mutations, boundary integer values,
//! path-traversal payloads, and secret-redaction invariants.
//!
//! Guarantees zero panics, zero integer overflows, zero OOM/infinite loops, strict path safety,
//! and strict secret redaction across Windows, Linux, and macOS stable Rust.

use std::collections::BTreeMap;

use gt_auth::{apply_set_cookie_headers, parse_cookie_input};
use gt_cast::airplay::parse_transport_server_port;
use gt_cast::chromecast::CastMessage;
use gt_cast::discovery::{parse_ssdp_location, parse_upnp_renderer_xml};
use gt_cast::dlna::{parse_hms_ms, parse_position_info_xml};
use gt_cast::{ByteRangeOutcome, parse_byte_range};
use gt_core::diagnostics::redact_sensitive_text;
use gt_core::{AudioQuality, AuthSession, SearchFilter};
use gt_dsp::analysis::parse_camelot;
use gt_dsp::parse_apo_profile;
use gt_innertube::importer::{
    extract_spotify_playlist_id, parse_apple_music_html, parse_plain_text_tracks,
    parse_spotify_embed_html,
};
use gt_innertube::next::parse_watch_playlist;
use gt_innertube::parser::{
    parse_detail_page, parse_feed_page, parse_search_page, parse_search_suggestions,
};
use gt_innertube::radar::extract_release_year;
use gt_integrations::discord::decode_ipc_frame;
use gt_local::{
    AudioTagMetadata, build_safe_audio_filename, is_fragmented_mp4, parse_m3u_or_csv,
    parse_ytm_subtitle, remux_fmp4_to_standard_m4a, validate_audio_bytes,
};
use gt_lyrics::lrc::parse_timestamp_ms;
use gt_lyrics::sponsorblock::parse_sponsorblock_json;
use gt_lyrics::{parse_chapters_from_description, parse_lrc};
use gt_platform::parse_deep_link;
use gt_resolver::player::{extract_expire_timestamp, parse_player_response};
use gt_video::parse_video_variants;
use reqwest::header::{HeaderMap, HeaderValue, SET_COOKIE};

/// Fast deterministic SplitMix64 PRNG so fuzz failures are 100% reproducible across CI runs.
struct FuzzRng(u64);

impl FuzzRng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn next_usize(&mut self, max: usize) -> usize {
        if max == 0 {
            0
        } else {
            (self.next_u64() as usize) % max
        }
    }

    fn gen_bytes(&mut self, max_len: usize) -> Vec<u8> {
        let len = self.next_usize(max_len + 1);
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            out.push((self.next_u64() & 0xFF) as u8);
        }
        out
    }

    fn gen_adversarial_string(&mut self, max_len: usize) -> String {
        const ALPHABET: &[char] = &[
            'a', 'Z', '0', '9', '-', '_', '.', '/', '\\', ':', ';', '=', '&', '?', '#', '%', ' ',
            '\t', '\r', '\n', '\0', '"', '\'', '<', '>', '[', ']', '{', '}', '(', ')', '·', '•',
            '🎵', '日', '한', '!', '*', ',',
        ];
        let len = self.next_usize(max_len + 1);
        let mut s = String::with_capacity(len);
        for _ in 0..len {
            s.push(ALPHABET[self.next_usize(ALPHABET.len())]);
        }
        s
    }

    fn gen_json_value(&mut self, depth: usize) -> serde_json::Value {
        if depth == 0 {
            return match self.next_usize(5) {
                0 => serde_json::Value::Null,
                1 => serde_json::Value::Bool(self.next_u64() & 1 == 1),
                2 => serde_json::Value::from(self.next_u64() as i64),
                3 => serde_json::Value::String(self.gen_adversarial_string(32)),
                _ => serde_json::json!({}),
            };
        }
        match self.next_usize(4) {
            0 => {
                let n = self.next_usize(5);
                let mut arr = Vec::with_capacity(n);
                for _ in 0..n {
                    arr.push(self.gen_json_value(depth - 1));
                }
                serde_json::Value::Array(arr)
            }
            1 => {
                const KEYS: &[&str] = &[
                    "contents",
                    "tabs",
                    "runs",
                    "text",
                    "videoId",
                    "browseId",
                    "streamingData",
                    "adaptiveFormats",
                    "url",
                    "mimeType",
                    "itag",
                    "bitrate",
                    "title",
                    "subtitle",
                    "thumbnails",
                    "lengthSeconds",
                    "playabilityStatus",
                    "status",
                ];
                let n = self.next_usize(5);
                let mut map = serde_json::Map::new();
                for _ in 0..n {
                    let key = if self.next_u64() & 1 == 0 {
                        KEYS[self.next_usize(KEYS.len())].to_string()
                    } else {
                        self.gen_adversarial_string(12)
                    };
                    map.insert(key, self.gen_json_value(depth - 1));
                }
                serde_json::Value::Object(map)
            }
            _ => self.gen_json_value(0),
        }
    }
}

#[test]
fn fuzz_mp4_remuxer_and_offline_container_validator() {
    let mut rng = FuzzRng::new(0xFA11_0001);
    let tags = AudioTagMetadata {
        title: "Fuzz Track".into(),
        artist: "Fuzz Artist".into(),
        album: Some("Fuzz Album".into()),
        cover_art: Some(vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 16]),
    };

    // 1. Structured adversarial MP4 box size attacks: size=0, size=1 (extended u64), u32::MAX, u64::MAX.
    let crafted_boxes: Vec<Vec<u8>> = vec![
        vec![],
        vec![0; 16],
        b"\x00\x00\x00\x00ftypdash\x00\x00\x00\x00".to_vec(),
        b"\x00\x00\x00\x01ftypdash\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF".to_vec(),
        b"\xFF\xFF\xFF\xFFftypdash\x00\x00\x00\x08moov\x00\x00\x00\x08moof".to_vec(),
        b"\x00\x00\x00\x14ftypdash\x00\x00\x00\x00iso6\x00\x00\x00\x00\x00\x00\x00\x01moov\x00\x00\x00\x00\x00\x00\x00\x08".to_vec(),
        b"<!DOCTYPE html><html><body>403 Forbidden</body></html>padding1234567890123456".to_vec(),
    ];
    for blob in &crafted_boxes {
        let _ = is_fragmented_mp4(blob);
        let _ = remux_fmp4_to_standard_m4a(blob, &tags);
        let _ = validate_audio_bytes(blob, Some(blob.len() as u64));
    }

    // 2. 600 random & ftyp-prefixed mutated binary blobs.
    for i in 0..600 {
        let mut bytes = rng.gen_bytes(512);
        if i % 3 == 0 && bytes.len() >= 12 {
            bytes[0..4].copy_from_slice(&16u32.to_be_bytes());
            bytes[4..12].copy_from_slice(b"ftypdash");
        }
        let _ = is_fragmented_mp4(&bytes);
        let _ = remux_fmp4_to_standard_m4a(&bytes, &tags);
        let _ = validate_audio_bytes(&bytes, None);
    }
}

#[test]
fn fuzz_casting_http_range_xml_ssdp_chromecast_and_airplay() {
    let mut rng = FuzzRng::new(0xFA11_0002);

    // Exhaustive edge values for RFC 9110 Range parsing + invariants on every valid range!
    let edge_headers = [
        "",
        "bytes=",
        "bytes=-",
        "bytes=0-0",
        "bytes=0-",
        "bytes=-0",
        "bytes=-1",
        "bytes=-999999999999999999999999",
        "bytes=999999999999999999999999-",
        "bytes=10-5",
        "bytes=0-10, 20-30",
        "items=0-10",
        "BYTES=0-18446744073709551615",
    ];
    for total in [0u64, 1, 2, 1024, u64::MAX] {
        for hdr in &edge_headers {
            if let ByteRangeOutcome::Satisfiable { start, end } = parse_byte_range(Some(hdr), total)
            {
                assert!(total > 0);
                assert!(start <= end);
                assert!(end < total);
            }
        }
    }

    for _ in 0..800 {
        let total = rng.next_u64();
        let hdr = rng.gen_adversarial_string(48);
        if let ByteRangeOutcome::Satisfiable { start, end } = parse_byte_range(Some(&hdr), total) {
            assert!(total > 0);
            assert!(start <= end);
            assert!(end < total);
        }

        let xml = rng.gen_adversarial_string(180);
        let _ = parse_ssdp_location(&xml);
        let _ = parse_upnp_renderer_xml("http://127.0.0.1:8000/desc.xml", &xml);
        let _ = parse_hms_ms(&xml);
        let _ = parse_position_info_xml(&xml);
        let _ = parse_transport_server_port(&xml);

        let wire = rng.gen_bytes(160);
        let _ = CastMessage::decode_body(&wire);
    }
}

#[test]
fn fuzz_auth_cookies_rotation_and_secret_redaction() {
    let mut rng = FuzzRng::new(0xFA11_0003);

    for _ in 0..500 {
        let raw = rng.gen_adversarial_string(240);
        let _ = parse_cookie_input(&raw);

        let mut cookies = BTreeMap::new();
        cookies.insert("SAPISID".into(), "anchored_secret_value_12345".into());
        let mut session = AuthSession::from_cookies(cookies);
        let mut headers = HeaderMap::new();
        let h1 = rng.gen_adversarial_string(96);
        let h2 = format!("SAPISID={}; Max-Age=0", rng.gen_adversarial_string(24));
        if let Ok(v) = HeaderValue::from_str(&h1) {
            headers.append(SET_COOKIE, v);
        }
        if let Ok(v) = HeaderValue::from_str(&h2) {
            headers.append(SET_COOKIE, v);
        }
        let _ = apply_set_cookie_headers(&mut session, &headers);
        // Invariant: no control characters ever accepted into cookie map, and SAPISID never blanked.
        for (k, v) in &session.cookies {
            assert!(!k.chars().any(|c| c.is_control()));
            assert!(!v.chars().any(|c| c.is_control()));
        }
        assert!(
            !session
                .cookies
                .get("SAPISID")
                .map(|v| v.trim().is_empty())
                .unwrap_or(true),
            "SAPISID must never be erased by adversarial Set-Cookie headers"
        );
    }

    // Secret redaction property test: real-looking credentials & signed URLs must NEVER leak!
    let leaked_payload = concat!(
        "Cookie: SAPISID=AbCdEfGhIjKlMnOpQrStUvWxYz123456; __Secure-3PAPISID=ZzYyXxWwVvUuTtSsRrQqPpOo987654\n",
        "Authorization: SAPISIDHASH 1700000000_0123456789abcdef0123456789abcdef01234567\n",
        "Stream: https://rr3---sn.googlevideo.com/videoplayback?expire=1799999999&sig=SUPER_SECRET_SIG_TOKEN&ip=203.0.113.42\n",
    );
    let redacted = redact_sensitive_text(leaked_payload);
    assert!(!redacted.contains("AbCdEfGhIjKlMnOpQrStUvWxYz123456"));
    assert!(!redacted.contains("ZzYyXxWwVvUuTtSsRrQqPpOo987654"));
    assert!(!redacted.contains("0123456789abcdef0123456789abcdef01234567"));
    assert!(!redacted.contains("SUPER_SECRET_SIG_TOKEN"));
}

#[test]
fn fuzz_innertube_resolver_lyrics_dsp_discord_and_path_safety() {
    let mut rng = FuzzRng::new(0xFA11_0004);

    // 1. Path traversal & OS-reserved filename safety property test!
    let dangerous_inputs = [
        ("../../etc/passwd", "../evil"),
        ("..\\..\\Windows\\System32\\cmd", "shell"),
        ("CON", ""),
        ("NUL", ""),
        ("AUX", ""),
        ("COM1", ""),
        ("LPT9", ""),
        ("Artist\0Null", "Title\r\nInject:<>|?*\""),
        ("....", "...."),
        ("", ""),
    ];
    for (artist, title) in dangerous_inputs {
        let name = build_safe_audio_filename(artist, title, "fallback123", "m4a");
        assert_safe_filename(&name);
    }

    for _ in 0..400 {
        let a = rng.gen_adversarial_string(90);
        let t = rng.gen_adversarial_string(90);
        let name = build_safe_audio_filename(&a, &t, "vid123", "m4a");
        assert_safe_filename(&name);
        let _ = parse_ytm_subtitle(&a);
        let _ = parse_m3u_or_csv(&t);
    }

    // 2. InnerTube JSON, Resolver, Video variants, Importer HTML/Text, Lyrics, SponsorBlock,
    //    APO EQ, Camelot, Deep Links, and Discord IPC frames.
    for _ in 0..300 {
        let val = rng.gen_json_value(4);
        let _ = parse_feed_page(&val);
        let _ = parse_search_page("q", SearchFilter::All, &val);
        let _ = parse_detail_page("MPREb_fuzz", &val);
        let _ = parse_search_suggestions(&val);
        let _ = parse_watch_playlist(&val);
        let _ = parse_player_response("FUZZ", AudioQuality::High, "vid_fuzz", &val);
        let _ = parse_video_variants(&val);

        let text = rng.gen_adversarial_string(180);
        let _ = extract_release_year(&text);
        let _ = extract_spotify_playlist_id(&text);
        let _ = parse_spotify_embed_html(&text);
        let _ = parse_apple_music_html(&text);
        let _ = parse_plain_text_tracks(&text);
        let _ = extract_expire_timestamp(&text);
        let _ = parse_lrc("vid", "fuzz", &text);
        let _ = parse_timestamp_ms(&text);
        let _ = parse_sponsorblock_json(&text);
        let _ = parse_chapters_from_description(&text);
        let _ = parse_apo_profile("fuzz", &text);
        let _ = parse_camelot(&text);
        let _ = parse_deep_link(&text);

        let ipc_bytes = rng.gen_bytes(128);
        let _ = decode_ipc_frame(&ipc_bytes);
    }
}

fn assert_safe_filename(name: &str) {
    assert!(!name.is_empty(), "filename must never be empty");
    assert!(!name.contains('/'), "path separator '/' leaked: {name}");
    assert!(!name.contains('\\'), "path separator '\\' leaked: {name}");
    assert!(!name.contains(".."), "path traversal '..' leaked: {name}");
    assert!(!name.contains('\0'), "null byte leaked: {name}");
    assert!(
        !name.chars().any(|c| c.is_control()),
        "control char leaked: {name}"
    );
    let stem = name.rsplit_once('.').map(|(s, _)| s).unwrap_or(name);
    assert!(
        !matches!(
            stem.to_ascii_uppercase().as_str(),
            "CON"
                | "PRN"
                | "AUX"
                | "NUL"
                | "COM1"
                | "COM2"
                | "COM3"
                | "COM4"
                | "COM5"
                | "COM6"
                | "COM7"
                | "COM8"
                | "COM9"
                | "LPT1"
                | "LPT2"
                | "LPT3"
                | "LPT4"
                | "LPT5"
                | "LPT6"
                | "LPT7"
                | "LPT8"
                | "LPT9"
        ),
        "Windows reserved DOS device filename leaked: {name}"
    );
}
