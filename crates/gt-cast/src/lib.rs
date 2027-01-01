pub mod airplay;
pub mod chromecast;
pub mod discovery;
pub mod dlna;
pub mod proxy;

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Result, anyhow};
use gt_core::{CastDevice, CastProtocol, CastState, MediaItem, ResolvedStream};
use tracing::{info, warn};

use crate::airplay::AirPlaySession;
use crate::chromecast::{CastLoadRequest, ChromecastSession};
use crate::dlna::DlnaSession;
pub use crate::proxy::{ByteRangeOutcome, ProxyConfig, ProxyDiagnostics, parse_byte_range};
use crate::proxy::{CastMediaProxy, ProxyAudioSource, detect_lan_ipv4};

enum ActiveCastBackend {
    Chromecast(ChromecastSession),
    Dlna(DlnaSession),
    AirPlay(AirPlaySession),
}

/// High-level unified Cast controller coordinating mDNS/SSDP discovery, local LAN audio proxy,
/// and active Chromecast / DLNA / AirPlay playback sessions.
pub struct CastManager {
    http: reqwest::Client,
    proxy: Option<CastMediaProxy>,
    devices: Vec<CastDevice>,
    active_device: Option<CastDevice>,
    backend: Option<ActiveCastBackend>,
    state: CastState,
}

impl CastManager {
    pub async fn new(http: reqwest::Client) -> Self {
        let proxy = match CastMediaProxy::start(http.clone()).await {
            Ok(p) => Some(p),
            Err(err) => {
                warn!("could not start Cast local media proxy: {err}");
                None
            }
        };
        Self {
            http,
            proxy,
            devices: Vec::new(),
            active_device: None,
            backend: None,
            state: CastState {
                volume: 0.80,
                ..Default::default()
            },
        }
    }

    pub fn state(&self) -> CastState {
        self.state.clone()
    }

    pub fn is_connected(&self) -> bool {
        self.active_device.is_some() && self.backend.is_some()
    }

    pub fn proxy_diagnostics(&self) -> Option<ProxyDiagnostics> {
        self.proxy.as_ref().map(CastMediaProxy::diagnostics)
    }

    /// Scans the local Wi-Fi network concurrently via mDNS (`_googlecast`, `_raop`, `_airplay`)
    /// and SSDP (`MediaRenderer`, `AVTransport`).
    pub async fn discover(&mut self) -> CastState {
        self.state.scanning = true;
        self.state.status_note = Some("Scanning Wi-Fi for Chromecast, AirPlay & DLNA…".into());
        let found = discovery::discover_all_devices(&self.http, Duration::from_millis(1600)).await;
        self.devices = found.clone();
        self.state.devices = found;
        self.state.scanning = false;
        self.state.status_note = if self.devices.is_empty() {
            Some("No Chromecast, AirPlay, or DLNA speakers found on this Wi-Fi.".into())
        } else {
            Some(format!(
                "Found {} speaker/TV device(s).",
                self.devices.len()
            ))
        };
        self.state.clone()
    }

    /// Connects to a previously discovered Cast device by `device_id`.
    pub async fn connect(&mut self, device_id: &str) -> Result<CastState> {
        let device = self
            .devices
            .iter()
            .find(|d| d.id == device_id)
            .cloned()
            .ok_or_else(|| anyhow!("Cast device not found — scan again"))?;

        self.disconnect().await;

        let backend = match device.protocol {
            CastProtocol::Chromecast => {
                let sess = ChromecastSession::connect(&device.host, device.port).await?;
                ActiveCastBackend::Chromecast(sess)
            }
            CastProtocol::Dlna => {
                let sess = DlnaSession::new(self.http.clone(), &device)?;
                ActiveCastBackend::Dlna(sess)
            }
            CastProtocol::AirPlay => {
                let local_ip = detect_lan_ipv4();
                let sess = AirPlaySession::connect(&device.host, device.port, &local_ip).await?;
                ActiveCastBackend::AirPlay(sess)
            }
        };

        info!(
            device = %device.name,
            protocol = ?device.protocol,
            host = %device.host,
            port = device.port,
            "connected to Cast target"
        );
        self.active_device = Some(device.clone());
        self.backend = Some(backend);
        self.state.active_device = Some(device.clone());
        self.state.status_note = Some(format!(
            "Connected to {} ({})",
            device.name,
            device.protocol.label()
        ));
        Ok(self.state.clone())
    }

    /// Loads and starts playing a resolved track (remote YTM stream or local FLAC/MP3 file) on the connected speaker/TV.
    pub async fn play_stream(
        &mut self,
        item: &MediaItem,
        stream: &ResolvedStream,
    ) -> Result<CastState> {
        let Some(backend) = &self.backend else {
            return Err(anyhow!("no active Cast device connected"));
        };
        let proxy = self
            .proxy
            .as_ref()
            .ok_or_else(|| anyhow!("Cast media proxy unavailable"))?;

        let content_type = if !stream.mime_type.trim().is_empty() {
            stream
                .mime_type
                .split(';')
                .next()
                .unwrap_or("audio/mp4")
                .trim()
                .to_string()
        } else {
            match stream.codec {
                gt_core::AudioCodec::Flac => "audio/flac".into(),
                gt_core::AudioCodec::Opus => "audio/webm".into(),
                gt_core::AudioCodec::Mp3 => "audio/mpeg".into(),
                _ => "audio/mp4".into(),
            }
        };
        let ext = stream.codec.container_hint();

        let source = if let Some(local) = &stream.local_file_path {
            ProxyAudioSource::LocalFile {
                path: PathBuf::from(local),
                content_type: content_type.clone(),
            }
        } else {
            ProxyAudioSource::RemoteUrl {
                url: stream.url.clone(),
                content_type: content_type.clone(),
                content_length: stream.content_length,
            }
        };
        let proxy_url = proxy.set_source(source, ext);

        let load_req = CastLoadRequest {
            stream_url: proxy_url,
            content_type,
            title: item.title.clone(),
            subtitle: item.subtitle.clone(),
            artwork_url: item.thumbnail_url.clone(),
            duration_secs: stream.duration_ms.map(|ms| ms as f64 / 1000.0),
        };

        match backend {
            ActiveCastBackend::Chromecast(cc) => {
                cc.load_media(&load_req).await?;
            }
            ActiveCastBackend::Dlna(dlna) => {
                dlna.load_and_play(&load_req).await?;
            }
            ActiveCastBackend::AirPlay(ap) => {
                let bytes = if let Some(local) = &stream.local_file_path {
                    tokio::fs::read(local).await?
                } else {
                    download_stream_bytes_chunked(&self.http, &stream.url, stream.content_length)
                        .await?
                };
                ap.stream_audio_bytes(bytes, ext).await?;
            }
        }

        self.state.is_playing = true;
        self.state.position_ms = 0;
        self.state.duration_ms = stream.duration_ms.unwrap_or(0);
        self.state.status_note = Some(format!(
            "Casting \"{}\" to {}",
            item.title,
            self.active_device
                .as_ref()
                .map(|d| d.name.as_str())
                .unwrap_or("Speaker")
        ));
        Ok(self.state.clone())
    }

    pub async fn set_playing(&mut self, play: bool) -> Result<CastState> {
        if let Some(backend) = &self.backend {
            match backend {
                ActiveCastBackend::Chromecast(cc) => {
                    if play {
                        cc.play()?;
                    } else {
                        cc.pause()?;
                    }
                }
                ActiveCastBackend::Dlna(dlna) => {
                    if play {
                        dlna.play().await?;
                    } else {
                        dlna.pause().await?;
                    }
                }
                ActiveCastBackend::AirPlay(ap) => {
                    ap.set_paused(!play).await?;
                }
            }
            self.state.is_playing = play;
        }
        Ok(self.state.clone())
    }

    pub async fn seek(&mut self, position_ms: u64) -> Result<CastState> {
        if let Some(backend) = &self.backend {
            match backend {
                ActiveCastBackend::Chromecast(cc) => cc.seek(position_ms)?,
                ActiveCastBackend::Dlna(dlna) => dlna.seek(position_ms).await?,
                ActiveCastBackend::AirPlay(_) => {}
            }
            self.state.position_ms = position_ms;
        }
        Ok(self.state.clone())
    }

    pub async fn set_volume(&mut self, volume: f32) -> Result<CastState> {
        let clamped = volume.clamp(0.0, 1.0);
        if let Some(backend) = &self.backend {
            match backend {
                ActiveCastBackend::Chromecast(cc) => cc.set_volume(clamped)?,
                ActiveCastBackend::Dlna(dlna) => dlna.set_volume(clamped).await?,
                ActiveCastBackend::AirPlay(ap) => ap.set_volume(clamped).await?,
            }
        }
        self.state.volume = clamped;
        Ok(self.state.clone())
    }

    pub async fn set_muted(&mut self, muted: bool) -> Result<CastState> {
        if let Some(backend) = &self.backend {
            match backend {
                ActiveCastBackend::Chromecast(cc) => cc.set_muted(muted)?,
                ActiveCastBackend::Dlna(dlna) => dlna.set_mute(muted).await?,
                ActiveCastBackend::AirPlay(ap) => {
                    ap.set_volume(if muted { 0.0 } else { self.state.volume })
                        .await?;
                }
            }
        }
        self.state.muted = muted;
        Ok(self.state.clone())
    }

    /// Polls live position/duration from the active Cast receiver (called every ~1s).
    pub async fn poll_status(&mut self) -> Option<CastState> {
        let backend = self.backend.as_ref()?;
        match backend {
            ActiveCastBackend::Chromecast(cc) => {
                cc.poll_status();
                let snap = cc.snapshot();
                self.state.is_playing = snap.is_playing;
                self.state.position_ms = snap.position_ms;
                if snap.duration_ms > 0 {
                    self.state.duration_ms = snap.duration_ms;
                }
                self.state.volume = snap.volume;
                self.state.muted = snap.muted;
            }
            ActiveCastBackend::Dlna(dlna) => {
                if let Ok((pos, dur)) = dlna.get_position_info().await {
                    self.state.position_ms = pos;
                    if dur > 0 {
                        self.state.duration_ms = dur;
                    }
                }
            }
            ActiveCastBackend::AirPlay(ap) => {
                let (pos, dur) = ap.position_and_duration_ms();
                self.state.is_playing = ap.is_playing();
                self.state.position_ms = pos;
                if dur > 0 {
                    self.state.duration_ms = dur;
                }
            }
        }
        Some(self.state.clone())
    }

    /// Stops remote playback, clears the local proxy, and disconnects cleanly.
    pub async fn disconnect(&mut self) -> CastState {
        if let Some(proxy) = &self.proxy {
            proxy.clear();
        }
        if let Some(backend) = self.backend.take() {
            match backend {
                ActiveCastBackend::Chromecast(cc) => cc.stop(),
                ActiveCastBackend::Dlna(dlna) => {
                    let _ = dlna.stop().await;
                }
                ActiveCastBackend::AirPlay(ap) => ap.teardown().await,
            }
        }
        self.active_device = None;
        self.state.active_device = None;
        self.state.is_playing = false;
        self.state.position_ms = 0;
        self.state.status_note = Some("Disconnected from speaker/TV.".into());
        self.state.clone()
    }
}

async fn download_stream_bytes_chunked(
    http: &reqwest::Client,
    url: &str,
    known_len: Option<u64>,
) -> Result<Vec<u8>> {
    const CHUNK_BYTES: u64 = 1024 * 1024;
    let use_query_range = url.contains("googlevideo.com");
    let ua = if url.contains("c=IOS_PRODUCER") {
        "com.google.ios.youtubeproducer/0.147.945 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)"
    } else if url.contains("c=ANDROID_VR") {
        "com.google.android.apps.youtube.vr.oculus/1.60.19 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip"
    } else if url.contains("c=IOS") {
        "com.google.ios.youtube/21.26.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)"
    } else {
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/133.0.0.0 Safari/537.36"
    };

    let mut total_len = known_len.filter(|&n| n > 0).or_else(|| {
        url.split_once('?')?
            .1
            .split('&')
            .find_map(|p| p.strip_prefix("clen=")?.parse::<u64>().ok())
            .filter(|&n| n > 0)
    });
    let mut out = Vec::new();
    let mut offset: u64 = 0;

    loop {
        if let Some(total) = total_len
            && offset >= total
        {
            break;
        }
        let end = match total_len {
            Some(total) => (offset + CHUNK_BYTES - 1).min(total - 1),
            None => offset + CHUNK_BYTES - 1,
        };

        let req = if use_query_range {
            let sep = if url.contains('?') { '&' } else { '?' };
            let ranged_url = format!("{url}{sep}range={offset}-{end}");
            http.get(&ranged_url)
                .header(reqwest::header::USER_AGENT, ua)
        } else {
            http.get(url)
                .header(reqwest::header::RANGE, format!("bytes={offset}-{end}"))
                .header(reqwest::header::USER_AGENT, ua)
        };

        let resp = req
            .timeout(std::time::Duration::from_secs(20))
            .send()
            .await?
            .error_for_status()?;
        let status = resp.status().as_u16();
        if total_len.is_none() {
            total_len = resp
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.rsplit('/').next())
                .and_then(|s| s.parse::<u64>().ok());
        }
        let chunk = resp.bytes().await?;
        if chunk.is_empty() {
            break;
        }
        out.extend_from_slice(&chunk);
        offset += chunk.len() as u64;
        if !use_query_range && status == 200 {
            break;
        }
        if total_len.is_none() && (chunk.len() as u64) < CHUNK_BYTES {
            break;
        }
    }

    if out.is_empty() {
        anyhow::bail!("downloaded audio stream for AirPlay was empty");
    }
    Ok(out)
}
