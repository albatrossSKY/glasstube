use gt_core::AuthSession;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::AuthError;

const KEYRING_SERVICE: &str = "io.glasstube.auth";
const KEYRING_USER: &str = "ytmusic_session_v1";
/// Windows Credential Manager enforces a 2560-byte (1280 UTF-16 char) credential blob cap.
/// Keeping each keyring entry <= 900 ASCII bytes guarantees safe storage on Windows, macOS & Linux.
const MAX_KEYRING_CHUNK_BYTES: usize = 900;
const MAX_CHUNKS: usize = 32;

#[derive(Debug, Serialize, Deserialize)]
struct ChunkManifest {
    chunks: usize,
}

/// Abstraction for secure credential persistence (OS keyring in production, in-memory in tests).
pub trait SessionStore: Send + Sync {
    fn backend_name(&self) -> &'static str;
    fn load(&self) -> Result<Option<AuthSession>, AuthError>;
    fn save(&self, session: &AuthSession) -> Result<(), AuthError>;
    fn clear(&self) -> Result<(), AuthError>;
}

/// Stores the serialized `AuthSession` encrypted inside the native OS keyring:
/// - Windows: Credential Manager (automatically chunked under the 2560-byte platform limit)
/// - macOS: Keychain
/// - Linux: Secret Service (GNOME Keyring / KWallet)
#[derive(Debug, Default)]
pub struct KeyringSessionStore;

impl KeyringSessionStore {
    fn entry(key: &str) -> Result<keyring::Entry, AuthError> {
        keyring::Entry::new(KEYRING_SERVICE, key).map_err(|e| AuthError::Keyring(e.to_string()))
    }

    fn part_key(idx: usize) -> String {
        format!("{KEYRING_USER}_part_{idx}")
    }
}

/// Strips non-essential tracking cookies and redundant account profiles before keyring storage
/// while preserving the active account summary (without large avatar URLs) so startup immediately
/// displays the signed-in profile even offline or before online verification completes.
fn compact_session_for_keyring(session: &AuthSession) -> AuthSession {
    let mut compact = session.clone();
    compact.accounts = session
        .active_account()
        .cloned()
        .map(|mut acc| {
            acc.avatar_url = None;
            vec![acc]
        })
        .unwrap_or_default();
    compact.cookies.retain(|k, _| {
        let up = k.to_ascii_uppercase();
        up.contains("SID")
            || up.starts_with("__SECURE-")
            || up.starts_with("__HOST-")
            || up == "LOGIN_INFO"
            || up == "PREF"
            || up == "VISITOR_INFO1_LIVE"
            || up == "ACCOUNT_CHOOSER"
            || up == "YSC"
            || up == "SOCS"
            || up == "CONSENT"
            || up == "OSID"
            || up == "LSID"
            || up == "NID"
            || up == "AEC"
            || up == "GAPS"
    });
    compact
}

fn split_chunks(data: &str, max_bytes: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut start = 0;
    while start < data.len() {
        let mut end = (start + max_bytes).min(data.len());
        while end > start && !data.is_char_boundary(end) {
            end -= 1;
        }
        chunks.push(data[start..end].to_string());
        start = end;
    }
    chunks
}

impl SessionStore for KeyringSessionStore {
    fn backend_name(&self) -> &'static str {
        #[cfg(target_os = "windows")]
        {
            "Windows Credential Manager"
        }
        #[cfg(target_os = "macos")]
        {
            "macOS Keychain"
        }
        #[cfg(target_os = "linux")]
        {
            "Linux Secret Service"
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
        {
            "OS Keyring"
        }
    }

    fn load(&self) -> Result<Option<AuthSession>, AuthError> {
        let root = Self::entry(KEYRING_USER)?;
        let raw = match root.get_password() {
            Ok(s) => s,
            Err(keyring::Error::NoEntry) => return Ok(None),
            Err(e) => return Err(AuthError::Keyring(e.to_string())),
        };

        let json = if let Ok(manifest) = serde_json::from_str::<ChunkManifest>(&raw) {
            let mut combined = String::new();
            for idx in 0..manifest.chunks.min(MAX_CHUNKS) {
                let part = Self::entry(&Self::part_key(idx))?;
                let piece = part
                    .get_password()
                    .map_err(|e| AuthError::Keyring(format!("missing session chunk {idx}: {e}")))?;
                combined.push_str(&piece);
            }
            combined
        } else {
            raw
        };

        let session: AuthSession = serde_json::from_str(&json)
            .map_err(|e| AuthError::Keyring(format!("corrupt keyring session: {e}")))?;
        Ok(Some(session))
    }

    fn save(&self, session: &AuthSession) -> Result<(), AuthError> {
        let compact = compact_session_for_keyring(session);
        let json = serde_json::to_string(&compact)
            .map_err(|e| AuthError::Keyring(format!("serialize failed: {e}")))?;

        let root = Self::entry(KEYRING_USER)?;
        if json.len() <= MAX_KEYRING_CHUNK_BYTES {
            root.set_password(&json)
                .map_err(|e| AuthError::Keyring(e.to_string()))?;
            return Ok(());
        }

        let chunks = split_chunks(&json, MAX_KEYRING_CHUNK_BYTES);
        if chunks.len() > MAX_CHUNKS {
            return Err(AuthError::Keyring(
                "session cookie payload exceeds maximum safe keyring chunks".into(),
            ));
        }

        for (idx, chunk) in chunks.iter().enumerate() {
            let part = Self::entry(&Self::part_key(idx))?;
            part.set_password(chunk)
                .map_err(|e| AuthError::Keyring(e.to_string()))?;
        }
        let manifest = serde_json::to_string(&ChunkManifest {
            chunks: chunks.len(),
        })
        .map_err(|e| AuthError::Keyring(e.to_string()))?;
        root.set_password(&manifest)
            .map_err(|e| AuthError::Keyring(e.to_string()))
    }

    fn clear(&self) -> Result<(), AuthError> {
        let root = Self::entry(KEYRING_USER)?;
        if let Ok(raw) = root.get_password()
            && let Ok(manifest) = serde_json::from_str::<ChunkManifest>(&raw)
        {
            for idx in 0..manifest.chunks.min(MAX_CHUNKS) {
                if let Ok(part) = Self::entry(&Self::part_key(idx)) {
                    let _ = part.delete_credential();
                }
            }
        }
        match root.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(AuthError::Keyring(e.to_string())),
        }
    }
}

/// Thread-safe in-memory session store for automated tests and ephemeral runs.
#[derive(Debug, Default)]
pub struct MemorySessionStore {
    inner: Mutex<Option<AuthSession>>,
}

impl SessionStore for MemorySessionStore {
    fn backend_name(&self) -> &'static str {
        "In-Memory Test Store"
    }

    fn load(&self) -> Result<Option<AuthSession>, AuthError> {
        Ok(self.inner.lock().clone())
    }

    fn save(&self, session: &AuthSession) -> Result<(), AuthError> {
        *self.inner.lock() = Some(session.clone());
        Ok(())
    }

    fn clear(&self) -> Result<(), AuthError> {
        *self.inner.lock() = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_and_reassembles_large_session_chunks() {
        let big = "a".repeat(3200);
        let parts = split_chunks(&big, MAX_KEYRING_CHUNK_BYTES);
        assert!(parts.len() >= 4);
        assert!(parts.iter().all(|p| p.len() <= MAX_KEYRING_CHUNK_BYTES));
        assert_eq!(parts.concat(), big);
    }

    #[test]
    fn compact_preserves_active_account_and_essential_cookies() {
        let mut cookies = std::collections::BTreeMap::new();
        cookies.insert("SAPISID".into(), "abc".into());
        cookies.insert("NID".into(), "nid_val".into());
        cookies.insert("RANDOM_TRACKER".into(), "drop_me".into());
        let mut session = AuthSession::from_cookies(cookies);
        session.accounts.push(gt_core::AccountProfile {
            name: "Listener".into(),
            handle: Some("@listener".into()),
            email: None,
            avatar_url: Some("https://example.com/huge.png".into()),
            auth_user: "0".into(),
            page_id: None,
            is_brand_account: false,
            is_selected: true,
        });

        let compact = compact_session_for_keyring(&session);
        assert!(compact.cookies.contains_key("SAPISID"));
        assert!(compact.cookies.contains_key("NID"));
        assert!(!compact.cookies.contains_key("RANDOM_TRACKER"));
        assert_eq!(compact.accounts.len(), 1);
        assert_eq!(compact.accounts[0].name, "Listener");
        assert!(compact.accounts[0].avatar_url.is_none());
    }
}
