use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::{RwLock, broadcast, mpsc};
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;

/// Compact queue row shared over the local Companion Control Bus (and LAN Web Remote).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusQueueItem {
    pub index: usize,
    pub title: String,
    pub subtitle: String,
    pub thumbnail_url: Option<String>,
    pub is_current: bool,
}

/// Real-time playback, lyrics, artwork, spectrum, and queue snapshot pushed over local WebSocket
/// to Floating Mini-Player, Desktop Floating Lyrics, Phone LAN Web Remote, and OBS Overlay.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControlBusSnapshot {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub video_id: Option<String>,
    pub thumbnail_url: Option<String>,
    pub is_playing: bool,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub volume: f32,
    pub muted: bool,
    pub accent_rgb: [f32; 3],
    pub secondary_rgb: [f32; 3],
    pub bands: [f32; 32],
    pub bpm: f32,
    pub lyric_current: Option<String>,
    pub lyric_next: Option<String>,
    pub lyrics_click_through: bool,
    pub queue: Vec<BusQueueItem>,
}

impl Default for ControlBusSnapshot {
    fn default() -> Self {
        Self {
            title: "Nothing Playing".to_string(),
            artist: "GlassTube".to_string(),
            album: String::new(),
            video_id: None,
            thumbnail_url: None,
            is_playing: false,
            position_ms: 0,
            duration_ms: 0,
            volume: 0.85,
            muted: false,
            accent_rgb: [0.95, 0.22, 0.30],
            secondary_rgb: [0.58, 0.12, 0.42],
            bands: [0.0; 32],
            bpm: 0.0,
            lyric_current: None,
            lyric_next: None,
            lyrics_click_through: false,
            queue: Vec::new(),
        }
    }
}

/// Commands accepted over the local Companion Control Bus (and Phone Web Remote).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum ControlBusCommand {
    TogglePlayPause,
    NextTrack,
    PrevTrack,
    SeekToMs { position_ms: u64 },
    SetVolume { volume: f32 },
    ToggleMute,
    QueueJump { index: usize },
    FocusMainWindow,
    SetLyricsClickThrough { locked: bool },
    SearchAndPlay { query: String },
    SearchQuery { query: String },
}

/// Localhost WebSocket hub broadcasting `ControlBusSnapshot` to companion windows
/// (`--mini-player`, `--desktop-lyrics`) and forwarding their commands back to `gt-app`.
#[derive(Clone)]
pub struct ControlBus {
    port: u16,
    latest: Arc<RwLock<ControlBusSnapshot>>,
    tx: broadcast::Sender<String>,
    cmd_tx: mpsc::UnboundedSender<ControlBusCommand>,
}

impl ControlBus {
    /// Starts the local WebSocket hub on an ephemeral `127.0.0.1` port and returns `(bus, cmd_rx)`.
    pub async fn start() -> anyhow::Result<(Self, mpsc::UnboundedReceiver<ControlBusCommand>)> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let latest = Arc::new(RwLock::new(ControlBusSnapshot::default()));
        let (tx, _) = broadcast::channel::<String>(32);
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel::<ControlBusCommand>();

        let latest_srv = Arc::clone(&latest);
        let tx_srv = tx.clone();
        let cmd_tx_srv = cmd_tx.clone();

        tokio::spawn(async move {
            loop {
                let Ok((stream, _addr)) = listener.accept().await else {
                    break;
                };
                let latest_c = Arc::clone(&latest_srv);
                let mut rx_c = tx_srv.subscribe();
                let cmd_tx_c = cmd_tx_srv.clone();

                tokio::spawn(async move {
                    let Ok(ws) = accept_async(stream).await else {
                        return;
                    };
                    let (mut sink, mut reader) = ws.split();

                    // Push current snapshot immediately on connect.
                    if let Ok(init_json) = serde_json::to_string(&*latest_c.read().await) {
                        let _ = sink.send(Message::Text(init_json.into())).await;
                    }

                    let writer = tokio::spawn(async move {
                        while let Ok(payload) = rx_c.recv().await {
                            if sink.send(Message::Text(payload.into())).await.is_err() {
                                break;
                            }
                        }
                    });

                    while let Some(Ok(msg)) = reader.next().await {
                        match msg {
                            Message::Text(txt) => {
                                if let Ok(cmd) = serde_json::from_str::<ControlBusCommand>(&txt) {
                                    let _ = cmd_tx_c.send(cmd);
                                }
                            }
                            Message::Close(_) => break,
                            _ => {}
                        }
                    }
                    writer.abort();
                });
            }
        });

        Ok((
            Self {
                port,
                latest,
                tx,
                cmd_tx,
            },
            cmd_rx,
        ))
    }

    pub fn dispatch_command(&self, cmd: ControlBusCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn ws_url(&self) -> String {
        format!("ws://127.0.0.1:{}", self.port)
    }

    /// Returns a clone of the latest snapshot (useful for HTTP JSON endpoints like `/api/now-playing`).
    pub async fn snapshot(&self) -> ControlBusSnapshot {
        self.latest.read().await.clone()
    }

    /// Subscribes to live JSON snapshot frames (reused by Milestone 14 Web Remote & OBS Overlay!).
    pub fn subscribe_json(&self) -> broadcast::Receiver<String> {
        self.tx.subscribe()
    }

    /// Updates the stored snapshot and broadcasts it to all connected companion windows & overlays.
    pub async fn publish(&self, snap: ControlBusSnapshot) {
        if let Ok(json) = serde_json::to_string(&snap) {
            *self.latest.write().await = snap;
            let _ = self.tx.send(json);
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio_tungstenite::connect_async;

    use super::*;

    #[tokio::test]
    async fn control_bus_pushes_snapshots_and_receives_commands() {
        let (bus, mut cmd_rx) = ControlBus::start().await.expect("start bus");
        let snap = ControlBusSnapshot {
            title: "Resonance".into(),
            artist: "HOME".into(),
            is_playing: true,
            lyric_current: Some("Floating through neon clouds".into()),
            ..Default::default()
        };
        bus.publish(snap.clone()).await;

        let (mut ws, _) = connect_async(bus.ws_url()).await.expect("connect ws");
        let first = ws.next().await.expect("msg").expect("ok");
        let Message::Text(txt) = first else {
            panic!("expected text snapshot");
        };
        let decoded: ControlBusSnapshot = serde_json::from_str(&txt).expect("parse snapshot");
        assert_eq!(decoded.title, "Resonance");
        assert_eq!(
            decoded.lyric_current.as_deref(),
            Some("Floating through neon clouds")
        );

        let cmd_json = serde_json::to_string(&ControlBusCommand::TogglePlayPause).unwrap();
        ws.send(Message::Text(cmd_json.into()))
            .await
            .expect("send cmd");
        let got = cmd_rx.recv().await.expect("recv cmd");
        assert_eq!(got, ControlBusCommand::TogglePlayPause);
    }
}
