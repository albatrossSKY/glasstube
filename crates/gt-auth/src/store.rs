use gt_core::AuthSession;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::AuthError;

const KEYRING_SERVICE: &str = "io.glasstube.auth";
const KEYRING_USER: &str = "ytmusic_session_v1";
/// Windows Credential Manager enforces a 2560-byte (1280 UTF-16 char) credential blob cap.
/// Keeping each keyring entry <= 900 ASCII bytes guarantees safe storage on Windows, macOS & Linux.
const MAX_KEYRING_CHUNK_BYTES: usize = 900;
const MAX_CHUNKS: usize = 32;
const MAX_PERSISTED_ACCOUNTS: usize = 16;

/// Legacy v1 chunk manifest (backwards-compatible read path for existing installs).
#[derive(Debug, Serialize, Deserialize)]
struct ChunkManifestV1 {
    chunks: usize,
}

/// Transactional v2 copy-on-write manifest with alternating slot (`0` or `1`) and SHA-256 integrity hash.
#[derive(Debug, Serialize, Deserialize)]
struct ChunkManifestV2 {
    version: u8,
    slot: u8,
    chunks: usize,
    sha256: String,
}

/// Abstraction for secure credential persistence (OS keyring in production, in-memory in tests).
pub trait SessionStore: Send + Sync {
    fn backend_name(&self) -> &'static str;
    fn load(&self) -> Result<Option<AuthSession>, AuthError>;
    fn save(&self, session: &AuthSession) -> Result<(), AuthError>;
    fn clear(&self) -> Result<(), AuthError>;
}

/// Low-level key/value credential backend abstraction allowing deterministic fault-injection testing
/// of interrupted chunked keyring writes without touching the host OS keyring.
pub trait KeyringKvBackend: Send + Sync {
    fn backend_name(&self) -> &'static str;
    fn get(&self, key: &str) -> Result<Option<String>, AuthError>;
    fn set(&self, key: &str, value: &str) -> Result<(), AuthError>;
    fn delete(&self, key: &str) -> Result<(), AuthError>;
}

/// Native OS Keyring key/value backend (Windows Credential Manager, macOS Keychain, Linux Secret Service).
#[derive(Debug, Default)]
pub struct OsKeyringBackend;

impl OsKeyringBackend {
    fn entry(key: &str) -> Result<keyring::Entry, AuthError> {
        keyring::Entry::new(KEYRING_SERVICE, key).map_err(|e| AuthError::Keyring(e.to_string()))
    }
}

impl KeyringKvBackend for OsKeyringBackend {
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

    fn get(&self, key: &str) -> Result<Option<String>, AuthError> {
        let entry = Self::entry(key)?;
        match entry.get_password() {
            Ok(val) => Ok(Some(val)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(AuthError::Keyring(e.to_string())),
        }
    }

    fn set(&self, key: &str, value: &str) -> Result<(), AuthError> {
        let entry = Self::entry(key)?;
        entry
            .set_password(value)
            .map_err(|e| AuthError::Keyring(e.to_string()))
    }

    fn delete(&self, key: &str) -> Result<(), AuthError> {
        let entry = Self::entry(key)?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(AuthError::Keyring(e.to_string())),
        }
    }
}

/// Copy-on-write transactional chunked session store over any [`KeyringKvBackend`].
///
/// Saves write all chunks into the inactive slot (`g0` vs `g1`) and only commit the root manifest
/// (with a SHA-256 checksum) after every chunk succeeds. If a save is interrupted mid-write, the
/// previously committed generation stays 100% intact and verifiable.
#[derive(Debug)]
pub struct ChunkedSessionStore<B: KeyringKvBackend> {
    backend: B,
}

impl<B: KeyringKvBackend> ChunkedSessionStore<B> {
    pub fn new(backend: B) -> Self {
        Self { backend }
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    fn legacy_part_key(idx: usize) -> String {
        format!("{KEYRING_USER}_part_{idx}")
    }

    fn slot_part_key(slot: u8, idx: usize) -> String {
        format!("{KEYRING_USER}_g{}_part_{idx}", slot & 1)
    }

    fn active_v2_manifest(&self) -> Option<ChunkManifestV2> {
        let raw = self.backend.get(KEYRING_USER).ok()??;
        let m = serde_json::from_str::<ChunkManifestV2>(&raw).ok()?;
        (m.version == 2).then_some(m)
    }

    fn cleanup_slot_chunks(&self, slot: u8, count: usize) {
        for idx in 0..count.min(MAX_CHUNKS) {
            let _ = self.backend.delete(&Self::slot_part_key(slot, idx));
        }
    }

    fn cleanup_legacy_chunks(&self, count: usize) {
        for idx in 0..count.min(MAX_CHUNKS) {
            let _ = self.backend.delete(&Self::legacy_part_key(idx));
        }
    }
}

impl<B: KeyringKvBackend> SessionStore for ChunkedSessionStore<B> {
    fn backend_name(&self) -> &'static str {
        self.backend.backend_name()
    }

    fn load(&self) -> Result<Option<AuthSession>, AuthError> {
        let Some(raw) = self.backend.get(KEYRING_USER)? else {
            return Ok(None);
        };

        let json = if let Ok(v2) = serde_json::from_str::<ChunkManifestV2>(&raw)
            && v2.version == 2
        {
            if v2.chunks == 0 || v2.chunks > MAX_CHUNKS {
                return Err(AuthError::Keyring(format!(
                    "invalid v2 keyring chunk count: {}",
                    v2.chunks
                )));
            }
            let mut combined = String::new();
            for idx in 0..v2.chunks {
                let key = Self::slot_part_key(v2.slot, idx);
                let piece = self.backend.get(&key)?.ok_or_else(|| {
                    AuthError::Keyring(format!(
                        "missing session chunk {idx} in slot {}",
                        v2.slot & 1
                    ))
                })?;
                combined.push_str(&piece);
            }
            let actual_hash = sha256_hex(&combined);
            if actual_hash != v2.sha256 {
                return Err(AuthError::Keyring(
                    "keyring session checksum mismatch (possible truncation or tampering)".into(),
                ));
            }
            combined
        } else if let Ok(v1) = serde_json::from_str::<ChunkManifestV1>(&raw) {
            let mut combined = String::new();
            for idx in 0..v1.chunks.min(MAX_CHUNKS) {
                let key = Self::legacy_part_key(idx);
                let piece = self.backend.get(&key)?.ok_or_else(|| {
                    AuthError::Keyring(format!("missing legacy session chunk {idx}"))
                })?;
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
        let digest = sha256_hex(&json);

        let prev_raw = self.backend.get(KEYRING_USER).ok().flatten();
        let prev_v2 = prev_raw
            .as_deref()
            .and_then(|s| serde_json::from_str::<ChunkManifestV2>(s).ok())
            .filter(|m| m.version == 2);
        let prev_v1_chunks = prev_raw
            .as_deref()
            .and_then(|s| serde_json::from_str::<ChunkManifestV1>(s).ok())
            .map(|m| m.chunks);

        let next_slot: u8 = match &prev_v2 {
            Some(prev) => (prev.slot & 1) ^ 1,
            None => 0,
        };

        let chunks = split_chunks(&json, MAX_KEYRING_CHUNK_BYTES);
        if chunks.is_empty() || chunks.len() > MAX_CHUNKS {
            return Err(AuthError::Keyring(
                "session cookie payload exceeds maximum safe keyring chunks".into(),
            ));
        }

        // Phase 1: Write ALL chunks into the inactive shadow slot.
        // If any write fails mid-way, clean up the partial shadow chunks and leave root untouched!
        for (idx, chunk) in chunks.iter().enumerate() {
            let key = Self::slot_part_key(next_slot, idx);
            if let Err(err) = self.backend.set(&key, chunk) {
                self.cleanup_slot_chunks(next_slot, idx + 1);
                return Err(err);
            }
        }

        // Phase 2: Atomically commit root manifest pointing at the newly verified shadow slot.
        let manifest = serde_json::to_string(&ChunkManifestV2 {
            version: 2,
            slot: next_slot,
            chunks: chunks.len(),
            sha256: digest,
        })
        .map_err(|e| AuthError::Keyring(e.to_string()))?;

        if let Err(err) = self.backend.set(KEYRING_USER, &manifest) {
            self.cleanup_slot_chunks(next_slot, chunks.len());
            return Err(err);
        }

        // Phase 3: Best-effort cleanup of the previous slot & any legacy v1 chunks.
        if let Some(prev) = prev_v2 {
            self.cleanup_slot_chunks(prev.slot, prev.chunks);
        }
        if let Some(old_v1) = prev_v1_chunks {
            self.cleanup_legacy_chunks(old_v1);
        }
        Ok(())
    }

    fn clear(&self) -> Result<(), AuthError> {
        let prev_v2 = self.active_v2_manifest();
        // Delete root first so a crash during cleanup can never resurrect a signed-out session.
        let root_res = self.backend.delete(KEYRING_USER);

        // Sweep both v2 slots and legacy v1 keys so even orphaned chunks from past interrupted
        // saves are completely scrubbed from the OS keyring on Sign Out.
        let v2_sweep = prev_v2.map(|m| m.chunks).unwrap_or(0).max(MAX_CHUNKS);
        self.cleanup_slot_chunks(0, v2_sweep);
        self.cleanup_slot_chunks(1, v2_sweep);
        self.cleanup_legacy_chunks(MAX_CHUNKS);

        root_res
    }
}

/// Stores the serialized `AuthSession` encrypted inside the native OS keyring:
/// - Windows: Credential Manager (automatically chunked under the 2560-byte platform limit)
/// - macOS: Keychain
/// - Linux: Secret Service (GNOME Keyring / KWallet)
#[derive(Debug, Default)]
pub struct KeyringSessionStore;

impl KeyringSessionStore {
    fn inner() -> ChunkedSessionStore<OsKeyringBackend> {
        ChunkedSessionStore::new(OsKeyringBackend)
    }
}

impl SessionStore for KeyringSessionStore {
    fn backend_name(&self) -> &'static str {
        OsKeyringBackend.backend_name()
    }

    fn load(&self) -> Result<Option<AuthSession>, AuthError> {
        Self::inner().load()
    }

    fn save(&self, session: &AuthSession) -> Result<(), AuthError> {
        Self::inner().save(session)
    }

    fn clear(&self) -> Result<(), AuthError> {
        Self::inner().clear()
    }
}

/// Strips non-essential tracking cookies and bulky avatar URLs before keyring storage while
/// preserving **all** discovered personal & Brand Account summaries (up to 16 accounts) so
/// multi-account switching survives restarts, offline launches, and cookie rotations cleanly.
pub fn compact_session_for_keyring(session: &AuthSession) -> AuthSession {
    let mut compact = session.clone();
    compact.accounts = session
        .accounts
        .iter()
        .take(MAX_PERSISTED_ACCOUNTS)
        .cloned()
        .map(|mut acc| {
            acc.avatar_url = None;
            acc.is_selected = acc.auth_user == session.auth_user && acc.page_id == session.page_id;
            acc
        })
        .collect();
    if !compact.accounts.is_empty() && !compact.accounts.iter().any(|a| a.is_selected) {
        compact.accounts[0].is_selected = true;
    }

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

fn sha256_hex(data: &str) -> String {
    let digest = Sha256::digest(data.as_bytes());
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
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
    use std::collections::{BTreeMap, HashMap};

    use gt_core::AccountProfile;

    use super::*;

    /// In-memory KV backend with deterministic write-fault injection for testing interrupted saves.
    #[derive(Default)]
    struct FaultInjectingKvBackend {
        map: Mutex<HashMap<String, String>>,
        fail_on_write_num: Mutex<Option<usize>>,
        writes_seen: Mutex<usize>,
    }

    impl FaultInjectingKvBackend {
        fn set_fail_on_nth_write(&self, nth: Option<usize>) {
            *self.writes_seen.lock() = 0;
            *self.fail_on_write_num.lock() = nth;
        }

        fn key_count(&self) -> usize {
            self.map.lock().len()
        }

        fn raw_set(&self, k: &str, v: &str) {
            self.map.lock().insert(k.to_string(), v.to_string());
        }
    }

    impl KeyringKvBackend for FaultInjectingKvBackend {
        fn backend_name(&self) -> &'static str {
            "Fault-Injecting Test Keyring"
        }

        fn get(&self, key: &str) -> Result<Option<String>, AuthError> {
            Ok(self.map.lock().get(key).cloned())
        }

        fn set(&self, key: &str, value: &str) -> Result<(), AuthError> {
            let mut count = self.writes_seen.lock();
            *count += 1;
            if *self.fail_on_write_num.lock() == Some(*count) {
                return Err(AuthError::Keyring(format!(
                    "simulated interrupted write #{count} on {key}"
                )));
            }
            self.map.lock().insert(key.to_string(), value.to_string());
            Ok(())
        }

        fn delete(&self, key: &str) -> Result<(), AuthError> {
            self.map.lock().remove(key);
            Ok(())
        }
    }

    fn large_multi_account_session(sapisid: &str, active_page: Option<&str>) -> AuthSession {
        let mut cookies = BTreeMap::new();
        cookies.insert("SAPISID".into(), sapisid.into());
        cookies.insert("__Secure-3PAPISID".into(), sapisid.into());
        cookies.insert("__Secure-1PSID".into(), "x".repeat(750));
        cookies.insert("__Secure-3PSID".into(), "y".repeat(750));
        cookies.insert("LOGIN_INFO".into(), "z".repeat(650));
        let mut session = AuthSession::from_cookies(cookies);
        session.auth_user = "0".into();
        session.page_id = active_page.map(ToString::to_string);
        session.accounts = vec![
            AccountProfile {
                name: "Primary Listener".into(),
                handle: Some("@primary".into()),
                email: Some("primary@example.com".into()),
                avatar_url: Some("https://yt3.ggpht.com/a.jpg".into()),
                auth_user: "0".into(),
                page_id: None,
                is_brand_account: false,
                is_selected: active_page.is_none(),
            },
            AccountProfile {
                name: "Synthwave Brand".into(),
                handle: Some("@synthbrand".into()),
                email: None,
                avatar_url: Some("https://yt3.ggpht.com/b.jpg".into()),
                auth_user: "0".into(),
                page_id: Some("104455667788".into()),
                is_brand_account: true,
                is_selected: active_page == Some("104455667788"),
            },
        ];
        session
    }

    #[test]
    fn splits_and_reassembles_large_session_chunks() {
        let big = "a".repeat(3200);
        let parts = split_chunks(&big, MAX_KEYRING_CHUNK_BYTES);
        assert!(parts.len() >= 4);
        assert!(parts.iter().all(|p| p.len() <= MAX_KEYRING_CHUNK_BYTES));
        assert_eq!(parts.concat(), big);
    }

    #[test]
    fn compact_preserves_all_accounts_and_essential_cookies() {
        let mut session = large_multi_account_session("abc", Some("104455667788"));
        session.cookies.insert("NID".into(), "nid_val".into());
        session
            .cookies
            .insert("RANDOM_TRACKER".into(), "drop_me".into());

        let compact = compact_session_for_keyring(&session);
        assert!(compact.cookies.contains_key("SAPISID"));
        assert!(compact.cookies.contains_key("NID"));
        assert!(!compact.cookies.contains_key("RANDOM_TRACKER"));
        assert_eq!(compact.accounts.len(), 2);
        assert_eq!(compact.accounts[0].name, "Primary Listener");
        assert!(!compact.accounts[0].is_selected);
        assert_eq!(compact.accounts[1].name, "Synthwave Brand");
        assert!(compact.accounts[1].is_selected);
        assert!(compact.accounts.iter().all(|a| a.avatar_url.is_none()));
    }

    #[test]
    fn interrupted_credential_save_preserves_previous_generation_and_recovers_cleanly() {
        let store = ChunkedSessionStore::new(FaultInjectingKvBackend::default());

        // 1. Save initial multi-account session (commits into slot 0)
        let s1 = large_multi_account_session("sapisid_gen1", None);
        store.save(&s1).expect("initial save");
        let loaded1 = store.load().expect("load gen1").expect("present");
        assert_eq!(loaded1.primary_sapisid(), Some("sapisid_gen1"));
        assert_eq!(loaded1.accounts.len(), 2);

        // 2. Inject a failure on the 2nd chunk write during a rotated-cookie + account-switch save!
        store.backend().set_fail_on_nth_write(Some(2));
        let s2 = large_multi_account_session("sapisid_gen2_rotated", Some("104455667788"));
        let err = store.save(&s2).expect_err("interrupted save must fail");
        assert!(err.to_string().contains("simulated interrupted write #2"));

        // 3. Previously committed session in slot 0 MUST still load intact with zero corruption!
        let survived = store.load().expect("gen1 must survive").expect("present");
        assert_eq!(survived.primary_sapisid(), Some("sapisid_gen1"));
        assert_eq!(survived.page_id, None);
        assert_eq!(survived.accounts.len(), 2);

        // 4. Retry save without fault -> commits cleanly into slot 1 & deletes slot 0 chunks!
        store.backend().set_fail_on_nth_write(None);
        store.save(&s2).expect("retry save succeeds");
        let loaded2 = store.load().expect("load gen2").expect("present");
        assert_eq!(loaded2.primary_sapisid(), Some("sapisid_gen2_rotated"));
        assert_eq!(loaded2.page_id.as_deref(), Some("104455667788"));
        assert_eq!(loaded2.accounts.len(), 2);
        assert!(loaded2.accounts[1].is_selected);

        // 5. Tampering with a chunk must be caught by SHA-256 verification!
        store.backend().raw_set(
            &ChunkedSessionStore::<FaultInjectingKvBackend>::slot_part_key(1, 0),
            "TAMPERED",
        );
        let tamper_err = store.load().expect_err("tampered chunk must be rejected");
        assert!(tamper_err.to_string().contains("checksum mismatch"));

        // 6. Sign Out clear() must delete EVERY single root & chunk key!
        store.clear().expect("clear succeeds");
        assert_eq!(store.backend().key_count(), 0);
        assert!(store.load().expect("empty load").is_none());
    }

    #[test]
    fn loads_legacy_v1_chunked_manifest_and_upgrades_cleanly_to_v2() {
        let store = ChunkedSessionStore::new(FaultInjectingKvBackend::default());
        let session = large_multi_account_session("legacy_sapisid", None);
        let json = serde_json::to_string(&session).unwrap();
        let chunks = split_chunks(&json, MAX_KEYRING_CHUNK_BYTES);
        for (i, ch) in chunks.iter().enumerate() {
            store
                .backend()
                .raw_set(&format!("{KEYRING_USER}_part_{i}"), ch);
        }
        store
            .backend()
            .raw_set(KEYRING_USER, &format!(r#"{{"chunks":{}}}"#, chunks.len()));

        let loaded = store.load().expect("legacy v1 load").expect("present");
        assert_eq!(loaded.primary_sapisid(), Some("legacy_sapisid"));

        // Saving upgrades to v2 and cleans up legacy v1 keys!
        store.save(&loaded).expect("upgrade to v2");
        assert!(
            store
                .backend()
                .get(&format!("{KEYRING_USER}_part_0"))
                .unwrap()
                .is_none()
        );
        let reloaded = store.load().expect("v2 reload").expect("present");
        assert_eq!(reloaded.primary_sapisid(), Some("legacy_sapisid"));
    }
}
