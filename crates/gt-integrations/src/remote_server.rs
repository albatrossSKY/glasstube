use std::collections::HashMap;
use std::net::{IpAddr, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use gt_core::RemoteServerStatus;
use parking_lot::Mutex;
use qrcode::{Color as QrColor, QrCode};
use rand::Rng;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;
use tracing::{info, warn};

use crate::control_bus::{ControlBus, ControlBusCommand};

const REMOTE_HTML: &str = include_str!("../assets/remote.html");
const OBS_OVERLAY_HTML: &str = include_str!("../assets/obs_overlay.html");

/// Maximum consecutive wrong PIN attempts per IP before temporary lockout.
const MAX_PIN_ATTEMPTS: u32 = 5;
/// Sliding window for counting failed PIN attempts per IP.
const ATTEMPT_WINDOW: Duration = Duration::from_secs(300);
/// Lockout duration enforced after `MAX_PIN_ATTEMPTS` wrong guesses.
const LOCKOUT_DURATION: Duration = Duration::from_secs(60);

/// Generates a square boolean QR code matrix `(side_len, dark_modules)` for crisp native UI rendering.
pub fn generate_qr_matrix(data: &str) -> Option<(usize, Vec<bool>)> {
    let code = QrCode::new(data.as_bytes()).ok()?;
    let width = code.width();
    let modules = code
        .into_colors()
        .into_iter()
        .map(|c| c == QrColor::Dark)
        .collect();
    Some((width, modules))
}

/// Detects the machine's primary non-loopback LAN IPv4 address without sending network traffic.
pub fn detect_lan_ipv4() -> String {
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0")
        && sock.connect("8.8.8.8:80").is_ok()
        && let Ok(addr) = sock.local_addr()
        && let IpAddr::V4(v4) = addr.ip()
        && !v4.is_loopback()
    {
        return v4.to_string();
    }
    "127.0.0.1".to_string()
}

fn generate_fallback_pin() -> String {
    let mut rng = rand::rngs::OsRng;
    let code: u32 = rng.gen_range(0..1_000_000);
    format!("{code:06}")
}

/// Constant-time string comparison to avoid PIN timing side-channels.
fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[derive(Debug, Clone)]
struct FailureEntry {
    failures: u32,
    window_start: Instant,
    locked_until: Option<Instant>,
}

/// Per-IP brute-force protection for pairing PIN verification.
#[derive(Debug, Default)]
struct PinRateLimiter {
    entries: Mutex<HashMap<IpAddr, FailureEntry>>,
}

impl PinRateLimiter {
    /// Returns `Some(retry_after_secs)` if the IP is currently locked out.
    fn check_locked(&self, ip: IpAddr) -> Option<u64> {
        let mut map = self.entries.lock();
        let now = Instant::now();
        if let Some(entry) = map.get_mut(&ip)
            && let Some(until) = entry.locked_until
        {
            if now < until {
                return Some(until.saturating_duration_since(now).as_secs().max(1));
            }
            // Lockout expired — reset counter.
            entry.failures = 0;
            entry.locked_until = None;
            entry.window_start = now;
        }
        None
    }

    /// Records a failed PIN guess and returns `Some(retry_after_secs)` if this guess triggered lockout.
    fn record_failure(&self, ip: IpAddr) -> Option<u64> {
        let mut map = self.entries.lock();
        let now = Instant::now();
        if map.len() > 1024 {
            map.retain(|_, v| {
                now.saturating_duration_since(v.window_start) < ATTEMPT_WINDOW
                    || v.locked_until.is_some_and(|u| now < u)
            });
        }
        let entry = map.entry(ip).or_insert(FailureEntry {
            failures: 0,
            window_start: now,
            locked_until: None,
        });
        if now.saturating_duration_since(entry.window_start) >= ATTEMPT_WINDOW {
            entry.failures = 0;
            entry.window_start = now;
        }
        entry.failures = entry.failures.saturating_add(1);
        if entry.failures >= MAX_PIN_ATTEMPTS {
            let until = now + LOCKOUT_DURATION;
            entry.locked_until = Some(until);
            return Some(LOCKOUT_DURATION.as_secs());
        }
        None
    }

    /// Clears failure history for an IP after a valid PIN is presented.
    fn record_success(&self, ip: IpAddr) {
        self.entries.lock().remove(&ip);
    }
}

/// Shared security policy for an active `RemoteServerHandle`.
struct RemoteSecurity {
    pin: String,
    allowed_origins: Vec<String>,
    rate_limiter: PinRateLimiter,
}

impl RemoteSecurity {
    fn new(pin: String, lan_host: &str, bound_port: u16) -> Self {
        let mut allowed_origins = vec![
            format!("http://127.0.0.1:{bound_port}"),
            format!("http://localhost:{bound_port}"),
            format!("http://[::1]:{bound_port}"),
        ];
        let lan_origin = format!("http://{lan_host}:{bound_port}");
        if !allowed_origins.contains(&lan_origin) {
            allowed_origins.push(lan_origin);
        }
        Self {
            pin,
            allowed_origins,
            rate_limiter: PinRateLimiter::default(),
        }
    }

    /// Validates an HTTP `Origin` header against the exact origins served by this GlassTube instance.
    /// Rejects any browser website trying to issue cross-origin requests or hijack WebSockets.
    fn is_allowed_origin(&self, origin: &str) -> bool {
        let normalized = origin.trim().trim_end_matches('/').to_ascii_lowercase();
        self.allowed_origins.iter().any(|a| a == &normalized)
    }

    /// Verifies `supplied_pin` for `peer_ip` with constant-time comparison and brute-force lockout.
    fn verify_pin(&self, peer_ip: IpAddr, supplied_pin: &str) -> Result<(), PinAuthError> {
        if let Some(retry_after) = self.rate_limiter.check_locked(peer_ip) {
            return Err(PinAuthError::LockedOut { retry_after });
        }
        if constant_time_eq(supplied_pin, &self.pin) {
            self.rate_limiter.record_success(peer_ip);
            Ok(())
        } else if let Some(retry_after) = self.rate_limiter.record_failure(peer_ip) {
            warn!(%peer_ip, "Phone LAN Remote locked out IP after repeated wrong PIN attempts");
            Err(PinAuthError::LockedOut { retry_after })
        } else {
            Err(PinAuthError::InvalidPin)
        }
    }
}

enum PinAuthError {
    InvalidPin,
    LockedOut { retry_after: u64 },
}

enum CorsPolicy<'a> {
    /// Read-only public endpoints (e.g. `/api/now-playing` for external OBS / stream tools).
    PublicReadOnly,
    /// Same-origin protected endpoints (`POST /api/cmd`, `OPTIONS`): echo only verified local origins.
    StrictSameOrigin(Option<&'a str>),
}

/// Active LAN HTTP + WebSocket server hosting the Phone Web Remote (`/`),
/// OBS/Twitch Streamer Overlay (`/overlay`), and `/api/now-playing` JSON endpoint.
pub struct RemoteServerHandle {
    shutdown_tx: Option<oneshot::Sender<()>>,
    pub status: RemoteServerStatus,
    /// The active non-empty pairing PIN enforced by this server instance.
    pub active_pin: String,
}

impl RemoteServerHandle {
    /// Starts the LAN server on `0.0.0.0:{port}`, sharing live snapshots & commands with `bus`.
    /// A non-empty PIN (at least 4 characters) is always enforced; if a blank/short PIN is passed,
    /// a fresh 6-digit OS-random PIN is automatically generated.
    pub async fn start(bus: ControlBus, port: u16, pin: String) -> anyhow::Result<Self> {
        let listener = TcpListener::bind(("0.0.0.0", port)).await?;
        let bound_port = listener.local_addr()?.port();
        let host = detect_lan_ipv4();
        let mut pin_clean: String = pin.trim().chars().take(12).collect();
        if pin_clean.len() < 4 {
            pin_clean = generate_fallback_pin();
            warn!("Phone LAN Remote started with blank/short PIN — auto-generated a 6-digit PIN");
        }

        let status = RemoteServerStatus {
            running: true,
            remote_url: format!("http://{host}:{bound_port}"),
            obs_overlay_url: format!("http://{host}:{bound_port}/overlay"),
            api_url: format!("http://{host}:{bound_port}/api/now-playing"),
            pin_required: true,
            error: None,
        };

        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
        let security = Arc::new(RemoteSecurity::new(pin_clean.clone(), &host, bound_port));

        info!(
            remote_url = %status.remote_url,
            obs_overlay_url = %status.obs_overlay_url,
            pin_required = true,
            "started hardened GlassTube Phone LAN Remote & OBS Overlay server"
        );

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => {
                        info!("shutting down LAN Phone Remote & OBS Overlay server");
                        break;
                    }
                    accept_res = listener.accept() => {
                        let Ok((stream, peer)) = accept_res else {
                            break;
                        };
                        let bus_c = bus.clone();
                        let sec_c = Arc::clone(&security);
                        tokio::spawn(async move {
                            if let Err(err) = handle_connection(stream, peer.ip(), bus_c, sec_c).await {
                                warn!("remote server connection error: {err}");
                            }
                        });
                    }
                }
            }
        });

        Ok(Self {
            shutdown_tx: Some(shutdown_tx),
            status,
            active_pin: pin_clean,
        })
    }

    /// Gracefully shuts down the background listener task.
    pub fn stop(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for RemoteServerHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

async fn handle_connection(
    mut stream: TcpStream,
    peer_ip: IpAddr,
    bus: ControlBus,
    security: Arc<RemoteSecurity>,
) -> anyhow::Result<()> {
    let mut peek_buf = [0u8; 4096];
    let n = stream.peek(&mut peek_buf).await?;
    if n == 0 {
        return Ok(());
    }
    let head = String::from_utf8_lossy(&peek_buf[..n]);
    let first_line = head.lines().next().unwrap_or("");
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let raw_target = parts.next().unwrap_or("/");
    let (path, query) = raw_target.split_once('?').unwrap_or((raw_target, ""));

    let is_ws_upgrade = head.lines().any(|l| {
        let lower = l.to_ascii_lowercase();
        lower.starts_with("upgrade:") && lower.contains("websocket")
    });

    if is_ws_upgrade && path == "/ws" {
        let readonly = query_param(query, "readonly").as_deref() == Some("1");
        let origin = extract_header(&head, "origin");

        // Block cross-site WebSocket hijacking (CSWSH) from arbitrary websites open in the browser.
        if !readonly
            && let Some(ref orig) = origin
            && !security.is_allowed_origin(orig)
        {
            warn!(%peer_ip, origin = %orig, "rejected cross-origin WebSocket upgrade to Phone Remote");
            write_http_response(
                &mut stream,
                "403 Forbidden",
                "application/json; charset=utf-8",
                r#"{"error":"forbidden_origin"}"#,
                CorsPolicy::StrictSameOrigin(None),
                None,
            )
            .await?;
            return Ok(());
        }

        if !readonly {
            let supplied_pin = query_param(query, "pin").unwrap_or_default();
            match security.verify_pin(peer_ip, &supplied_pin) {
                Ok(()) => {}
                Err(PinAuthError::InvalidPin) => {
                    write_http_response(
                        &mut stream,
                        "401 Unauthorized",
                        "application/json; charset=utf-8",
                        r#"{"error":"invalid_pin"}"#,
                        CorsPolicy::StrictSameOrigin(origin.as_deref()),
                        None,
                    )
                    .await?;
                    return Ok(());
                }
                Err(PinAuthError::LockedOut { retry_after }) => {
                    let body = format!(
                        r#"{{"error":"too_many_attempts","retry_after_secs":{retry_after}}}"#
                    );
                    write_http_response(
                        &mut stream,
                        "429 Too Many Requests",
                        "application/json; charset=utf-8",
                        &body,
                        CorsPolicy::StrictSameOrigin(origin.as_deref()),
                        Some(retry_after),
                    )
                    .await?;
                    return Ok(());
                }
            }
        }

        let ws = accept_async(stream).await?;
        let (mut sink, mut reader) = ws.split();

        if let Ok(init_json) = serde_json::to_string(&bus.snapshot().await) {
            let _ = sink.send(Message::Text(init_json.into())).await;
        }

        let mut rx = bus.subscribe_json();
        let writer = tokio::spawn(async move {
            while let Ok(payload) = rx.recv().await {
                if sink.send(Message::Text(payload.into())).await.is_err() {
                    break;
                }
            }
        });

        while let Some(Ok(msg)) = reader.next().await {
            match msg {
                Message::Text(txt) if !readonly => {
                    if let Ok(cmd) = serde_json::from_str::<ControlBusCommand>(&txt) {
                        bus.dispatch_command(cmd);
                    }
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
        writer.abort();
        return Ok(());
    }

    // Consume HTTP request headers (+ body for POST).
    let mut req_buf = vec![0u8; 8192];
    let read_n = stream.read(&mut req_buf).await?;
    let req_text = String::from_utf8_lossy(&req_buf[..read_n]);
    let origin = extract_header(&req_text, "origin");

    match (method, path) {
        ("OPTIONS", "/api/now-playing") => {
            write_http_response(
                &mut stream,
                "204 No Content",
                "text/plain",
                "",
                CorsPolicy::PublicReadOnly,
                None,
            )
            .await?;
        }
        ("OPTIONS", _) => {
            if let Some(ref orig) = origin
                && !security.is_allowed_origin(orig)
            {
                write_http_response(
                    &mut stream,
                    "403 Forbidden",
                    "application/json; charset=utf-8",
                    r#"{"error":"forbidden_origin"}"#,
                    CorsPolicy::StrictSameOrigin(None),
                    None,
                )
                .await?;
                return Ok(());
            }
            write_http_response(
                &mut stream,
                "204 No Content",
                "text/plain",
                "",
                CorsPolicy::StrictSameOrigin(origin.as_deref()),
                None,
            )
            .await?;
        }
        ("GET", "/" | "/index.html") => {
            write_http_response(
                &mut stream,
                "200 OK",
                "text/html; charset=utf-8",
                REMOTE_HTML,
                CorsPolicy::StrictSameOrigin(None),
                None,
            )
            .await?;
        }
        ("GET", "/overlay" | "/obs") => {
            write_http_response(
                &mut stream,
                "200 OK",
                "text/html; charset=utf-8",
                OBS_OVERLAY_HTML,
                CorsPolicy::StrictSameOrigin(None),
                None,
            )
            .await?;
        }
        ("GET", "/api/now-playing") => {
            let json = serde_json::to_string(&bus.snapshot().await)?;
            write_http_response(
                &mut stream,
                "200 OK",
                "application/json; charset=utf-8",
                &json,
                CorsPolicy::PublicReadOnly,
                None,
            )
            .await?;
        }
        ("POST", "/api/cmd") => {
            if let Some(ref orig) = origin
                && !security.is_allowed_origin(orig)
            {
                warn!(%peer_ip, origin = %orig, "rejected cross-origin POST /api/cmd");
                write_http_response(
                    &mut stream,
                    "403 Forbidden",
                    "application/json; charset=utf-8",
                    r#"{"error":"forbidden_origin"}"#,
                    CorsPolicy::StrictSameOrigin(None),
                    None,
                )
                .await?;
                return Ok(());
            }
            let allowed_orig = origin.as_deref().filter(|o| security.is_allowed_origin(o));
            let hdr_pin = extract_header(&req_text, "x-glasstube-pin").unwrap_or_default();
            match security.verify_pin(peer_ip, &hdr_pin) {
                Ok(()) => {}
                Err(PinAuthError::InvalidPin) => {
                    write_http_response(
                        &mut stream,
                        "401 Unauthorized",
                        "application/json; charset=utf-8",
                        r#"{"error":"invalid_pin"}"#,
                        CorsPolicy::StrictSameOrigin(allowed_orig),
                        None,
                    )
                    .await?;
                    return Ok(());
                }
                Err(PinAuthError::LockedOut { retry_after }) => {
                    let body = format!(
                        r#"{{"error":"too_many_attempts","retry_after_secs":{retry_after}}}"#
                    );
                    write_http_response(
                        &mut stream,
                        "429 Too Many Requests",
                        "application/json; charset=utf-8",
                        &body,
                        CorsPolicy::StrictSameOrigin(allowed_orig),
                        Some(retry_after),
                    )
                    .await?;
                    return Ok(());
                }
            }
            let body = req_text
                .split_once("\r\n\r\n")
                .map(|(_, b)| b)
                .unwrap_or("");
            if let Ok(cmd) = serde_json::from_str::<ControlBusCommand>(body.trim()) {
                bus.dispatch_command(cmd);
                write_http_response(
                    &mut stream,
                    "200 OK",
                    "application/json; charset=utf-8",
                    r#"{"ok":true}"#,
                    CorsPolicy::StrictSameOrigin(allowed_orig),
                    None,
                )
                .await?;
            } else {
                write_http_response(
                    &mut stream,
                    "400 Bad Request",
                    "application/json; charset=utf-8",
                    r#"{"error":"invalid_command"}"#,
                    CorsPolicy::StrictSameOrigin(allowed_orig),
                    None,
                )
                .await?;
            }
        }
        _ => {
            write_http_response(
                &mut stream,
                "404 Not Found",
                "text/plain; charset=utf-8",
                "GlassTube Remote: Not Found",
                CorsPolicy::StrictSameOrigin(None),
                None,
            )
            .await?;
        }
    }

    Ok(())
}

async fn write_http_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &str,
    cors: CorsPolicy<'_>,
    retry_after: Option<u64>,
) -> anyhow::Result<()> {
    let cors_headers = match cors {
        CorsPolicy::PublicReadOnly => {
            "Access-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, OPTIONS\r\n"
                .to_string()
        }
        CorsPolicy::StrictSameOrigin(Some(orig)) => format!(
            "Access-Control-Allow-Origin: {orig}\r\n\
             Vary: Origin\r\n\
             Access-Control-Allow-Methods: GET, POST, OPTIONS\r\n\
             Access-Control-Allow-Headers: Content-Type, X-GlassTube-Pin\r\n"
        ),
        CorsPolicy::StrictSameOrigin(None) => "Vary: Origin\r\n".to_string(),
    };
    let retry_header = retry_after
        .map(|s| format!("Retry-After: {s}\r\n"))
        .unwrap_or_default();
    let resp = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         {cors_headers}\
         {retry_header}\
         X-GlassTube-Pin-Required: 1\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.flush().await?;
    Ok(())
}

fn query_param(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        if k == key { Some(v.to_string()) } else { None }
    })
}

fn extract_header(req: &str, name: &str) -> Option<String> {
    let target = format!("{}:", name.to_ascii_lowercase());
    req.lines().find_map(|line| {
        let lower = line.to_ascii_lowercase();
        if lower.starts_with(&target) {
            Some(line[target.len()..].trim().to_string())
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use tokio_tungstenite::connect_async;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    use super::*;
    use crate::control_bus::ControlBusSnapshot;

    #[test]
    fn generates_valid_square_qr_matrix() {
        let (side, modules) = generate_qr_matrix("http://192.168.1.42:17990").expect("qr matrix");
        assert!(side >= 21, "QR v1 is at least 21x21");
        assert_eq!(modules.len(), side * side);
        assert!(modules.iter().any(|&m| m));
        assert!(modules.iter().any(|&m| !m));
    }

    #[tokio::test]
    async fn blank_pin_auto_generates_six_digit_pin() {
        let (bus, _rx) = ControlBus::start().await.expect("start bus");
        let handle = RemoteServerHandle::start(bus, 0, String::new())
            .await
            .expect("start remote with blank pin");
        assert!(handle.status.pin_required);
        assert_eq!(handle.active_pin.len(), 6);
        assert!(handle.active_pin.chars().all(|c| c.is_ascii_digit()));
        handle.stop();
    }

    #[tokio::test]
    async fn remote_server_serves_pages_json_obs_and_pin_protected_ws() {
        let (bus, mut cmd_rx) = ControlBus::start().await.expect("start bus");
        bus.publish(ControlBusSnapshot {
            title: "Digital Love".into(),
            artist: "Daft Punk".into(),
            is_playing: true,
            ..Default::default()
        })
        .await;

        let handle = RemoteServerHandle::start(bus.clone(), 0, "424242".into())
            .await
            .expect("start remote");
        let port: u16 = handle
            .status
            .remote_url
            .rsplit(':')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let base = format!("http://127.0.0.1:{port}");
        let http = reqwest::Client::new();

        // 1. Mobile Web Remote HTML
        let remote_html = http.get(&base).send().await.unwrap().text().await.unwrap();
        assert!(remote_html.contains("GlassTube Remote"));

        // 2. OBS Streamer Overlay HTML
        let obs_html = http
            .get(format!("{base}/overlay"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(obs_html.contains("GlassTube OBS Now Playing Overlay"));

        // 3. JSON /api/now-playing (read-only public CORS allowed)
        let np_resp = http
            .get(format!("{base}/api/now-playing"))
            .send()
            .await
            .unwrap();
        assert_eq!(
            np_resp
                .headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some("*")
        );
        let json: ControlBusSnapshot = np_resp.json().await.unwrap();
        assert_eq!(json.title, "Digital Love");

        // 4. WebSocket rejects wrong PIN
        let bad = connect_async(format!("ws://127.0.0.1:{port}/ws?pin=000000")).await;
        assert!(bad.is_err(), "wrong PIN must be rejected");

        // 5. Same-origin POST /api/cmd works with valid PIN and never returns wildcard CORS
        let cmd_resp = http
            .post(format!("{base}/api/cmd"))
            .header("Origin", &base)
            .header("X-GlassTube-Pin", "424242")
            .body(r#"{"cmd":"toggle_play_pause"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(cmd_resp.status(), 200);
        assert_eq!(
            cmd_resp
                .headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some(base.as_str())
        );
        assert_eq!(
            cmd_rx.recv().await,
            Some(ControlBusCommand::TogglePlayPause)
        );

        // 6. WebSocket accepts valid PIN + same-origin, streams snapshot, and forwards commands
        let mut ws_req = format!("ws://127.0.0.1:{port}/ws?pin=424242")
            .into_client_request()
            .unwrap();
        ws_req.headers_mut().insert("Origin", base.parse().unwrap());
        let (mut ws, _) = connect_async(ws_req).await.expect("connect with valid pin");
        let first = ws.next().await.unwrap().unwrap();
        let Message::Text(txt) = first else {
            panic!("expected snapshot text");
        };
        assert!(txt.contains("Digital Love"));

        ws.send(Message::Text(
            serde_json::to_string(&ControlBusCommand::NextTrack)
                .unwrap()
                .into(),
        ))
        .await
        .unwrap();
        assert_eq!(cmd_rx.recv().await, Some(ControlBusCommand::NextTrack));

        handle.stop();
    }

    #[tokio::test]
    async fn rejects_cross_site_origin_on_ws_and_post_cmd_even_with_valid_pin() {
        let (bus, _cmd_rx) = ControlBus::start().await.expect("start bus");
        let handle = RemoteServerHandle::start(bus, 0, "654321".into())
            .await
            .expect("start remote");
        let port: u16 = handle
            .status
            .remote_url
            .rsplit(':')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let base = format!("http://127.0.0.1:{port}");
        let http = reqwest::Client::new();

        // Cross-site website attempting POST /api/cmd with the correct PIN must get 403 Forbidden.
        let post_resp = http
            .post(format!("{base}/api/cmd"))
            .header("Origin", "https://evil-website.example")
            .header("X-GlassTube-Pin", "654321")
            .body(r#"{"cmd":"next_track"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(post_resp.status(), 403);
        assert!(
            post_resp
                .headers()
                .get("access-control-allow-origin")
                .is_none(),
            "forbidden cross-origin response must not emit ACAO header"
        );

        // Cross-site WebSocket upgrade with the correct PIN must also be rejected!
        let mut ws_req = format!("ws://127.0.0.1:{port}/ws?pin=654321")
            .into_client_request()
            .unwrap();
        ws_req
            .headers_mut()
            .insert("Origin", "https://evil-website.example".parse().unwrap());
        let ws_res = connect_async(ws_req).await;
        assert!(
            ws_res.is_err(),
            "cross-site WebSocket upgrade must be rejected"
        );

        handle.stop();
    }

    #[tokio::test]
    async fn locks_out_ip_after_five_wrong_pin_attempts() {
        let (bus, _cmd_rx) = ControlBus::start().await.expect("start bus");
        let handle = RemoteServerHandle::start(bus, 0, "889900".into())
            .await
            .expect("start remote");
        let port: u16 = handle
            .status
            .remote_url
            .rsplit(':')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let base = format!("http://127.0.0.1:{port}");
        let http = reqwest::Client::new();

        for attempt in 1..=MAX_PIN_ATTEMPTS {
            let resp = http
                .post(format!("{base}/api/cmd"))
                .header("X-GlassTube-Pin", "111111")
                .body(r#"{"cmd":"next_track"}"#)
                .send()
                .await
                .unwrap();
            if attempt < MAX_PIN_ATTEMPTS {
                assert_eq!(resp.status(), 401, "attempt {attempt} should be 401");
            } else {
                assert_eq!(
                    resp.status(),
                    429,
                    "attempt {attempt} should trigger 429 lockout"
                );
                assert!(resp.headers().get("retry-after").is_some());
            }
        }

        // Even the real PIN is now blocked during the lockout window!
        let locked = http
            .post(format!("{base}/api/cmd"))
            .header("X-GlassTube-Pin", "889900")
            .body(r#"{"cmd":"next_track"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(locked.status(), 429);

        handle.stop();
    }
}
