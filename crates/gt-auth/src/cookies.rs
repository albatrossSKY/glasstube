use std::collections::BTreeMap;

use gt_core::AuthSession;
use serde::Deserialize;

use crate::AuthError;

#[derive(Deserialize)]
struct JsonCookieEntry {
    name: String,
    value: String,
}

/// Parses user-pasted credentials from any of the common browser formats:
/// 1. Raw cookie string (`SAPISID=...; SID=...`)
/// 2. Raw HTTP request headers copied from browser DevTools (`Cookie: ...`, `X-Goog-AuthUser: ...`, etc.)
/// 3. JSON cookie array exported by browser extensions (`[{"name": "...", "value": "..."}]`)
/// 4. Key-value JSON object (`{"cookie": "...", "x-goog-authuser": "0"}`)
pub fn parse_cookie_input(raw: &str) -> Result<AuthSession, AuthError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AuthError::InvalidCookieInput(
            "input is empty — paste your music.youtube.com Cookie header or JSON export".into(),
        ));
    }

    let mut cookies = BTreeMap::new();
    let mut auth_user: Option<String> = None;
    let mut page_id: Option<String> = None;
    let mut visitor_data: Option<String> = None;

    // Format 3: JSON cookie array [{"name": ..., "value": ...}]
    if trimmed.starts_with('[') {
        let entries: Vec<JsonCookieEntry> = serde_json::from_str(trimmed)
            .map_err(|e| AuthError::InvalidCookieInput(format!("invalid JSON cookie list: {e}")))?;
        for entry in entries {
            if !entry.name.trim().is_empty() {
                cookies.insert(
                    entry.name.trim().to_string(),
                    entry.value.trim().to_string(),
                );
            }
        }
    }
    // Format 4: JSON object of headers (e.g. ytmusicapi browser.json)
    else if trimmed.starts_with('{') {
        let obj: serde_json::Map<String, serde_json::Value> = serde_json::from_str(trimmed)
            .map_err(|e| AuthError::InvalidCookieInput(format!("invalid JSON headers: {e}")))?;
        for (k, v) in obj {
            let lower = k.to_ascii_lowercase();
            let Some(val) = v.as_str() else { continue };
            match lower.as_str() {
                "cookie" => parse_cookie_pairs(val, &mut cookies),
                "x-goog-authuser" => auth_user = Some(val.trim().to_string()),
                "x-goog-pageid" => page_id = Some(val.trim().to_string()),
                "x-goog-visitor-id" => visitor_data = Some(val.trim().to_string()),
                _ => {}
            }
        }
    }
    // Format 1 & 2: Raw HTTP headers block or raw cookie string
    else {
        let mut saw_header_lines = false;
        for line in trimmed.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            if let Some((name, val)) = line.split_once(':') {
                let lower = name.trim().to_ascii_lowercase();
                let val = val.trim();
                match lower.as_str() {
                    "cookie" => {
                        saw_header_lines = true;
                        parse_cookie_pairs(val, &mut cookies);
                    }
                    "x-goog-authuser" => {
                        saw_header_lines = true;
                        auth_user = Some(val.to_string());
                    }
                    "x-goog-pageid" => {
                        saw_header_lines = true;
                        page_id = Some(val.to_string());
                    }
                    "x-goog-visitor-id" => {
                        saw_header_lines = true;
                        visitor_data = Some(val.to_string());
                    }
                    _ => {}
                }
            }
        }

        if !saw_header_lines {
            // Treat entire input as a raw semicolon-separated Cookie string.
            let stripped = trimmed
                .strip_prefix("Cookie:")
                .or_else(|| trimmed.strip_prefix("cookie:"))
                .unwrap_or(trimmed);
            parse_cookie_pairs(stripped, &mut cookies);
        }
    }

    let mut session = AuthSession::from_cookies(cookies);
    if let Some(u) = auth_user
        && !u.is_empty()
    {
        session.auth_user = u;
    }
    if let Some(p) = page_id
        && !p.is_empty()
    {
        session.page_id = Some(p);
    }
    if let Some(v) = visitor_data
        && !v.is_empty()
    {
        session.visitor_data = Some(v);
    }

    if session.primary_sapisid().is_none() {
        return Err(AuthError::MissingSapisid);
    }

    Ok(session)
}

fn parse_cookie_pairs(cookie_str: &str, out: &mut BTreeMap<String, String>) {
    for part in cookie_str.split(';') {
        let part = part.trim();
        if let Some((k, v)) = part.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if !key.is_empty() && !val.is_empty() {
                out.insert(key.to_string(), val.to_string());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_raw_cookie_string() {
        let session = parse_cookie_input("SID=abc; SAPISID=xyz123; __Secure-3PAPISID=xyz123")
            .expect("parse raw cookies");
        assert_eq!(session.primary_sapisid(), Some("xyz123"));
        assert_eq!(session.cookies.get("SID").map(String::as_str), Some("abc"));
    }

    #[test]
    fn parses_devtools_headers_block() {
        let input = "\
Accept: */*
Cookie: HSID=111; __Secure-3PAPISID=sec3p
X-Goog-AuthUser: 1
X-Goog-PageId: 10987654321
X-Goog-Visitor-Id: Cgt12345
";
        let session = parse_cookie_input(input).expect("parse headers");
        assert_eq!(session.primary_sapisid(), Some("sec3p"));
        assert_eq!(session.auth_user, "1");
        assert_eq!(session.page_id.as_deref(), Some("10987654321"));
        assert_eq!(session.visitor_data.as_deref(), Some("Cgt12345"));
    }

    #[test]
    fn parses_json_cookie_export() {
        let input = r#"[{"name":"SAPISID","value":"tok999"},{"name":"SID","value":"sid1"}]"#;
        let session = parse_cookie_input(input).expect("parse json array");
        assert_eq!(session.primary_sapisid(), Some("tok999"));
    }

    #[test]
    fn rejects_missing_sapisid() {
        let err = parse_cookie_input("PREF=tz=America.Denver; VISITOR_INFO1_LIVE=abc")
            .expect_err("should reject");
        assert!(matches!(err, AuthError::MissingSapisid));
    }
}
