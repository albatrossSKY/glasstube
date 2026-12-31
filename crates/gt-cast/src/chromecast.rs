use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use parking_lot::Mutex;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, Error as TlsError, SignatureScheme};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_rustls::TlsConnector;
use tracing::{debug, info, warn};

const NS_CONNECTION: &str = "urn:x-cast:com.google.cast.tp.connection";
const NS_HEARTBEAT: &str = "urn:x-cast:com.google.cast.tp.heartbeat";
const NS_RECEIVER: &str = "urn:x-cast:com.google.cast.receiver";
const NS_MEDIA: &str = "urn:x-cast:com.google.cast.media";
const DEFAULT_MEDIA_RECEIVER_APP_ID: &str = "CC1AD845";
const SENDER_ID: &str = "sender-glasstube";

/// Metadata sent to a Cast receiver when loading a track.
#[derive(Debug, Clone)]
pub struct CastLoadRequest {
    pub stream_url: String,
    pub content_type: String,
    pub title: String,
    pub subtitle: String,
    pub artwork_url: Option<String>,
    pub duration_secs: Option<f64>,
}

/// Wire-level CastV2 protobuf message (`extensions.api.cast_channel.CastMessage`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CastMessage {
    pub source_id: String,
    pub destination_id: String,
    pub namespace: String,
    pub payload_utf8: String,
}

impl CastMessage {
    /// Encodes a CastV2 protobuf message with a 4-byte big-endian length prefix.
    pub fn encode_framed(&self) -> Vec<u8> {
        let mut body = Vec::with_capacity(
            self.source_id.len()
                + self.destination_id.len()
                + self.namespace.len()
                + self.payload_utf8.len()
                + 24,
        );
        // Field 1: protocol_version = CASTV2_1_0 (0) (varint)
        push_varint_field(&mut body, 1, 0);
        // Field 2: source_id (string)
        push_bytes_field(&mut body, 2, self.source_id.as_bytes());
        // Field 3: destination_id (string)
        push_bytes_field(&mut body, 3, self.destination_id.as_bytes());
        // Field 4: namespace (string)
        push_bytes_field(&mut body, 4, self.namespace.as_bytes());
        // Field 5: payload_type = STRING (0) (varint)
        push_varint_field(&mut body, 5, 0);
        // Field 6: payload_utf8 (string)
        push_bytes_field(&mut body, 6, self.payload_utf8.as_bytes());

        let mut framed = Vec::with_capacity(4 + body.len());
        framed.extend_from_slice(&(body.len() as u32).to_be_bytes());
        framed.extend_from_slice(&body);
        framed
    }

    /// Decodes a CastV2 protobuf payload (without the 4-byte length prefix).
    pub fn decode_body(buf: &[u8]) -> Result<Self> {
        let mut pos = 0;
        let mut source_id = String::new();
        let mut destination_id = String::new();
        let mut namespace = String::new();
        let mut payload_utf8 = String::new();

        while pos < buf.len() {
            let tag = read_varint(buf, &mut pos)?;
            let field_num = tag >> 3;
            let wire_type = tag & 0x07;
            match wire_type {
                0 => {
                    let _ = read_varint(buf, &mut pos)?;
                }
                2 => {
                    let len = read_varint(buf, &mut pos)? as usize;
                    if pos + len > buf.len() {
                        return Err(anyhow!("truncated CastV2 protobuf field {field_num}"));
                    }
                    let slice = &buf[pos..pos + len];
                    pos += len;
                    let text = String::from_utf8_lossy(slice).into_owned();
                    match field_num {
                        2 => source_id = text,
                        3 => destination_id = text,
                        4 => namespace = text,
                        6 => payload_utf8 = text,
                        _ => {}
                    }
                }
                _ => return Err(anyhow!("unsupported CastV2 wire type {wire_type}")),
            }
        }

        Ok(Self {
            source_id,
            destination_id,
            namespace,
            payload_utf8,
        })
    }
}

fn push_varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let byte = (v & 0x7F) as u8;
        v >>= 7;
        if v == 0 {
            out.push(byte);
            break;
        }
        out.push(byte | 0x80);
    }
}

fn push_varint_field(out: &mut Vec<u8>, field: u64, value: u64) {
    push_varint(out, field << 3);
    push_varint(out, value);
}

fn push_bytes_field(out: &mut Vec<u8>, field: u64, bytes: &[u8]) {
    push_varint(out, (field << 3) | 2);
    push_varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

fn read_varint(buf: &[u8], pos: &mut usize) -> Result<u64> {
    let mut result = 0u64;
    let mut shift = 0u32;
    while *pos < buf.len() && shift < 64 {
        let b = buf[*pos];
        *pos += 1;
        result |= u64::from(b & 0x7F) << shift;
        if (b & 0x80) == 0 {
            return Ok(result);
        }
        shift += 7;
    }
    Err(anyhow!("malformed protobuf varint"))
}

/// Chromecasts present self-signed device certificates on LAN port 8009.
#[derive(Debug)]
struct ChromecastCertVerifier;

impl ServerCertVerifier for ChromecastCertVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, TlsError> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, TlsError> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, TlsError> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![
            SignatureScheme::RSA_PKCS1_SHA256,
            SignatureScheme::RSA_PKCS1_SHA384,
            SignatureScheme::RSA_PKCS1_SHA512,
            SignatureScheme::ECDSA_NISTP256_SHA256,
            SignatureScheme::ECDSA_NISTP384_SHA384,
            SignatureScheme::RSA_PSS_SHA256,
            SignatureScheme::RSA_PSS_SHA384,
            SignatureScheme::RSA_PSS_SHA512,
            SignatureScheme::ED25519,
        ]
    }
}

#[derive(Debug, Default, Clone)]
pub struct CastSessionStatus {
    pub transport_id: Option<String>,
    pub media_session_id: Option<i64>,
    pub is_playing: bool,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub volume: f32,
    pub muted: bool,
}

/// Live TLS CastV2 controller connected to a Chromecast / Google Nest / Android TV device.
pub struct ChromecastSession {
    tx: mpsc::UnboundedSender<CastMessage>,
    req_id: AtomicU64,
    status: Arc<Mutex<CastSessionStatus>>,
    bg_handle: tokio::task::JoinHandle<()>,
}

impl ChromecastSession {
    pub async fn connect(host: &str, port: u16) -> Result<Self> {
        let tcp = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect((host, port)))
            .await
            .context("timed out connecting to Chromecast")??;
        let _ = tcp.set_nodelay(true);

        #[allow(deprecated)]
        let crypto = Arc::new(rustls::crypto::ring::default_provider());
        let tls_cfg = rustls::ClientConfig::builder_with_provider(crypto)
            .with_safe_default_protocol_versions()
            .context("failed configuring CastV2 TLS protocol versions")?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(ChromecastCertVerifier))
            .with_no_client_auth();
        let connector = TlsConnector::from(Arc::new(tls_cfg));
        let server_name = ServerName::try_from(host.to_string())
            .unwrap_or_else(|_| ServerName::try_from("chromecast.local").unwrap());
        let tls = tokio::time::timeout(Duration::from_secs(5), connector.connect(server_name, tcp))
            .await
            .context("timed out during CastV2 TLS handshake")??;

        let (mut reader, mut writer) = tokio::io::split(tls);
        let (tx, mut rx) = mpsc::unbounded_channel::<CastMessage>();
        let status = Arc::new(Mutex::new(CastSessionStatus {
            volume: 0.75,
            ..Default::default()
        }));

        let tx_hb = tx.clone();
        let st_bg = Arc::clone(&status);
        let bg_handle = tokio::spawn(async move {
            let mut hb = tokio::time::interval(Duration::from_secs(5));
            let mut len_buf = [0u8; 4];
            loop {
                tokio::select! {
                    _ = hb.tick() => {
                        let _ = tx_hb.send(CastMessage {
                            source_id: SENDER_ID.into(),
                            destination_id: "receiver-0".into(),
                            namespace: NS_HEARTBEAT.into(),
                            payload_utf8: r#"{"type":"PING"}"#.into(),
                        });
                    }
                    Some(msg) = rx.recv() => {
                        let framed = msg.encode_framed();
                        if writer.write_all(&framed).await.is_err() || writer.flush().await.is_err() {
                            break;
                        }
                    }
                    read_res = reader.read_exact(&mut len_buf) => {
                        if read_res.is_err() {
                            break;
                        }
                        let msg_len = u32::from_be_bytes(len_buf) as usize;
                        if msg_len == 0 || msg_len > 2 * 1024 * 1024 {
                            break;
                        }
                        let mut body = vec![0u8; msg_len];
                        if reader.read_exact(&mut body).await.is_err() {
                            break;
                        }
                        if let Ok(msg) = CastMessage::decode_body(&body) {
                            handle_incoming_cast_message(&msg, &tx_hb, &st_bg);
                        }
                    }
                }
            }
            debug!("Chromecast CastV2 background transport exited");
        });

        let session = Self {
            tx,
            req_id: AtomicU64::new(1),
            status,
            bg_handle,
        };

        // 1. Connect virtual channel to receiver-0 and launch Default Media Receiver.
        session.send_json("receiver-0", NS_CONNECTION, json!({ "type": "CONNECT" }))?;
        let rid = session.next_id();
        session.send_json(
            "receiver-0",
            NS_RECEIVER,
            json!({
                "type": "LAUNCH",
                "appId": DEFAULT_MEDIA_RECEIVER_APP_ID,
                "requestId": rid
            }),
        )?;

        // Wait up to 4s for transportId to arrive from RECEIVER_STATUS.
        for _ in 0..40 {
            if session.status.lock().transport_id.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if let Some(tid) = session.status.lock().transport_id.clone() {
            session.send_json(&tid, NS_CONNECTION, json!({ "type": "CONNECT" }))?;
            info!(host, transport_id = %tid, "connected to Chromecast Default Media Receiver");
        } else {
            warn!(
                host,
                "Chromecast connected, awaiting media receiver transportId"
            );
        }

        Ok(session)
    }

    fn next_id(&self) -> u64 {
        self.req_id.fetch_add(1, Ordering::Relaxed)
    }

    fn send_json(&self, dest: &str, ns: &str, payload: Value) -> Result<()> {
        self.tx
            .send(CastMessage {
                source_id: SENDER_ID.into(),
                destination_id: dest.into(),
                namespace: ns.into(),
                payload_utf8: payload.to_string(),
            })
            .map_err(|_| anyhow!("Chromecast session disconnected"))
    }

    pub fn snapshot(&self) -> CastSessionStatus {
        self.status.lock().clone()
    }

    pub async fn load_media(&self, req: &CastLoadRequest) -> Result<()> {
        let tid = self
            .status
            .lock()
            .transport_id
            .clone()
            .ok_or_else(|| anyhow!("Chromecast receiver app not ready yet"))?;
        let mut images = Vec::new();
        if let Some(art) = &req.artwork_url {
            images.push(json!({ "url": art }));
        }
        let mut media = json!({
            "contentId": req.stream_url,
            "contentType": req.content_type,
            "streamType": "BUFFERED",
            "metadata": {
                "metadataType": 3,
                "title": req.title,
                "artist": req.subtitle,
                "images": images,
            }
        });
        if let Some(dur) = req.duration_secs {
            media["duration"] = json!(dur);
        }
        let rid = self.next_id();
        self.send_json(
            &tid,
            NS_MEDIA,
            json!({
                "type": "LOAD",
                "requestId": rid,
                "autoplay": true,
                "currentTime": 0,
                "media": media
            }),
        )
    }

    pub fn play(&self) -> Result<()> {
        let (tid, msid) = {
            let s = self.status.lock();
            (s.transport_id.clone(), s.media_session_id)
        };
        if let (Some(tid), Some(msid)) = (tid, msid) {
            let rid = self.next_id();
            self.send_json(
                &tid,
                NS_MEDIA,
                json!({ "type": "PLAY", "mediaSessionId": msid, "requestId": rid }),
            )?;
        }
        Ok(())
    }

    pub fn pause(&self) -> Result<()> {
        let (tid, msid) = {
            let s = self.status.lock();
            (s.transport_id.clone(), s.media_session_id)
        };
        if let (Some(tid), Some(msid)) = (tid, msid) {
            let rid = self.next_id();
            self.send_json(
                &tid,
                NS_MEDIA,
                json!({ "type": "PAUSE", "mediaSessionId": msid, "requestId": rid }),
            )?;
        }
        Ok(())
    }

    pub fn seek(&self, position_ms: u64) -> Result<()> {
        let (tid, msid) = {
            let s = self.status.lock();
            (s.transport_id.clone(), s.media_session_id)
        };
        if let (Some(tid), Some(msid)) = (tid, msid) {
            let rid = self.next_id();
            self.send_json(
                &tid,
                NS_MEDIA,
                json!({
                    "type": "SEEK",
                    "mediaSessionId": msid,
                    "currentTime": position_ms as f64 / 1000.0,
                    "requestId": rid
                }),
            )?;
        }
        Ok(())
    }

    pub fn set_volume(&self, level: f32) -> Result<()> {
        let rid = self.next_id();
        let clamped = level.clamp(0.0, 1.0);
        self.status.lock().volume = clamped;
        self.send_json(
            "receiver-0",
            NS_RECEIVER,
            json!({
                "type": "SET_VOLUME",
                "volume": { "level": clamped },
                "requestId": rid
            }),
        )
    }

    pub fn set_muted(&self, muted: bool) -> Result<()> {
        let rid = self.next_id();
        self.status.lock().muted = muted;
        self.send_json(
            "receiver-0",
            NS_RECEIVER,
            json!({
                "type": "SET_VOLUME",
                "volume": { "muted": muted },
                "requestId": rid
            }),
        )
    }

    pub fn poll_status(&self) {
        if let Some(tid) = self.status.lock().transport_id.clone() {
            let rid = self.next_id();
            let _ = self.send_json(
                &tid,
                NS_MEDIA,
                json!({ "type": "GET_STATUS", "requestId": rid }),
            );
        }
    }

    pub fn stop(self) {
        if let Some(tid) = self.status.lock().transport_id.clone() {
            let rid = self.next_id();
            let _ = self.send_json(&tid, NS_MEDIA, json!({ "type": "STOP", "requestId": rid }));
        }
        self.bg_handle.abort();
    }
}

fn handle_incoming_cast_message(
    msg: &CastMessage,
    tx: &mpsc::UnboundedSender<CastMessage>,
    status: &Arc<Mutex<CastSessionStatus>>,
) {
    let Ok(val) = serde_json::from_str::<Value>(&msg.payload_utf8) else {
        return;
    };
    let kind = val.get("type").and_then(Value::as_str).unwrap_or("");
    match (msg.namespace.as_str(), kind) {
        (NS_HEARTBEAT, "PING") => {
            let _ = tx.send(CastMessage {
                source_id: SENDER_ID.into(),
                destination_id: msg.source_id.clone(),
                namespace: NS_HEARTBEAT.into(),
                payload_utf8: r#"{"type":"PONG"}"#.into(),
            });
        }
        (NS_RECEIVER, "RECEIVER_STATUS") => {
            let mut st = status.lock();
            if let Some(vol) = val.pointer("/status/volume/level").and_then(Value::as_f64) {
                st.volume = (vol as f32).clamp(0.0, 1.0);
            }
            if let Some(muted) = val.pointer("/status/volume/muted").and_then(Value::as_bool) {
                st.muted = muted;
            }
            if let Some(apps) = val
                .pointer("/status/applications")
                .and_then(Value::as_array)
                && let Some(tid) = apps
                    .first()
                    .and_then(|a| a.get("transportId"))
                    .and_then(Value::as_str)
            {
                st.transport_id = Some(tid.to_string());
            }
        }
        (NS_MEDIA, "MEDIA_STATUS") => {
            if let Some(first) = val
                .get("status")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
            {
                let mut st = status.lock();
                if let Some(msid) = first.get("mediaSessionId").and_then(Value::as_i64) {
                    st.media_session_id = Some(msid);
                }
                if let Some(ps) = first.get("playerState").and_then(Value::as_str) {
                    st.is_playing = ps == "PLAYING" || ps == "BUFFERING";
                }
                if let Some(ct) = first.get("currentTime").and_then(Value::as_f64) {
                    st.position_ms = (ct.max(0.0) * 1000.0) as u64;
                }
                if let Some(dur) = first.pointer("/media/duration").and_then(Value::as_f64) {
                    st.duration_ms = (dur.max(0.0) * 1000.0) as u64;
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn castv2_protobuf_framing_roundtrip() {
        let msg = CastMessage {
            source_id: "sender-glasstube".into(),
            destination_id: "receiver-0".into(),
            namespace: NS_HEARTBEAT.into(),
            payload_utf8: r#"{"type":"PING"}"#.into(),
        };
        let framed = msg.encode_framed();
        let len = u32::from_be_bytes([framed[0], framed[1], framed[2], framed[3]]) as usize;
        assert_eq!(len, framed.len() - 4);
        let decoded = CastMessage::decode_body(&framed[4..]).expect("decode CastMessage");
        assert_eq!(decoded, msg);
    }
}
