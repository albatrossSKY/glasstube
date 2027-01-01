pub mod cookies;
pub mod sapisid;
pub mod store;
pub mod verify;
pub mod webview;

use thiserror::Error;

pub use cookies::parse_cookie_input;
pub use sapisid::{
    YTM_ORIGIN, apply_set_cookie_headers, build_authorization_header, build_innertube_headers,
    compute_sapisidhash,
};
pub use store::{
    ChunkedSessionStore, KeyringKvBackend, KeyringSessionStore, MemorySessionStore,
    OsKeyringBackend, SessionStore, compact_session_for_keyring,
};
pub use verify::{
    merge_discovered_accounts, parse_account_menu_response, refresh_session_cookies,
    verify_and_discover_accounts, verify_and_discover_accounts_with_endpoints,
};
pub use webview::{AUTH_RESULT_PREFIX, run_auth_webview_process, spawn_webview_sign_in};

#[derive(Debug, Error)]
pub enum AuthError {
    #[error("missing required YouTube Music auth cookie (SAPISID / __Secure-3PAPISID)")]
    MissingSapisid,

    #[error("could not parse cookies from the provided input: {0}")]
    InvalidCookieInput(String),

    #[error("sign-in window was closed before authentication completed")]
    Cancelled,

    #[error("YouTube Music rejected the session (HTTP {status}): {detail}")]
    SessionRejected { status: u16, detail: String },

    #[error("OS keyring error: {0}")]
    Keyring(String),

    #[error("network error while verifying session: {0}")]
    Network(#[from] reqwest::Error),

    #[error("webview sign-in helper error: {0}")]
    WebView(String),
}
