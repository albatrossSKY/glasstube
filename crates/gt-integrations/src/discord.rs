use std::io::{Read, Write};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use gt_core::{MediaItem, PlaybackSnapshot, PlaybackStatus};
use serde_json::{Value, json};
use tracing::{debug, info};

/// Live connection state of the local Discord Rich Presence IPC bridge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordStatus {
    pub connected: bool,
    pub note: String,
}

enum IpcSocket {
    #[cfg(target_os = "windows")]
    Pipe(std::fs::File),
    #[cfg(unix)]
    Unix(std::os::unix::net::UnixStream),
}

impl IpcSocket {
    fn connect() -> Result<Self> {
        #[cfg(target_os = "windows")]
        {
            for idx in 0..10 {
                let path = format!(r"\\.\pipe\discord-ipc-{idx}");
                if let Ok(file) = std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&path)
                {
                    return Ok(Self::Pipe(file));
                }
            }
            bail!("Discord IPC pipe not found (is Discord running?)")
        }

        #[cfg(unix)]
        {
            use std::os::unix::net::UnixStream;
            use std::path::PathBuf;

            let mut dirs: Vec<PathBuf> = Vec::new();
            for var in ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"] {
                if let Ok(val) = std::env::var(var)
                    && !val.is_empty()
                {
                    let base = PathBuf::from(val);
                    dirs.push(base.clone());
                    dirs.push(base.join("app/com.discordapp.Discord"));
                    dirs.push(base.join("snap.discord"));
                }
            }
            dirs.push(PathBuf::from("/tmp"));

            for dir in dirs {
                for idx in 0..10 {
                    let path = dir.join(format!("discord-ipc-{idx}"));
                    if let Ok(stream) = UnixStream::connect(&path) {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(400)));
                        let _ = stream.set_write_timeout(Some(Duration::from_millis(400)));
                        return Ok(Self::Unix(stream));
                    }
                }
            }
            bail!("Discord IPC socket not found (is Discord running?)")
        }
    }

    fn write_all(&mut self, data: &[u8]) -> Result<()> {
        match self {
            #[cfg(target_os = "windows")]
            Self::Pipe(f) => {
                f.write_all(data)?;
                f.flush()?;
            }
            #[cfg(unix)]
            Self::Unix(s) => {
                s.write_all(data)?;
                s.flush()?;
            }
        }
        Ok(())
    }

    fn read_exact(&mut self, buf: &mut [u8]) -> Result<()> {
        match self {
            #[cfg(target_os = "windows")]
            Self::Pipe(f) => f.read_exact(buf)?,
            #[cfg(unix)]
            Self::Unix(s) => s.read_exact(buf)?,
        }
        Ok(())
    }
}

/// Encodes a Discord IPC frame: `[opcode: u32 LE][length: u32 LE][utf8 json payload]`.
pub fn encode_ipc_frame(opcode: u32, payload: &Value) -> Result<Vec<u8>> {
    let body = serde_json::to_vec(payload)?;
    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(&opcode.to_le_bytes());
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

/// Decodes a Discord IPC frame from raw bytes.
pub fn decode_ipc_frame(bytes: &[u8]) -> Result<(u32, Value)> {
    if bytes.len() < 8 {
        bail!("IPC frame header too short");
    }
    let opcode = u32::from_le_bytes(bytes[0..4].try_into()?);
    let len = u32::from_le_bytes(bytes[4..8].try_into()?) as usize;
    if bytes.len() < 8 + len {
        bail!("IPC frame truncated");
    }
    let val: Value = serde_json::from_slice(&bytes[8..8 + len])?;
    Ok((opcode, val))
}

enum RpcCmd {
    Configure { enabled: bool, client_id: String },
    Update(Box<(Option<MediaItem>, PlaybackSnapshot)>),
    Clear,
}

/// Non-blocking pure-Rust cross-platform Discord Rich Presence client.
///
/// All Named Pipe / Unix Socket I/O runs strictly on a dedicated background worker thread
/// so Discord IPC can never stall the Tokio command loop or UI responsiveness.
pub struct DiscordRpcClient {
    tx: mpsc::Sender<RpcCmd>,
    status: Arc<Mutex<DiscordStatus>>,
    last_signature: String,
}

impl DiscordRpcClient {
    pub fn new(enabled: bool, client_id: String) -> Self {
        let initial = DiscordStatus {
            connected: false,
            note: if enabled {
                "Waiting for Discord".into()
            } else {
                "Disabled".into()
            },
        };
        let status = Arc::new(Mutex::new(initial));
        let worker_status = Arc::clone(&status);
        let (tx, rx) = mpsc::channel::<RpcCmd>();

        let _ = std::thread::Builder::new()
            .name("gt-discord-rpc".into())
            .spawn(move || {
                let mut worker = RpcWorker::new(enabled, client_id, worker_status);
                while let Ok(mut cmd) = rx.recv() {
                    // Drain any coalesced updates so we only ever send the freshest state.
                    while let Ok(newer) = rx.try_recv() {
                        match (&cmd, &newer) {
                            (RpcCmd::Update(_), RpcCmd::Update(_)) => cmd = newer,
                            _ => {
                                worker.handle(cmd);
                                cmd = newer;
                            }
                        }
                    }
                    worker.handle(cmd);
                }
            });

        Self {
            tx,
            status,
            last_signature: String::new(),
        }
    }

    pub fn configure(&mut self, enabled: bool, client_id: String) {
        self.last_signature.clear();
        let _ = self.tx.send(RpcCmd::Configure { enabled, client_id });
    }

    pub fn status(&self) -> DiscordStatus {
        self.status
            .lock()
            .map(|s| s.clone())
            .unwrap_or(DiscordStatus {
                connected: false,
                note: "Unavailable".into(),
            })
    }

    /// Queues a deduplicated Rich Presence update without ever blocking the caller.
    pub fn update_from_snapshot(&mut self, current: Option<&MediaItem>, snap: &PlaybackSnapshot) {
        let is_playing = matches!(
            snap.status,
            PlaybackStatus::Playing | PlaybackStatus::Buffering
        );
        let vid = current.and_then(|c| c.video_id.as_deref()).unwrap_or("");
        let pos_bucket = snap.position_ms / 5_000;
        let sig = format!("{vid}|{is_playing}|{pos_bucket}");
        if sig == self.last_signature {
            return;
        }
        self.last_signature = sig;

        let _ = self
            .tx
            .send(RpcCmd::Update(Box::new((current.cloned(), snap.clone()))));
    }

    pub fn clear(&mut self) {
        self.last_signature.clear();
        let _ = self.tx.send(RpcCmd::Clear);
    }
}

struct RpcWorker {
    enabled: bool,
    client_id: String,
    socket: Option<IpcSocket>,
    nonce: u64,
    last_connect_attempt: Option<Instant>,
    status: Arc<Mutex<DiscordStatus>>,
}

impl RpcWorker {
    fn new(enabled: bool, client_id: String, status: Arc<Mutex<DiscordStatus>>) -> Self {
        Self {
            enabled,
            client_id,
            socket: None,
            nonce: 0,
            last_connect_attempt: None,
            status,
        }
    }

    fn set_status(&self, connected: bool, note: impl Into<String>) {
        if let Ok(mut s) = self.status.lock() {
            s.connected = connected;
            s.note = note.into();
        }
    }

    fn handle(&mut self, cmd: RpcCmd) {
        match cmd {
            RpcCmd::Configure { enabled, client_id } => {
                let changed = self.enabled != enabled || self.client_id != client_id;
                self.enabled = enabled;
                self.client_id = client_id;
                if !enabled {
                    self.clear_activity();
                    self.socket = None;
                    self.set_status(false, "Disabled");
                } else if changed {
                    self.socket = None;
                    self.last_connect_attempt = None;
                }
            }
            RpcCmd::Update(boxed) => {
                let (current, snap) = *boxed;
                if !self.enabled {
                    return;
                }
                let Some(track) = current else {
                    self.clear_activity();
                    return;
                };
                self.send_activity(&track, &snap);
            }
            RpcCmd::Clear => self.clear_activity(),
        }
    }

    fn ensure_connected(&mut self) -> bool {
        if self.socket.is_some() {
            return true;
        }
        // Cooldown between reconnect attempts so a flaky/absent Discord pipe never loops tightly.
        if let Some(prev) = self.last_connect_attempt
            && prev.elapsed() < Duration::from_secs(15)
        {
            return false;
        }
        self.last_connect_attempt = Some(Instant::now());

        let cid = if self.client_id.trim().is_empty() {
            "1322481203410165780"
        } else {
            self.client_id.trim()
        };

        let mut sock = match IpcSocket::connect() {
            Ok(s) => s,
            Err(_) => {
                self.set_status(false, "Discord not detected");
                return false;
            }
        };

        let handshake = json!({
            "v": 1,
            "client_id": cid,
        });
        if self.send_and_read(&mut sock, 0, &handshake).is_ok() {
            info!("connected to Discord Rich Presence IPC");
            self.socket = Some(sock);
            self.set_status(true, "Connected");
            true
        } else {
            self.set_status(false, "Discord handshake failed");
            false
        }
    }

    fn send_and_read(&self, sock: &mut IpcSocket, op: u32, payload: &Value) -> Result<Value> {
        let frame = encode_ipc_frame(op, payload)?;
        sock.write_all(&frame)?;
        let mut hdr = [0u8; 8];
        sock.read_exact(&mut hdr)?;
        let len = u32::from_le_bytes(hdr[4..8].try_into()?) as usize;
        let len = len.min(65_536);
        let mut body = vec![0u8; len];
        sock.read_exact(&mut body)?;
        let val: Value = serde_json::from_slice(&body).context("invalid Discord IPC JSON")?;
        Ok(val)
    }

    fn send_activity(&mut self, track: &MediaItem, snap: &PlaybackSnapshot) {
        if !self.ensure_connected() {
            return;
        }

        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let pos_secs = snap.position_ms / 1000;
        let dur_secs = snap.duration_ms / 1000;
        let start_ts = now_secs.saturating_sub(pos_secs);
        let end_ts = (dur_secs > 0).then_some(start_ts + dur_secs);

        let is_playing = matches!(
            snap.status,
            PlaybackStatus::Playing | PlaybackStatus::Buffering
        );
        let vid = track.video_id.clone().unwrap_or_default();
        let artist = track
            .subtitle
            .split(['•', '·'])
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("YouTube Music");

        let mut activity = json!({
            "type": 2,
            "details": truncate_discord(&track.title, 120),
            "state": truncate_discord(&format!("by {artist}"), 120),
            "assets": {
                "large_image": track.thumbnail_url.clone().unwrap_or_else(|| "glasstube".to_string()),
                "large_text": "GlassTube — Native YouTube Music",
            },
        });

        if is_playing {
            let mut timestamps = json!({ "start": start_ts });
            if let Some(end) = end_ts {
                timestamps["end"] = json!(end);
            }
            activity["timestamps"] = timestamps;
        } else {
            activity["state"] = json!(truncate_discord(&format!("Paused • {artist}"), 120));
        }

        if !vid.is_empty() && !vid.starts_with("local:") {
            activity["buttons"] = json!([{
                "label": "Play on YouTube Music",
                "url": format!("https://music.youtube.com/watch?v={vid}"),
            }]);
        }

        self.nonce += 1;
        let payload = json!({
            "cmd": "SET_ACTIVITY",
            "args": {
                "pid": std::process::id(),
                "activity": activity,
            },
            "nonce": format!("gt-{}", self.nonce),
        });

        let Some(mut sock) = self.socket.take() else {
            return;
        };
        match self.send_and_read(&mut sock, 1, &payload) {
            Ok(_) => {
                debug!(title = %track.title, "updated Discord Rich Presence");
                self.socket = Some(sock);
                self.set_status(
                    true,
                    format!("Listening: {}", truncate_discord(&track.title, 36)),
                );
            }
            Err(_) => {
                self.set_status(false, "Discord disconnected");
            }
        }
    }

    fn clear_activity(&mut self) {
        let Some(mut sock) = self.socket.take() else {
            return;
        };
        self.nonce += 1;
        let payload = json!({
            "cmd": "SET_ACTIVITY",
            "args": {
                "pid": std::process::id(),
                "activity": Value::Null,
            },
            "nonce": format!("gt-clear-{}", self.nonce),
        });
        if self.send_and_read(&mut sock, 1, &payload).is_ok() {
            self.socket = Some(sock);
        }
    }
}

fn truncate_discord(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_and_decodes_discord_ipc_frame() {
        let payload = json!({"v": 1, "client_id": "12345"});
        let encoded = encode_ipc_frame(0, &payload).expect("encode");
        let (op, decoded) = decode_ipc_frame(&encoded).expect("decode");
        assert_eq!(op, 0);
        assert_eq!(decoded["client_id"], "12345");
    }
}
