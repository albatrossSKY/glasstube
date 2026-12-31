use std::net::{IpAddr, UdpSocket};
use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use gt_core::RemoteServerStatus;
use qrcode::{Color as QrColor, QrCode};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;
use tracing::{info, warn};

use crate::control_bus::{ControlBus, ControlBusCommand};

const REMOTE_HTML: &str = include_str!("../assets/remote.html");
const OBS_OVERLAY_HTML: &str = include_str!("../assets/obs_overlay.html");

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

/// Active LAN HTTP + WebSocket server hosting the Phone Web Remote (`/`),
/// OBS/Twitch Streamer Overlay (`/overlay`), and `/api/now-playing` JSON endpoint.
pub struct RemoteServerHandle {
    shutdown_tx: Option<oneshot::Sender<()>>,
    pub status: RemoteServerStatus,
}

impl RemoteServerHandle {
    /// Starts the LAN server on `0.0.0.0:{port}`, sharing live snapshots & commands with `bus`.
    pub async fn start(bus: ControlBus, port: u16, pin: String) -> anyhow::Result<Self> {
        let listener = TcpListener::bind(("0.0.0.0", port)).await?;
        let bound_port = listener.local_addr()?.port();
        let host = detect_lan_ipv4();
        let pin_clean = pin.trim().to_string();
        let pin_required = !pin_clean.is_empty();

        let status = RemoteServerStatus {
            running: true,
            remote_url: format!("http://{host}:{bound_port}"),
            obs_overlay_url: format!("http://{host}:{bound_port}/overlay"),
            api_url: format!("http://{host}:{bound_port}/api/now-playing"),
            pin_required,
            error: None,
        };

        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
        let pin_arc = Arc::new(pin_clean);

        info!(
            remote_url = %status.remote_url,
            obs_overlay_url = %status.obs_overlay_url,
            pin_required,
            "started GlassTube Phone LAN Remote & OBS Overlay server"
        );

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => {
                        info!("shutting down LAN Phone Remote & OBS Overlay server");
                        break;
                    }
                    accept_res = listener.accept() => {
                        let Ok((stream, _peer)) = accept_res else {
                            break;
                        };
                        let bus_c = bus.clone();
                        let pin_c = Arc::clone(&pin_arc);
                        tokio::spawn(async move {
                            if let Err(err) = handle_connection(stream, bus_c, pin_c).await {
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
    bus: ControlBus,
    pin: Arc<String>,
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
        let supplied_pin = query_param(query, "pin").unwrap_or_default();
        let authorized = readonly || pin.is_empty() || supplied_pin == *pin;

        if !authorized {
            write_http_response(
                &mut stream,
                "401 Unauthorized",
                "application/json; charset=utf-8",
                r#"{"error":"invalid_pin"}"#,
                !pin.is_empty(),
            )
            .await?;
            return Ok(());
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

    let pin_required = !pin.is_empty();
    match (method, path) {
        ("OPTIONS", _) => {
            write_http_response(
                &mut stream,
                "204 No Content",
                "text/plain",
                "",
                pin_required,
            )
            .await?;
        }
        ("GET", "/" | "/index.html") => {
            write_http_response(
                &mut stream,
                "200 OK",
                "text/html; charset=utf-8",
                REMOTE_HTML,
                pin_required,
            )
            .await?;
        }
        ("GET", "/overlay" | "/obs") => {
            write_http_response(
                &mut stream,
                "200 OK",
                "text/html; charset=utf-8",
                OBS_OVERLAY_HTML,
                pin_required,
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
                pin_required,
            )
            .await?;
        }
        ("POST", "/api/cmd") => {
            let hdr_pin = extract_header(&req_text, "x-glasstube-pin").unwrap_or_default();
            if pin_required && hdr_pin != *pin {
                write_http_response(
                    &mut stream,
                    "401 Unauthorized",
                    "application/json; charset=utf-8",
                    r#"{"error":"invalid_pin"}"#,
                    pin_required,
                )
                .await?;
                return Ok(());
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
                    pin_required,
                )
                .await?;
            } else {
                write_http_response(
                    &mut stream,
                    "400 Bad Request",
                    "application/json; charset=utf-8",
                    r#"{"error":"invalid_command"}"#,
                    pin_required,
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
                pin_required,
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
    pin_required: bool,
) -> anyhow::Result<()> {
    let pin_hdr = if pin_required { "1" } else { "0" };
    let resp = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Access-Control-Allow-Origin: *\r\n\
         Access-Control-Allow-Methods: GET, POST, OPTIONS\r\n\
         Access-Control-Allow-Headers: Content-Type, X-GlassTube-Pin\r\n\
         X-GlassTube-Pin-Required: {pin_hdr}\r\n\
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
    async fn remote_server_serves_pages_json_obs_and_pin_protected_ws() {
        let (bus, mut cmd_rx) = ControlBus::start().await.expect("start bus");
        bus.publish(ControlBusSnapshot {
            title: "Digital Love".into(),
            artist: "Daft Punk".into(),
            is_playing: true,
            ..Default::default()
        })
        .await;

        let handle = RemoteServerHandle::start(bus.clone(), 0, "4242".into())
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

        // 3. JSON /api/now-playing
        let json: ControlBusSnapshot = http
            .get(format!("{base}/api/now-playing"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(json.title, "Digital Love");

        // 4. WebSocket rejects wrong PIN
        let bad = connect_async(format!("ws://127.0.0.1:{port}/ws?pin=0000")).await;
        assert!(bad.is_err(), "wrong PIN must be rejected");

        // 5. WebSocket accepts valid PIN, streams snapshot, and forwards commands
        let (mut ws, _) = connect_async(format!("ws://127.0.0.1:{port}/ws?pin=4242"))
            .await
            .expect("connect with valid pin");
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
}
