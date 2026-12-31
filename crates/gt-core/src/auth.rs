use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// A Google / YouTube Music account or Brand Account available in the current session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountProfile {
    /// Display name shown in YouTube Music (e.g. "Alex Rivera" or a Brand Channel name).
    pub name: String,
    /// Optional `@handle` (e.g. "@alexrivera").
    pub handle: Option<String>,
    /// Optional email address (redacted in logs).
    pub email: Option<String>,
    /// Avatar thumbnail URL.
    pub avatar_url: Option<String>,
    /// `X-Goog-AuthUser` index (usually `"0"`, `"1"`, etc.).
    pub auth_user: String,
    /// Optional Brand Account `X-Goog-PageId` (delegated session ID).
    pub page_id: Option<String>,
    /// Whether this profile is a YouTube Brand Account.
    pub is_brand_account: bool,
    /// Whether this account is currently selected as active.
    pub is_selected: bool,
}

impl AccountProfile {
    /// Returns a stable identifier suitable for SQLite storage and account switching.
    pub fn stable_id(&self) -> String {
        match &self.page_id {
            Some(pid) if !pid.is_empty() => format!("brand:{pid}"),
            _ => format!("user:{}:{}", self.auth_user, self.name),
        }
    }

    /// Returns a short display subtitle (`@handle` or Brand Account label).
    pub fn subtitle(&self) -> String {
        if let Some(handle) = &self.handle
            && !handle.is_empty()
        {
            return handle.clone();
        }
        if self.is_brand_account {
            return "Brand Account".to_string();
        }
        if let Some(email) = &self.email
            && !email.is_empty()
        {
            return email.clone();
        }
        format!("Account #{}", self.auth_user)
    }
}

/// Persisted YouTube Music authenticated cookie session.
///
/// Stored encrypted in the native OS keyring (`gt-auth`) and never logged in full.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthSession {
    /// Key/value cookie map captured from `music.youtube.com` / `youtube.com`.
    pub cookies: BTreeMap<String, String>,
    /// Active Google `X-Goog-AuthUser` index.
    pub auth_user: String,
    /// Optional active Brand Account `X-Goog-PageId`.
    pub page_id: Option<String>,
    /// Optional YouTube InnerTube visitor data token.
    pub visitor_data: Option<String>,
    /// Discovered profiles (primary + Brand Accounts) from `account_menu`.
    pub accounts: Vec<AccountProfile>,
    /// Timestamp when the session was captured or last refreshed.
    pub updated_at: DateTime<Utc>,
}

impl std::fmt::Debug for AuthSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthSession")
            .field("cookie_count", &self.cookies.len())
            .field("has_sapisid", &self.primary_sapisid().is_some())
            .field("auth_user", &self.auth_user)
            .field("has_page_id", &self.page_id.is_some())
            .field("account_count", &self.accounts.len())
            .field("updated_at", &self.updated_at)
            .finish()
    }
}

impl AuthSession {
    /// Creates a new session from a cookie map.
    pub fn from_cookies(cookies: BTreeMap<String, String>) -> Self {
        Self {
            cookies,
            auth_user: "0".to_string(),
            page_id: None,
            visitor_data: None,
            accounts: Vec::new(),
            updated_at: Utc::now(),
        }
    }

    /// Returns the SAPISID value needed to sign `SAPISIDHASH` headers.
    pub fn primary_sapisid(&self) -> Option<&str> {
        self.cookies
            .get("SAPISID")
            .or_else(|| self.cookies.get("__Secure-3PAPISID"))
            .or_else(|| self.cookies.get("__Secure-1PAPISID"))
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }

    /// Returns the currently active `AccountProfile`, if known.
    pub fn active_account(&self) -> Option<&AccountProfile> {
        if let Some(pid) = &self.page_id
            && let Some(acc) = self
                .accounts
                .iter()
                .find(|a| a.page_id.as_deref() == Some(pid.as_str()))
        {
            return Some(acc);
        }
        self.accounts
            .iter()
            .find(|a| a.is_selected)
            .or_else(|| self.accounts.first())
    }

    /// Serializes the cookie map into a standard HTTP `Cookie` header value.
    pub fn cookie_header(&self) -> String {
        self.cookies
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// High-level UI authentication state.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum AuthStatus {
    #[default]
    SignedOut,
    SigningIn {
        message: String,
    },
    SignedIn {
        active_account: Option<AccountProfile>,
        accounts: Vec<AccountProfile>,
        keyring_backend: String,
    },
    GuestPreview,
}
