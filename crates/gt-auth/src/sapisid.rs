use chrono::Utc;
use gt_core::AuthSession;
use reqwest::header::{
    AUTHORIZATION, COOKIE, HeaderMap, HeaderName, HeaderValue, ORIGIN, REFERER, SET_COOKIE,
    USER_AGENT,
};
use sha1::{Digest, Sha1};

use crate::AuthError;

pub const YTM_ORIGIN: &str = "https://music.youtube.com";
pub const DESKTOP_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/133.0.0.0 Safari/537.36";

/// Computes a single YouTube InnerTube `SAPISIDHASH` token:
/// `"{timestamp}_{sha1_hex(format!("{timestamp} {sapisid} {origin}"))}"`.
pub fn compute_sapisidhash(sapisid: &str, origin: &str, timestamp_secs: i64) -> String {
    let mut hasher = Sha1::new();
    hasher.update(format!("{timestamp_secs} {sapisid} {origin}").as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(40);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    format!("{timestamp_secs}_{hex}")
}

/// Builds the full `Authorization` header (`SAPISIDHASH ... SAPISID1PHASH ... SAPISID3PHASH ...`).
pub fn build_authorization_header(
    session: &AuthSession,
    origin: &str,
    timestamp_secs: i64,
) -> Result<String, AuthError> {
    let primary = session.primary_sapisid().ok_or(AuthError::MissingSapisid)?;
    let mut parts = vec![format!(
        "SAPISIDHASH {}",
        compute_sapisidhash(primary, origin, timestamp_secs)
    )];

    if let Some(p1) = session
        .cookies
        .get("__Secure-1PAPISID")
        .filter(|v| !v.is_empty())
    {
        parts.push(format!(
            "SAPISID1PHASH {}",
            compute_sapisidhash(p1, origin, timestamp_secs)
        ));
    }

    if let Some(p3) = session
        .cookies
        .get("__Secure-3PAPISID")
        .filter(|v| !v.is_empty())
    {
        parts.push(format!(
            "SAPISID3PHASH {}",
            compute_sapisidhash(p3, origin, timestamp_secs)
        ));
    }

    Ok(parts.join(" "))
}

/// Builds authenticated HTTP headers for YouTube Music `WEB_REMIX` InnerTube requests.
pub fn build_innertube_headers(session: &AuthSession) -> Result<HeaderMap, AuthError> {
    let now = Utc::now().timestamp();
    let auth_header = build_authorization_header(session, YTM_ORIGIN, now)?;

    let mut headers = HeaderMap::new();
    headers.insert(
        AUTHORIZATION,
        HeaderValue::from_str(&auth_header)
            .map_err(|e| AuthError::InvalidCookieInput(e.to_string()))?,
    );
    headers.insert(
        COOKIE,
        HeaderValue::from_str(&session.cookie_header())
            .map_err(|e| AuthError::InvalidCookieInput(e.to_string()))?,
    );
    headers.insert(ORIGIN, HeaderValue::from_static(YTM_ORIGIN));
    headers.insert(
        REFERER,
        HeaderValue::from_static("https://music.youtube.com/"),
    );
    headers.insert(USER_AGENT, HeaderValue::from_static(DESKTOP_USER_AGENT));
    headers.insert(
        HeaderName::from_static("x-origin"),
        HeaderValue::from_static(YTM_ORIGIN),
    );
    headers.insert(
        HeaderName::from_static("x-goog-authuser"),
        HeaderValue::from_str(&session.auth_user).unwrap_or_else(|_| HeaderValue::from_static("0")),
    );
    headers.insert(
        HeaderName::from_static("x-youtube-client-name"),
        HeaderValue::from_static("67"),
    );

    if let Some(page_id) = &session.page_id
        && !page_id.is_empty()
        && let Ok(val) = HeaderValue::from_str(page_id)
    {
        headers.insert(HeaderName::from_static("x-goog-pageid"), val);
    }

    if let Some(visitor) = &session.visitor_data
        && !visitor.is_empty()
        && let Ok(val) = HeaderValue::from_str(visitor)
    {
        headers.insert(HeaderName::from_static("x-goog-visitor-id"), val);
    }

    Ok(headers)
}

/// Short-lived rotating tokens that may be safely evicted if Google sends `Max-Age=0` / `EXPIRED`.
fn is_rotating_cookie(name: &str) -> bool {
    matches!(
        name,
        "__Secure-1PSIDTS" | "__Secure-3PSIDTS" | "SIDCC" | "__Secure-1PSIDCC" | "__Secure-3PSIDCC"
    )
}

fn has_zero_max_age_or_epoch_expiry(set_cookie: &str) -> bool {
    for attr in set_cookie.split(';').skip(1) {
        let trimmed = attr.trim();
        let lower = trimmed.to_ascii_lowercase();
        if let Some(val) = lower.strip_prefix("max-age=")
            && val.trim().parse::<i64>().is_ok_and(|secs| secs <= 0)
        {
            return true;
        }
        if let Some(val) = lower.strip_prefix("expires=")
            && (val.contains("1970") || val.contains("1990"))
        {
            return true;
        }
    }
    false
}

/// Applies rotated `Set-Cookie` headers returned by YouTube Music back into `session.cookies`
/// so short-lived rotating tokens (`__Secure-1PSIDTS`, `__Secure-3PSIDTS`, `SIDCC`, etc.) stay fresh.
/// Rejects malformed/control-character values, safely evicts expired rotating cookies, and never
/// blanks long-lived auth cookies (`SAPISID`/`SID`) on spurious expiry headers.
/// Returns `true` if any cookie was added, updated, or evicted.
pub fn apply_set_cookie_headers(session: &mut AuthSession, headers: &HeaderMap) -> bool {
    let mut updated = false;
    for raw in headers.get_all(SET_COOKIE) {
        let Ok(s) = raw.to_str() else {
            continue;
        };
        if s.chars().any(|c| c.is_control()) {
            continue;
        }
        let first_pair = s.split(';').next().unwrap_or_default().trim();
        let Some((name, value)) = first_pair.split_once('=') else {
            continue;
        };
        let name = name.trim();
        let value = value.trim();
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b > 0x20 && b < 0x7F && !matches!(b, b';' | b',' | b'=' | b'"' | b'\\'))
        {
            continue;
        }

        let is_expired_directive = value.is_empty()
            || value.eq_ignore_ascii_case("EXPIRED")
            || has_zero_max_age_or_epoch_expiry(s);

        if is_expired_directive {
            if is_rotating_cookie(name) && session.cookies.remove(name).is_some() {
                updated = true;
            }
            continue;
        }

        let changed = session.cookies.get(name).map(String::as_str) != Some(value);
        if changed {
            session.cookies.insert(name.to_string(), value.to_string());
            updated = true;
        }
    }
    if updated {
        session.updated_at = Utc::now();
    }
    updated
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[test]
    fn computes_deterministic_sapisidhash() {
        // SHA1("1700000000 test_sapisid_value https://music.youtube.com")
        let token = compute_sapisidhash("test_sapisid_value", YTM_ORIGIN, 1_700_000_000);
        assert!(token.starts_with("1700000000_"));
        assert_eq!(token.len(), "1700000000_".len() + 40);

        let mut cookies = BTreeMap::new();
        cookies.insert("SAPISID".into(), "test_sapisid_value".into());
        cookies.insert("__Secure-3PAPISID".into(), "test_sapisid_value".into());
        let session = AuthSession::from_cookies(cookies);

        let auth = build_authorization_header(&session, YTM_ORIGIN, 1_700_000_000)
            .expect("build auth header");
        assert!(auth.contains("SAPISIDHASH 1700000000_"));
        assert!(auth.contains("SAPISID3PHASH 1700000000_"));
    }

    #[test]
    fn applies_rotated_set_cookie_headers_and_skips_expired() {
        let mut cookies = BTreeMap::new();
        cookies.insert("SAPISID".into(), "orig_sapisid".into());
        cookies.insert("__Secure-1PSIDTS".into(), "old_token".into());
        let mut session = AuthSession::from_cookies(cookies);

        let mut headers = HeaderMap::new();
        headers.append(
            SET_COOKIE,
            HeaderValue::from_static(
                "__Secure-1PSIDTS=fresh_rotated_token; Path=/; Domain=.youtube.com; Secure; HttpOnly",
            ),
        );
        headers.append(
            SET_COOKIE,
            HeaderValue::from_static("SIDCC=new_sidcc_123; Path=/; Secure"),
        );
        headers.append(
            SET_COOKIE,
            HeaderValue::from_static("SAPISID=EXPIRED; Path=/"),
        );

        assert!(apply_set_cookie_headers(&mut session, &headers));
        assert_eq!(
            session.cookies.get("__Secure-1PSIDTS").map(String::as_str),
            Some("fresh_rotated_token")
        );
        assert_eq!(
            session.cookies.get("SIDCC").map(String::as_str),
            Some("new_sidcc_123")
        );
        assert_eq!(
            session.cookies.get("SAPISID").map(String::as_str),
            Some("orig_sapisid")
        );

        // Max-Age=0 on a rotating token evicts it cleanly, while Max-Age=0 on long-lived SAPISID
        // does not wipe the core session unexpectedly.
        let mut expire_hdrs = HeaderMap::new();
        expire_hdrs.append(
            SET_COOKIE,
            HeaderValue::from_static("SIDCC=; Max-Age=0; Path=/; Secure"),
        );
        expire_hdrs.append(
            SET_COOKIE,
            HeaderValue::from_static("SAPISID=; Max-Age=0; Path=/; Secure"),
        );
        assert!(apply_set_cookie_headers(&mut session, &expire_hdrs));
        assert!(!session.cookies.contains_key("SIDCC"));
        assert_eq!(
            session.cookies.get("SAPISID").map(String::as_str),
            Some("orig_sapisid")
        );
    }
}
