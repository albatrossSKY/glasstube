use crate::PlaybackHealthReport;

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
}
