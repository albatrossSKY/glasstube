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

/// Applies rotated `Set-Cookie` headers returned by YouTube Music back into `session.cookies`
/// so short-lived rotating tokens (`__Secure-1PSIDTS`, `__Secure-3PSIDTS`, `SIDCC`, etc.) stay fresh.
/// Returns `true` if any cookie was added or updated.
pub fn apply_set_cookie_headers(session: &mut AuthSession, headers: &HeaderMap) -> bool {
    let mut updated = false;
    for raw in headers.get_all(SET_COOKIE) {
        let Ok(s) = raw.to_str() else {
            continue;
        };
        let first_pair = s.split(';').next().unwrap_or_default().trim();
        let Some((name, value)) = first_pair.split_once('=') else {
            continue;
        };
        let name = name.trim();
        let value = value.trim();
        if name.is_empty() || value.is_empty() || value.eq_ignore_ascii_case("EXPIRED") {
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
    }
}
