use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::Result;
use futures_util::{SinkExt, StreamExt};
use gt_core::{JamPeer, JamRoomState, MediaItem, PlaybackSnapshot, PlaybackStatus};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, broadcast, mpsc};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;
use tracing::{info, warn};

/// JSON wire protocol for GlassTube Listen Together (Jam Rooms) over WebSocket.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum JamWireMessage {
    Hello {
        room_code: String,
        peer_id: String,
        display_name: String,
        is_host: bool,
    },
    PeerList {
        room_code: String,
        peers: Vec<JamPeer>,
    },
    StateSync {
        room_code: String,
        track: Option<MediaItem>,
        is_playing: bool,
        position_ms: u64,
    },
    QueueAdd {
        room_code: String,
        item: MediaItem,
    },
}

/// Incoming Jam Room events pushed to the `gt-app` backend loop.
#[derive(Debug, Clone)]
pub enum JamIncoming {
    RoomUpdated(JamRoomState),
    SyncPlayback {
        track: Option<MediaItem>,
        is_playing: bool,
        position_ms: u64,
    },
    QueueAdd(MediaItem),
}

/// Manages an active Listen Together (Jam Room) session (either embedded host relay or remote client).
pub struct JamManager {
    state: JamRoomState,
    outgoing_tx: Option<mpsc::UnboundedSender<JamWireMessage>>,
    tasks: Vec<JoinHandle<()>>,
    incoming_tx: mpsc::UnboundedSender<JamIncoming>,
    last_broadcast_sig: String,
}

impl JamManager {
    pub fn new() -> (Self, mpsc::UnboundedReceiver<JamIncoming>) {
        let (incoming_tx, incoming_rx) = mpsc::unbounded_channel();
        (
            Self {
                state: JamRoomState::default(),
                outgoing_tx: None,
                tasks: Vec::new(),
                incoming_tx,
                last_broadcast_sig: String::new(),
            },
            incoming_rx,
        )
    }

    pub fn state(&self) -> &JamRoomState {
        &self.state
    }

    /// Starts an embedded WebSocket Jam Room relay server on `0.0.0.0:<port>` and joins as host.
    pub async fn host_room(
        &mut self,
        room_code: String,
        display_name: String,
        port: u16,
    ) -> Result<JamRoomState> {
        self.leave();

        let bind_addr = SocketAddr::from(([0, 0, 0, 0], port));
        let listener = TcpListener::bind(bind_addr).await?;
        let actual_port = listener.local_addr()?.port();
        let server_url = format!("ws://127.0.0.1:{actual_port}");

        let server_task = tokio::spawn(run_relay_server(listener));
        self.tasks.push(server_task);

        info!(room_code = %room_code, port = actual_port, "started embedded Jam Room relay");
        self.connect_internal(server_url, room_code, display_name, true)
            .await
    }

    /// Joins an existing Jam Room WebSocket server as a synced listener.
    pub async fn join_room(
        &mut self,
        server_url: String,
        room_code: String,
        display_name: String,
    ) -> Result<JamRoomState> {
        self.leave();
        self.connect_internal(server_url, room_code, display_name, false)
            .await
    }

    async fn connect_internal(
        &mut self,
        server_url: String,
        room_code: String,
        display_name: String,
        is_host: bool,
    ) -> Result<JamRoomState> {
        let clean_room = if room_code.trim().is_empty() {
            "GLASS-1".to_string()
        } else {
            room_code.trim().to_ascii_uppercase()
        };
        let clean_name = if display_name.trim().is_empty() {
            "Listener".to_string()
        } else {
            display_name.trim().to_string()
        };
        let peer_id = format!(
            "peer-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_millis() % 100_000
        );

        let (ws_stream, _) = tokio_tungstenite::connect_async(&server_url).await?;
        let (mut write, mut read) = ws_stream.split();
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<JamWireMessage>();

        let hello = JamWireMessage::Hello {
            room_code: clean_room.clone(),
            peer_id: peer_id.clone(),
            display_name: clean_name.clone(),
            is_host,
        };
        let _ = out_tx.send(hello);

        let state = JamRoomState {
            connected: true,
            is_host,
            room_code: clean_room.clone(),
            server_url: server_url.clone(),
            display_name: clean_name.clone(),
            peers: vec![JamPeer {
                peer_id,
                display_name: clean_name,
                is_host,
            }],
            status_message: if is_host {
                format!("Hosting room {clean_room} on {server_url}")
            } else {
                format!("Connected to room {clean_room}")
            },
        };
        self.state = state.clone();
        self.outgoing_tx = Some(out_tx);
        self.last_broadcast_sig.clear();
        let _ = self
            .incoming_tx
            .send(JamIncoming::RoomUpdated(state.clone()));

        let write_task = tokio::spawn(async move {
            while let Some(msg) = out_rx.recv().await {
                if let Ok(text) = serde_json::to_string(&msg)
                    && write.send(Message::Text(text.into())).await.is_err()
                {
                    break;
                }
            }
        });

        let inc_tx = self.incoming_tx.clone();
        let mut live_state = state.clone();
        let read_task = tokio::spawn(async move {
            while let Some(Ok(msg)) = read.next().await {
                if let Message::Text(text) = msg
                    && let Ok(wire) = serde_json::from_str::<JamWireMessage>(&text)
                {
                    match wire {
                        JamWireMessage::PeerList { peers, .. } => {
                            live_state.peers = peers;
                            let _ = inc_tx.send(JamIncoming::RoomUpdated(live_state.clone()));
                        }
                        JamWireMessage::StateSync {
                            track,
                            is_playing,
                            position_ms,
                            ..
                        } if !live_state.is_host => {
                            let _ = inc_tx.send(JamIncoming::SyncPlayback {
                                track,
                                is_playing,
                                position_ms,
                            });
                        }
                        JamWireMessage::QueueAdd { item, .. } => {
                            let _ = inc_tx.send(JamIncoming::QueueAdd(item));
                        }
                        _ => {}
                    }
                }
            }
            live_state.connected = false;
            live_state.status_message = "Disconnected from Jam Room".into();
            let _ = inc_tx.send(JamIncoming::RoomUpdated(live_state));
        });

        self.tasks.push(write_task);
        self.tasks.push(read_task);
        Ok(state)
    }

    /// Host broadcasts playback state changes (track, play/pause, or seeks) to connected Jam peers.
    pub fn broadcast_snapshot(&mut self, current: Option<&MediaItem>, snap: &PlaybackSnapshot) {
        if !self.state.connected || !self.state.is_host {
            return;
        }
        let Some(tx) = &self.outgoing_tx else {
            return;
        };
        let is_playing = matches!(
            snap.status,
            PlaybackStatus::Playing | PlaybackStatus::Buffering
        );
        let vid = current.and_then(|c| c.video_id.as_deref()).unwrap_or("");
        let sig = format!("{vid}|{is_playing}|{}", snap.position_ms / 4000);
        if sig == self.last_broadcast_sig {
            return;
        }
        self.last_broadcast_sig = sig;

        let _ = tx.send(JamWireMessage::StateSync {
            room_code: self.state.room_code.clone(),
            track: current.cloned(),
            is_playing,
            position_ms: snap.position_ms,
        });
    }

    /// Shares a track into the room's collaborative queue.
    pub fn broadcast_queue_add(&self, item: MediaItem) {
        if !self.state.connected {
            return;
        }
        if let Some(tx) = &self.outgoing_tx {
            let _ = tx.send(JamWireMessage::QueueAdd {
                room_code: self.state.room_code.clone(),
                item,
            });
        }
    }

    /// Disconnects and shuts down any hosted Jam Room relay.
    pub fn leave(&mut self) {
        self.outgoing_tx = None;
        for h in self.tasks.drain(..) {
            h.abort();
        }
        self.state = JamRoomState::default();
        self.last_broadcast_sig.clear();
        let _ = self
            .incoming_tx
            .send(JamIncoming::RoomUpdated(self.state.clone()));
    }
}

type SharedRooms = Arc<Mutex<HashMap<String, Vec<JamPeer>>>>;

async fn run_relay_server(listener: TcpListener) {
    let (bcast_tx, _) = broadcast::channel::<(String, String)>(64);
    let rooms: SharedRooms = Arc::new(Mutex::new(HashMap::new()));

    while let Ok((stream, _addr)) = listener.accept().await {
        let tx = bcast_tx.clone();
        let mut rx = bcast_tx.subscribe();
        let rooms = Arc::clone(&rooms);

        tokio::spawn(async move {
            let ws = match tokio_tungstenite::accept_async(stream).await {
                Ok(ws) => ws,
                Err(err) => {
                    warn!("Jam relay WebSocket handshake failed: {err}");
                    return;
                }
            };
            let (mut write, mut read) = ws.split();
            let mut my_room: Option<String> = None;
            let mut my_peer_id: Option<String> = None;

            loop {
                tokio::select! {
                    incoming = read.next() => {
                        match incoming {
                            Some(Ok(Message::Text(text))) => {
                                if let Ok(wire) = serde_json::from_str::<JamWireMessage>(&text) {
                                    match &wire {
                                        JamWireMessage::Hello { room_code, peer_id, display_name, is_host } => {
                                            my_room = Some(room_code.clone());
                                            my_peer_id = Some(peer_id.clone());
                                            let peers = {
                                                let mut map = rooms.lock().await;
                                                let entry = map.entry(room_code.clone()).or_default();
                                                entry.retain(|p| p.peer_id != *peer_id);
                                                entry.push(JamPeer {
                                                    peer_id: peer_id.clone(),
                                                    display_name: display_name.clone(),
                                                    is_host: *is_host,
                                                });
                                                entry.clone()
                                            };
                                            if let Ok(pl) = serde_json::to_string(&JamWireMessage::PeerList {
                                                room_code: room_code.clone(),
                                                peers,
                                            }) {
                                                let _ = tx.send((room_code.clone(), pl));
                                            }
                                        }
                                        JamWireMessage::StateSync { room_code, .. }
                                        | JamWireMessage::QueueAdd { room_code, .. } => {
                                            let _ = tx.send((room_code.clone(), text.to_string()));
                                        }
                                        JamWireMessage::PeerList { .. } => {}
                                    }
                                }
                            }
                            Some(Ok(Message::Close(_))) | None => break,
                            _ => {}
                        }
                    }
                    bcast = rx.recv() => {
                        if let Ok((room, payload)) = bcast
                            && my_room.as_deref() == Some(room.as_str())
                            && write.send(Message::Text(payload.into())).await.is_err()
                        {
                            break;
                        }
                    }
                }
            }

            if let (Some(room), Some(pid)) = (my_room, my_peer_id) {
                let peers = {
                    let mut map = rooms.lock().await;
                    let entry = map.entry(room.clone()).or_default();
                    entry.retain(|p| p.peer_id != pid);
                    entry.clone()
                };
                if let Ok(pl) = serde_json::to_string(&JamWireMessage::PeerList {
                    room_code: room.clone(),
                    peers,
                }) {
                    let _ = tx.send((room, pl));
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gt_core::MediaKind;
    use std::time::Duration;

    #[tokio::test]
    async fn jam_room_host_and_guest_sync_playback_over_websocket() {
        let (mut host, _host_rx) = JamManager::new();
        let (mut guest, mut guest_rx) = JamManager::new();

        let host_state = host
            .host_room("TEST-JAM".into(), "Alice".into(), 0)
            .await
            .expect("host room");
        assert!(host_state.connected);
        assert!(host_state.is_host);

        let guest_state = guest
            .join_room(
                host_state.server_url.clone(),
                "TEST-JAM".into(),
                "Bob".into(),
            )
            .await
            .expect("guest join");
        assert!(guest_state.connected);

        // Wait briefly for peer handshake
        tokio::time::sleep(Duration::from_millis(80)).await;

        let track = MediaItem {
            kind: MediaKind::Song,
            title: "Digital Love".into(),
            subtitle: "Daft Punk".into(),
            video_id: Some("FGBhQbmPwH8".into()),
            duration_text: Some("4:58".into()),
            ..Default::default()
        };
        let snap = PlaybackSnapshot {
            status: PlaybackStatus::Playing,
            position_ms: 15_000,
            duration_ms: 298_000,
            ..Default::default()
        };
        host.broadcast_snapshot(Some(&track), &snap);

        let mut received_sync = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Some(ev)) =
                tokio::time::timeout(Duration::from_millis(250), guest_rx.recv()).await
                && let JamIncoming::SyncPlayback {
                    track: Some(t),
                    is_playing,
                    position_ms,
                } = ev
            {
                assert_eq!(t.video_id.as_deref(), Some("FGBhQbmPwH8"));
                assert!(is_playing);
                assert_eq!(position_ms, 15_000);
                received_sync = true;
                break;
            }
        }
        assert!(received_sync, "guest should receive host playback sync");

        guest.leave();
        host.leave();
    }
}
