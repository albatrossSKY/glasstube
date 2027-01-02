use serde::{Deserialize, Serialize};

use crate::PlaybackHealthReport;

/// Per-client health counters for the multi-client YouTube InnerTube resolver chain.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolverClientDiag {
    pub client_name: String,
    pub attempts: u64,
    pub successes: u64,
    pub failures: u64,
    pub consecutive_failures: u32,
    pub cooldown_remaining_secs: u64,
}

/// Comprehensive cross-subsystem diagnostic snapshot displayed in the Settings Diagnostic Dashboard
/// and exported (anonymized) via **Copy Diagnostics**.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemDiagnosticsSnapshot {
    pub captured_at_utc: String,
    // --- Audio & Signal Path ---
    pub playback_status: String,
    pub source_codec: String,
    pub source_sample_rate_hz: u32,
    pub source_bitrate_kbps: Option<u32>,
    pub output_sample_rate_hz: Option<u32>,
    pub output_sample_format: Option<String>,
    pub output_channels: Option<u16>,
    pub resampling_active: bool,
    pub dsp_bypassed: bool,
    pub bit_perfect_requested: bool,
    pub bit_perfect_intact: bool,
    pub bit_perfect_reason: String,
    // --- Audio Output Devices ---
    pub active_output_device: String,
    pub available_output_devices: Vec<String>,
    // --- YouTube Resolver ---
    pub active_resolver_source: Option<String>,
    pub resolver_cached_entries: usize,
    pub resolver_cache_hits: u64,
    pub resolver_cache_misses: u64,
    pub resolver_visitor_data_present: bool,
    pub resolver_clients: Vec<ResolverClientDiag>,
    // --- Casting & HTTP Proxy ---
    pub cast_connected_device: Option<String>,
    pub cast_discovered_count: usize,
    pub cast_proxy_running: bool,
    pub cast_proxy_port: Option<u16>,
    pub cast_proxy_active_connections: usize,
    pub cast_proxy_total_requests: u64,
    pub cast_proxy_rejected_over_limit: u64,
    pub cast_proxy_upstream_errors: u64,
    // --- GPU & Rendering ---
    pub gpu_quality_mode: String,
    pub visualizer_backend: String,
    pub visualizer_gpu_accelerated: bool,
    pub artwork_texture_count: usize,
    pub artwork_texture_bytes: usize,
    // --- Storage, SQLite & Auth Security ---
    pub db_integrity_ok: bool,
    pub db_foreign_key_violations: usize,
    pub offline_cached_tracks: usize,
    pub offline_pinned_tracks: usize,
    pub offline_bytes_used: u64,
    pub offline_quota_bytes: u64,
    pub auth_state: String,
    pub keyring_backend: String,
}

/// Classifies a stream/playback failure into an actionable category and user-facing guidance.
pub fn classify_playback_error(raw: &str) -> (&'static str, &'static str) {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("429") || lower.contains("too many requests") || lower.contains("bot") {
        (
            "YouTube Rate Limit / Bot Check (HTTP 429)",
            "YouTube temporarily rate-limited stream requests from this IP. Wait a few minutes, sign in with your YouTube Music account, or retry with a fresh health check.",
        )
    } else if lower.contains("403") || lower.contains("forbidden") || lower.contains("cipher") {
        (
            "YouTube Stream / Cipher Change (HTTP 403)",
            "YouTube rejected the resolved audio stream URL. Check for a GlassTube update, sign in, or install `yt-dlp` on your PATH for automatic fallback resolution.",
        )
    } else if lower.contains("no directly playable audio")
        || lower.contains("no playable")
        || lower.contains("unplayable")
        || lower.contains("login_required")
    {
        (
            "YouTube API / Client Challenge",
            "YouTube did not return a direct audio stream for the client profile. Sign in with your account, check for a GlassTube update, or install `yt-dlp` on PATH as a fallback.",
        )
    } else if lower.contains("dns")
        || lower.contains("timed out")
        || lower.contains("connect")
        || lower.contains("network")
    {
        (
            "Network / Connectivity Error",
            "Could not reach YouTube Music servers. Check your internet connection, VPN, proxy, or firewall settings and run the health check again.",
        )
    } else if lower.contains("html") || lower.contains("container") || lower.contains("empty") {
        (
            "Unexpected Stream Payload (Non-Audio Response)",
            "YouTube returned an invalid or empty payload instead of audio bytes. Try running the health check again or updating GlassTube.",
        )
    } else {
        (
            "Playback / Stream Error",
            "Run Playback Health Check in Settings → Diagnostics and use Copy Diagnostics if you report an issue.",
        )
    }
}

/// Strips query strings, tokens, cookies, PINs, or signed URLs from arbitrary diagnostic text.
pub fn redact_sensitive_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut redact_next = false;
    for word in input.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        if word.starts_with("http://") || word.starts_with("https://") {
            redact_next = false;
            let base = word.split('?').next().unwrap_or(word);
            out.push_str(base);
            if word.contains('?') {
                out.push_str("?<redacted>");
            }
            continue;
        }

        let lower = word.to_ascii_lowercase();
        let triggers_next = matches!(
            lower.trim_end_matches(':'),
            "authorization" | "bearer" | "cookie" | "set-cookie" | "x-goog-authuser"
        ) || lower.starts_with("sapisidhash")
            || lower.starts_with("sapisid1phash")
            || lower.starts_with("sapisid3phash");

        let is_sensitive_token = redact_next
            || triggers_next
            || lower.contains("sapisid")
            || lower.contains("papisid")
            || lower.contains("apisid")
            || lower.contains("psidts")
            || lower.contains("psidcc")
            || lower.contains("sidcc")
            || lower.starts_with("sid=")
            || lower.starts_with("hsid=")
            || lower.starts_with("ssid=")
            || lower.contains("cookie=")
            || lower.contains("pin=")
            || lower.contains("token=")
            || lower.contains("secret=")
            || lower.contains("password=")
            || lower.contains("api_key=")
            || lower.contains("apikey=")
            || looks_like_sapisidhash_value(&lower);

        if is_sensitive_token {
            out.push_str("<redacted>");
        } else {
            out.push_str(word);
        }

        // Continue redacting chained cookie pairs (`a=1; b=2;`) or auth scheme + value pairs.
        redact_next = triggers_next || (is_sensitive_token && word.ends_with(';'));
    }
    out
}

fn looks_like_sapisidhash_value(lower: &str) -> bool {
    let trimmed = lower.trim_end_matches([',', ';']);
    if let Some((ts, hash)) = trimmed.split_once('_') {
        return ts.len() >= 9
            && ts.chars().all(|c| c.is_ascii_digit())
            && hash.len() >= 32
            && hash.chars().all(|c| c.is_ascii_hexdigit());
    }
    false
}

/// Formats an anonymized, privacy-safe diagnostics summary suitable for clipboard / bug reports.
/// Never includes cookies, auth tokens, account names, pairing PINs, LAN IPs, or signed stream URLs.
#[allow(clippy::too_many_arguments)]
pub fn format_anonymized_diagnostics(
    app_version: &str,
    auth_summary: &str,
    audio_quality: &str,
    bit_perfect: bool,
    hybrid_flac: bool,
    sponsorblock: bool,
    remote_enabled: bool,
    signal_codec: &str,
    signal_sample_rate_hz: u32,
    signal_bitrate_kbps: Option<u32>,
    last_error: Option<&str>,
    health: Option<&PlaybackHealthReport>,
) -> String {
    let mut lines = vec![
        "### GlassTube Diagnostics (Anonymized)".to_string(),
        format!("- **Version:** `{app_version}`"),
        format!(
            "- **Platform:** `{}` / `{}`",
            std::env::consts::OS,
            std::env::consts::ARCH
        ),
        format!("- **Auth State:** `{auth_summary}`"),
        format!(
            "- **Audio:** quality=`{audio_quality}`, bit_perfect=`{bit_perfect}`, hybrid_flac=`{hybrid_flac}`, sponsorblock=`{sponsorblock}`"
        ),
        format!(
            "- **Signal Path:** codec=`{signal_codec}`, sample_rate=`{signal_sample_rate_hz} Hz`, bitrate=`{}`",
            signal_bitrate_kbps
                .map(|b| format!("{b} kbps"))
                .unwrap_or_else(|| "n/a".into())
        ),
        format!("- **Phone LAN Remote:** enabled=`{remote_enabled}` (PIN & IP redacted)"),
    ];

    if let Some(err) = last_error {
        lines.push(format!(
            "- **Last Playback Error:** `{}`",
            redact_sensitive_text(err)
        ));
    }

    if let Some(h) = health {
        lines.push(format!(
            "- **Health Check ({}):** healthy=`{}`, probe=`{}`, resolver=`{}`, codec=`{}`, itag=`{}`, http=`{}`, bytes=`{}`, container_valid=`{}`, latency=`{} ms`",
            h.checked_at_utc,
            h.healthy,
            h.probe_video_id,
            h.resolver_source.as_deref().unwrap_or("none"),
            h.codec.as_deref().unwrap_or("none"),
            h.itag.map(|i| i.to_string()).unwrap_or_else(|| "none".into()),
            h.http_status
                .map(|s| s.to_string())
                .unwrap_or_else(|| "none".into()),
            h.bytes_probed,
            h.container_valid,
            h.latency_ms
        ));
        if let Some(cat) = &h.error_category {
            lines.push(format!("- **Error Category:** `{cat}`"));
        }
        lines.push(format!(
            "- **Health Summary:** {}",
            redact_sensitive_text(&h.summary)
        ));
    } else {
        lines.push("- **Health Check:** not run yet".to_string());
    }

    lines.join("\n")
}

/// Formats a comprehensive 6-subsystem anonymized Markdown diagnostic report suitable for bug
/// reports and support tickets (all error strings and user-influenced fields pass through
/// `redact_sensitive_text`).
#[allow(clippy::too_many_arguments)]
pub fn format_system_diagnostics_report(
    app_version: &str,
    snap: &SystemDiagnosticsSnapshot,
    audio_quality: &str,
    hybrid_flac: bool,
    sponsorblock: bool,
    remote_enabled: bool,
    last_error: Option<&str>,
    health: Option<&PlaybackHealthReport>,
) -> String {
    let mut lines = vec![
        format!("### GlassTube System Diagnostics v{app_version} (Anonymized)"),
        format!(
            "- **Platform:** `{}` / `{}` (captured `{}`)",
            std::env::consts::OS,
            std::env::consts::ARCH,
            snap.captured_at_utc
        ),
        format!(
            "- **Audio & Signal Path:** status=`{}`, quality=`{audio_quality}`, codec=`{}`, src=`{} Hz`, out=`{} Hz ({}, {} ch)`, resampling=`{}`, dsp_bypassed=`{}`, bit_perfect=`requested:{}/intact:{}` ({})",
            snap.playback_status,
            snap.source_codec,
            snap.source_sample_rate_hz,
            snap.output_sample_rate_hz
                .map(|v| v.to_string())
                .unwrap_or_else(|| "n/a".into()),
            snap.output_sample_format.as_deref().unwrap_or("n/a"),
            snap.output_channels
                .map(|v| v.to_string())
                .unwrap_or_else(|| "n/a".into()),
            snap.resampling_active,
            snap.dsp_bypassed,
            snap.bit_perfect_requested,
            snap.bit_perfect_intact,
            redact_sensitive_text(&snap.bit_perfect_reason),
        ),
        format!(
            "- **Audio Devices:** active=`{}`, detected=`{}`",
            redact_sensitive_text(&snap.active_output_device),
            snap.available_output_devices.len()
        ),
        format!(
            "- **Resolver:** active=`{}`, cache=`{} entries ({} hits / {} misses)`, visitor_data=`{}`, clients=`{}`",
            snap.active_resolver_source.as_deref().unwrap_or("none"),
            snap.resolver_cached_entries,
            snap.resolver_cache_hits,
            snap.resolver_cache_misses,
            snap.resolver_visitor_data_present,
            snap.resolver_clients
                .iter()
                .map(|c| format!(
                    "{}({}ok/{}err{})",
                    c.client_name,
                    c.successes,
                    c.failures,
                    if c.cooldown_remaining_secs > 0 {
                        format!("/cd:{}s", c.cooldown_remaining_secs)
                    } else {
                        String::new()
                    }
                ))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        format!(
            "- **Casting & Proxy:** connected=`{}`, discovered=`{}`, proxy_running=`{}`, active_conns=`{}`, requests=`{}`, over_limit=`{}`, upstream_errors=`{}` (LAN IP redacted)",
            snap.cast_connected_device.as_deref().unwrap_or("none"),
            snap.cast_discovered_count,
            snap.cast_proxy_running,
            snap.cast_proxy_active_connections,
            snap.cast_proxy_total_requests,
            snap.cast_proxy_rejected_over_limit,
            snap.cast_proxy_upstream_errors,
        ),
        format!(
            "- **GPU & Rendering:** quality=`{}`, visualizer=`{}` (gpu=`{}`), artwork_cache=`{} textures ({:.1} MB)`",
            snap.gpu_quality_mode,
            snap.visualizer_backend,
            snap.visualizer_gpu_accelerated,
            snap.artwork_texture_count,
            snap.artwork_texture_bytes as f64 / (1024.0 * 1024.0),
        ),
        format!(
            "- **Storage, SQLite & Auth:** sqlite_integrity=`{}`, fk_violations=`{}`, offline=`{} tracks ({} pinned, {:.1}/{:.0} MB)`, auth=`{}`, keyring=`{}`, hybrid_flac=`{}`, sponsorblock=`{}`, remote=`{}` (PIN & IP redacted)",
            if snap.db_integrity_ok {
                "ok"
            } else {
                "degraded"
            },
            snap.db_foreign_key_violations,
            snap.offline_cached_tracks,
            snap.offline_pinned_tracks,
            snap.offline_bytes_used as f64 / (1024.0 * 1024.0),
            snap.offline_quota_bytes as f64 / (1024.0 * 1024.0),
            snap.auth_state,
            snap.keyring_backend,
            hybrid_flac,
            sponsorblock,
            remote_enabled,
        ),
    ];

    if let Some(err) = last_error {
        lines.push(format!(
            "- **Last Playback Error:** `{}`",
            redact_sensitive_text(err)
        ));
    }

    if let Some(h) = health {
        lines.push(format!(
            "- **Live Health Check ({}):** healthy=`{}`, probe=`{}`, resolver=`{}`, codec=`{}`, http=`{}`, bytes=`{}`, latency=`{} ms` — {}",
            h.checked_at_utc,
            h.healthy,
            h.probe_video_id,
            h.resolver_source.as_deref().unwrap_or("none"),
            h.codec.as_deref().unwrap_or("none"),
            h.http_status
                .map(|s| s.to_string())
                .unwrap_or_else(|| "none".into()),
            h.bytes_probed,
            h.latency_ms,
            redact_sensitive_text(&h.summary),
        ));
    }

    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_youtube_403_429_and_network_errors() {
        let (cat403, _) = classify_playback_error("Audio edge returned HTTP 403 Forbidden");
        assert!(cat403.contains("403"));

        let (cat429, _) = classify_playback_error("HTTP 429 Too Many Requests");
        assert!(cat429.contains("429"));

        let (cat_net, _) = classify_playback_error("dns error: failed to lookup host");
        assert!(cat_net.contains("Network"));
    }

    #[test]
    fn anonymized_diagnostics_never_leaks_secrets_or_signed_urls() {
        let report = format_anonymized_diagnostics(
            "0.2.0",
            "Signed In (1 account)",
            "High",
            false,
            true,
            true,
            true,
            "OPUS",
            48000,
            Some(128),
            Some(
                "HTTP 403 on https://rr1---sn.googlevideo.com/videoplayback?sig=SECRET123&ip=1.2.3.4 with SAPISID=LEAK",
            ),
            None,
        );
        assert!(!report.contains("SECRET123"));
        assert!(!report.contains("1.2.3.4"));
        assert!(!report.contains("LEAK"));
        assert!(report.contains("https://rr1---sn.googlevideo.com/videoplayback?<redacted>"));
        assert!(report.contains("PIN & IP redacted"));
    }

    #[test]
    fn system_diagnostics_report_covers_all_six_subsystems_without_leaking_secrets() {
        let snap = SystemDiagnosticsSnapshot {
            captured_at_utc: "2027-01-01T18:00:00Z".into(),
            playback_status: "Playing".into(),
            source_codec: "FLAC".into(),
            source_sample_rate_hz: 96_000,
            source_bitrate_kbps: Some(2840),
            output_sample_rate_hz: Some(96_000),
            output_sample_format: Some("F32".into()),
            output_channels: Some(2),
            resampling_active: false,
            dsp_bypassed: true,
            bit_perfect_requested: true,
            bit_perfect_intact: true,
            bit_perfect_reason: "Intact — 96.0 kHz unity gain".into(),
            active_output_device: "Reference USB DAC".into(),
            available_output_devices: vec!["Reference USB DAC".into(), "Speakers".into()],
            active_resolver_source: Some("InnerTube/IOS_PRODUCER".into()),
            resolver_cached_entries: 4,
            resolver_cache_hits: 12,
            resolver_cache_misses: 5,
            resolver_visitor_data_present: true,
            resolver_clients: vec![ResolverClientDiag {
                client_name: "IOS_PRODUCER".into(),
                attempts: 5,
                successes: 5,
                failures: 0,
                consecutive_failures: 0,
                cooldown_remaining_secs: 0,
            }],
            cast_connected_device: Some("Living Room Speaker".into()),
            cast_discovered_count: 2,
            cast_proxy_running: true,
            cast_proxy_port: Some(45123),
            cast_proxy_active_connections: 1,
            cast_proxy_total_requests: 19,
            cast_proxy_rejected_over_limit: 0,
            cast_proxy_upstream_errors: 0,
            gpu_quality_mode: "Auto".into(),
            visualizer_backend: "GPU · Vulkan".into(),
            visualizer_gpu_accelerated: true,
            artwork_texture_count: 42,
            artwork_texture_bytes: 16 * 1024 * 1024,
            db_integrity_ok: true,
            db_foreign_key_violations: 0,
            offline_cached_tracks: 12,
            offline_pinned_tracks: 8,
            offline_bytes_used: 120 * 1024 * 1024,
            offline_quota_bytes: 2048 * 1024 * 1024,
            auth_state: "Signed In (2 accounts)".into(),
            keyring_backend: "Windows Credential Manager".into(),
        };

        let md = format_system_diagnostics_report(
            "0.5.5",
            &snap,
            "High",
            true,
            true,
            false,
            Some("Auth failure SAPISID=SUPERSECRET https://example.com/a?token=XYZ"),
            None,
        );
        assert!(md.contains("Audio & Signal Path"));
        assert!(md.contains("Audio Devices"));
        assert!(md.contains("Resolver"));
        assert!(md.contains("IOS_PRODUCER(5ok/0err)"));
        assert!(md.contains("Casting & Proxy"));
        assert!(md.contains("GPU & Rendering"));
        assert!(md.contains("Storage, SQLite & Auth"));
        assert!(!md.contains("SUPERSECRET"));
        assert!(!md.contains("XYZ"));
    }
}
