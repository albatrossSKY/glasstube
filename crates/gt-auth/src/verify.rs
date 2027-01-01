use chrono::Utc;
use gt_core::{AccountProfile, AuthSession};
use reqwest::header::{ACCEPT_LANGUAGE, COOKIE, HeaderMap, HeaderValue, USER_AGENT};
use serde_json::{Value, json};

use crate::AuthError;
use crate::sapisid::{DESKTOP_USER_AGENT, apply_set_cookie_headers, build_innertube_headers};

const ACCOUNT_MENU_ENDPOINT: &str =
    "https://music.youtube.com/youtubei/v1/account/account_menu?prettyPrint=false";
const YTM_HOME_URL: &str = "https://music.youtube.com/";

/// Short-lived rotating Google cookies that can become stale between app launches even while
/// the long-lived `SAPISID` / `SID` / `HSID` / `SSID` / `LOGIN_INFO` session remains valid.
const ROTATING_SESSION_COOKIES: &[&str] = &[
    "__Secure-1PSIDTS",
    "__Secure-3PSIDTS",
    "SIDCC",
    "__Secure-1PSIDCC",
    "__Secure-3PSIDCC",
];

/// Performs a lightweight GET to `https://music.youtube.com/` with the stored session cookies
/// so Google can issue fresh rotated `Set-Cookie` tokens (`__Secure-1PSIDTS`, `SIDCC`, etc.).
/// Returns `true` if any cookies were added or updated.
pub async fn refresh_session_cookies(client: &reqwest::Client, session: &mut AuthSession) -> bool {
    let mut headers = HeaderMap::new();
    let Ok(cookie_val) = HeaderValue::from_str(&session.cookie_header()) else {
        return false;
    };
    headers.insert(COOKIE, cookie_val);
    headers.insert(USER_AGENT, HeaderValue::from_static(DESKTOP_USER_AGENT));
    headers.insert(ACCEPT_LANGUAGE, HeaderValue::from_static("en-US,en;q=0.9"));

    let Ok(resp) = client.get(YTM_HOME_URL).headers(headers).send().await else {
        return false;
    };
    apply_set_cookie_headers(session, resp.headers())
}

fn strip_rotating_cookies(session: &AuthSession) -> AuthSession {
    let mut cleaned = session.clone();
    for key in ROTATING_SESSION_COOKIES {
        cleaned.cookies.remove(*key);
    }
    cleaned
}

async fn post_account_menu(
    client: &reqwest::Client,
    session: &mut AuthSession,
) -> Result<Vec<AccountProfile>, AuthError> {
    let headers = build_innertube_headers(session)?;

    let body = json!({
        "context": {
            "client": {
                "clientName": "WEB_REMIX",
                "clientVersion": "1.20260101.01.00",
                "hl": "en",
                "gl": "US"
            }
        }
    });

    let resp = client
        .post(ACCOUNT_MENU_ENDPOINT)
        .headers(headers)
        .json(&body)
        .send()
        .await?;

    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(AuthError::SessionRejected {
            status: status.as_u16(),
            detail: text.chars().take(200).collect(),
        });
    }

    // Persist any rotated Set-Cookie tokens (__Secure-1PSIDTS, SIDCC, etc.) from YouTube Music.
    apply_set_cookie_headers(session, resp.headers());

    let payload: Value = resp.json().await?;

    // Capture fresh visitorData if returned in responseContext.
    if let Some(visitor) = payload
        .pointer("/responseContext/visitorData")
        .and_then(Value::as_str)
        && !visitor.is_empty()
    {
        session.visitor_data = Some(visitor.to_string());
    }

    Ok(parse_account_menu_response(
        &payload,
        &session.auth_user,
        session.page_id.as_deref(),
    ))
}

/// Verifies `session` live against YouTube Music's `account_menu` InnerTube endpoint
/// and updates `session.accounts` + `session.visitor_data` with discovered profiles (including Brand Accounts).
///
/// If the first attempt does not return an authenticated account header (often caused by stale
/// short-lived rotating tokens such as `__Secure-1PSIDTS` or `SIDCC` after the app was closed
/// overnight), automatically refreshes cookies via `music.youtube.com` and retries, and if still
/// needed retries without stale rotating tokens before concluding the session is rejected.
pub async fn verify_and_discover_accounts(
    client: &reqwest::Client,
    session: &mut AuthSession,
) -> Result<Vec<AccountProfile>, AuthError> {
    // Attempt 1: direct account_menu call with existing cookies.
    let mut accounts = post_account_menu(client, session).await?;

    // Attempt 2: refresh rotating cookies via music.youtube.com and retry.
    if accounts.is_empty() {
        let _ = refresh_session_cookies(client, session).await;
        accounts = post_account_menu(client, session).await?;
    }

    // Attempt 3: strip stale rotating tokens so long-lived SAPISID/SID can authenticate cleanly.
    if accounts.is_empty() {
        let mut fallback_session = strip_rotating_cookies(session);
        let fallback_accounts = post_account_menu(client, &mut fallback_session).await?;
        if !fallback_accounts.is_empty() {
            for key in ROTATING_SESSION_COOKIES {
                session.cookies.remove(*key);
            }
            for (k, v) in fallback_session.cookies {
                session.cookies.insert(k, v);
            }
            if fallback_session.visitor_data.is_some() {
                session.visitor_data = fallback_session.visitor_data;
            }
            accounts = fallback_accounts;
        }
    }

    if accounts.is_empty() {
        return Err(AuthError::SessionRejected {
            status: 401,
            detail: "YouTube Music did not return an authenticated account header (cookies may be expired)".into(),
        });
    }

    session.accounts = accounts.clone();
    session.updated_at = Utc::now();
    Ok(accounts)
}

/// Pure parser for YouTube Music `account_menu` JSON responses (extracts primary & Brand Accounts).
pub fn parse_account_menu_response(
    payload: &Value,
    default_auth_user: &str,
    active_page_id: Option<&str>,
) -> Vec<AccountProfile> {
    let mut results = Vec::new();

    // 1. Extract the currently active account header.
    if let Some(header) = find_first_key(payload, "activeAccountHeaderRenderer") {
        let name =
            extract_text(header.get("accountName")).unwrap_or_else(|| "YouTube Music User".into());
        let handle = extract_text(header.get("channelHandle"));
        let email = extract_text(header.get("email"));
        let avatar_url = extract_thumbnail(header.get("accountPhoto"));

        results.push(AccountProfile {
            name,
            handle,
            email,
            avatar_url,
            auth_user: default_auth_user.to_string(),
            page_id: active_page_id.map(ToString::to_string),
            is_brand_account: active_page_id.is_some(),
            is_selected: true,
        });
    }

    // 2. Discover additional accounts / Brand Accounts if present in accountItemRenderer nodes.
    let mut item_nodes = Vec::new();
    collect_key_nodes(payload, "accountItemRenderer", &mut item_nodes);
    for item in item_nodes {
        let Some(name) = extract_text(item.get("accountName")) else {
            continue;
        };
        let handle = extract_text(item.get("accountByline"));
        let avatar_url = extract_thumbnail(item.get("accountPhoto"));
        let is_selected = item
            .get("isSelected")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let page_id = find_first_key(item, "pageIdToken")
            .and_then(|t| t.get("pageId"))
            .and_then(Value::as_str)
            .map(ToString::to_string);

        let auth_user = find_first_key(item, "sessionIndex")
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .unwrap_or_else(|| default_auth_user.to_string());

        let is_brand = page_id.is_some();

        // Deduplicate against the active header.
        if results.iter().any(|existing| {
            existing.page_id == page_id && existing.name.eq_ignore_ascii_case(&name)
        }) {
            continue;
        }

        results.push(AccountProfile {
            name,
            handle,
            email: None,
            avatar_url,
            auth_user,
            page_id,
            is_brand_account: is_brand,
            is_selected,
        });
    }

    results
}

fn extract_text(node: Option<&Value>) -> Option<String> {
    let node = node?;
    if let Some(simple) = node.get("simpleText").and_then(Value::as_str) {
        let trimmed = simple.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    if let Some(runs) = node.get("runs").and_then(Value::as_array) {
        let combined: String = runs
            .iter()
            .filter_map(|r| r.get("text").and_then(Value::as_str))
            .collect();
        let trimmed = combined.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}

fn extract_thumbnail(node: Option<&Value>) -> Option<String> {
    node?
        .get("thumbnails")?
        .as_array()?
        .last()?
        .get("url")?
        .as_str()
        .map(ToString::to_string)
}

fn find_first_key<'a>(value: &'a Value, target: &str) -> Option<&'a Value> {
    match value {
        Value::Object(map) => {
            if let Some(found) = map.get(target) {
                return Some(found);
            }
            for child in map.values() {
                if let Some(found) = find_first_key(child, target) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            for child in arr {
                if let Some(found) = find_first_key(child, target) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn collect_key_nodes<'a>(value: &'a Value, target: &str, out: &mut Vec<&'a Value>) {
    match value {
        Value::Object(map) => {
            if let Some(found) = map.get(target) {
                out.push(found);
            }
            for child in map.values() {
                collect_key_nodes(child, target, out);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                collect_key_nodes(child, target, out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_active_and_brand_accounts_from_menu() {
        let fixture = json!({
            "responseContext": { "visitorData": "CgtVISITOR" },
            "actions": [{
                "openPopupAction": {
                    "popup": {
                        "multiPageMenuRenderer": {
                            "header": {
                                "activeAccountHeaderRenderer": {
                                    "accountName": { "runs": [{ "text": "Maya Lin" }] },
                                    "channelHandle": { "simpleText": "@mayalin" },
                                    "accountPhoto": {
                                        "thumbnails": [{ "url": "https://yt3.ggpht.com/avatar.jpg" }]
                                    }
                                }
                            },
                            "sections": [{
                                "accountItemRenderer": {
                                    "accountName": { "simpleText": "Maya Lo-Fi Studio" },
                                    "accountByline": { "simpleText": "@mayalofi" },
                                    "isSelected": false,
                                    "serviceEndpoint": {
                                        "selectActiveIdentityEndpoint": {
                                            "supportedTokens": [{
                                                "pageIdToken": { "pageId": "104455667788" }
                                            }]
                                        }
                                    }
                                }
                            }]
                        }
                    }
                }
            }]
        });

        let accounts = parse_account_menu_response(&fixture, "0", None);
        assert_eq!(accounts.len(), 2);
        assert_eq!(accounts[0].name, "Maya Lin");
        assert_eq!(accounts[0].handle.as_deref(), Some("@mayalin"));
        assert!(!accounts[0].is_brand_account);
        assert!(accounts[0].is_selected);

        assert_eq!(accounts[1].name, "Maya Lo-Fi Studio");
        assert_eq!(accounts[1].page_id.as_deref(), Some("104455667788"));
        assert!(accounts[1].is_brand_account);
    }

    #[test]
    fn strips_stale_rotating_cookies_without_touching_long_lived_auth() {
        let mut cookies = std::collections::BTreeMap::new();
        cookies.insert("SAPISID".into(), "long_lived_sapisid".into());
        cookies.insert("SID".into(), "long_lived_sid".into());
        cookies.insert("__Secure-1PSID".into(), "long_lived_1psid".into());
        cookies.insert("__Secure-1PSIDTS".into(), "stale_1psidts".into());
        cookies.insert("__Secure-3PSIDTS".into(), "stale_3psidts".into());
        cookies.insert("SIDCC".into(), "stale_sidcc".into());
        let session = AuthSession::from_cookies(cookies);

        let cleaned = strip_rotating_cookies(&session);
        assert!(cleaned.cookies.contains_key("SAPISID"));
        assert!(cleaned.cookies.contains_key("SID"));
        assert!(cleaned.cookies.contains_key("__Secure-1PSID"));
        assert!(!cleaned.cookies.contains_key("__Secure-1PSIDTS"));
        assert!(!cleaned.cookies.contains_key("__Secure-3PSIDTS"));
        assert!(!cleaned.cookies.contains_key("SIDCC"));
    }
}
