use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use gt_core::AuthSession;
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::window::WindowBuilder;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use wry::{WebContext, WebViewBuilder};

use crate::AuthError;
use crate::sapisid::{DESKTOP_USER_AGENT, YTM_ORIGIN};

/// Stdout line prefix emitted by the ephemeral `--auth-webview` helper subprocess.
pub const AUTH_RESULT_PREFIX: &str = "GLASSTUBE_AUTH_JSON:";

const GOOGLE_SIGNIN_URL: &str = "https://accounts.google.com/ServiceLogin?service=youtube&uilel=3&continue=https%3A%2F%2Fmusic.youtube.com%2F&hl=en";
const YT_WWW_ORIGIN: &str = "https://www.youtube.com";

/// Runs inside the `glasstube --auth-webview` subprocess.
///
/// Opens a native system WebView (WebView2 / WebKitGTK / WKWebView) backed by a persistent
/// app-scoped profile directory (`profile_dir`, deleted only on explicit Sign Out) so Google
/// issues standard long-lived desktop cookies rather than short-lived incognito cookies.
/// Waits until the user completes sign-in (supporting Passkeys, 2FA, and Brand Accounts) and
/// lands on `music.youtube.com` with valid `SAPISID` cookies, prints the JSON session to stdout,
/// and exits so 100% of WebView memory is immediately reclaimed by the OS.
pub fn run_auth_webview_process(profile_dir: Option<PathBuf>) -> Result<(), AuthError> {
    if let Some(dir) = &profile_dir {
        let _ = std::fs::create_dir_all(dir);
    }

    let event_loop = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title("Sign in to YouTube Music — GlassTube")
        .with_inner_size(LogicalSize::new(520.0, 740.0))
        .with_resizable(true)
        .build(&event_loop)
        .map_err(|e| AuthError::WebView(format!("failed creating sign-in window: {e}")))?;

    let mut web_context = WebContext::new(profile_dir);
    let builder = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_url(GOOGLE_SIGNIN_URL)
        .with_user_agent(DESKTOP_USER_AGENT);

    #[cfg(target_os = "linux")]
    let webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let vbox = window
            .default_vbox()
            .ok_or_else(|| AuthError::WebView("missing GTK vbox on Linux window".into()))?;
        builder
            .build_gtk(vbox)
            .map_err(|e| AuthError::WebView(format!("failed initializing WebKitGTK: {e}")))?
    };

    #[cfg(not(target_os = "linux"))]
    let webview = builder
        .build(&window)
        .map_err(|e| AuthError::WebView(format!("failed initializing native WebView: {e}")))?;

    let mut last_poll = Instant::now();
    let mut ytm_landed_at: Option<Instant> = None;
    let mut emitted = false;

    event_loop.run(move |event, _, control_flow| {
        let _keep_context_alive = &web_context;
        *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(350));

        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control_flow = ControlFlow::Exit;
            }
            Event::MainEventsCleared => {
                if emitted || last_poll.elapsed() < Duration::from_millis(400) {
                    return;
                }
                last_poll = Instant::now();

                let current_url = webview.url().unwrap_or_default();
                let on_ytm = current_url.starts_with("https://music.youtube.com");
                if !on_ytm {
                    ytm_landed_at = None;
                    return;
                }

                // Give YouTube Music ~1.2s after landing to finish setting rotating session cookies
                // (__Secure-1PSIDTS, SIDCC, LOGIN_INFO, etc.) before reading & closing.
                let landed = *ytm_landed_at.get_or_insert_with(Instant::now);
                if landed.elapsed() < Duration::from_millis(1200) {
                    return;
                }

                let mut map = BTreeMap::new();
                for origin in [YT_WWW_ORIGIN, YTM_ORIGIN] {
                    if let Ok(raw_cookies) = webview.cookies_for_url(origin) {
                        for cookie in raw_cookies {
                            let name = cookie.name().trim();
                            let val = cookie.value().trim();
                            if !name.is_empty() && !val.is_empty() {
                                map.insert(name.to_string(), val.to_string());
                            }
                        }
                    }
                }

                if !map.is_empty() {
                    let session = AuthSession::from_cookies(map);
                    let has_session_id = session.cookies.contains_key("SID")
                        || session.cookies.contains_key("__Secure-3PSID")
                        || session.cookies.contains_key("__Secure-1PSID");

                    if session.primary_sapisid().is_some()
                        && has_session_id
                        && let Ok(serialized) = serde_json::to_string(&session)
                    {
                        let mut out = std::io::stdout().lock();
                        let _ = writeln!(out, "{AUTH_RESULT_PREFIX}{serialized}");
                        let _ = out.flush();
                        emitted = true;
                        *control_flow = ControlFlow::Exit;
                    }
                }
            }
            _ => {}
        }
    });
}

/// Spawns `glasstube --auth-webview` from the main GUI process and awaits the captured session.
pub async fn spawn_webview_sign_in(profile_dir: Option<&Path>) -> Result<AuthSession, AuthError> {
    let exe = std::env::current_exe()
        .map_err(|e| AuthError::WebView(format!("cannot locate current executable: {e}")))?;

    let mut cmd = Command::new(exe);
    cmd.arg("--auth-webview");
    if let Some(dir) = profile_dir {
        cmd.arg("--profile-dir").arg(dir);
    }

    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| AuthError::WebView(format!("failed launching sign-in helper: {e}")))?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| AuthError::WebView("missing helper stdout pipe".into()))?;

    let mut lines = BufReader::new(stdout).lines();
    let mut captured: Option<AuthSession> = None;

    while let Ok(Some(line)) = lines.next_line().await {
        if let Some(json_str) = line.strip_prefix(AUTH_RESULT_PREFIX) {
            let session: AuthSession = serde_json::from_str(json_str)
                .map_err(|e| AuthError::WebView(format!("invalid session payload: {e}")))?;
            captured = Some(session);
            break;
        }
    }

    let _ = child.wait().await;
    captured.ok_or(AuthError::Cancelled)
}
