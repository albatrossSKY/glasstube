//! Milestone 25 — Cross-Platform Verification Suite (Windows, Linux & macOS)
//!
//! Verifies all five cross-platform reliability pillars on every CI runner OS:
//! 1. Audio playback lifecycle, real decoding, hardware output probing & device switching.
//! 2. Casting stack (hyper 1.x LAN HTTP proxy, RFC 9110 Ranges, DLNA/UPnP SOAP, CastV2, AirPlay).
//! 3. Authentication persistence, cookie rotation, multi-account switching & Sign Out cleanup.
//! 4. GPU -> Software wgpu -> CPU visualizer fallback & all 4 UI `GpuQualityMode` profiles.
//! 5. OS paths, config roundtrip, deep-link parsing, native RGBA icons & single-instance IPC.

use std::collections::HashMap;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use gt_audio::{AudioEngine, EngineCommand, EngineEvent};
use gt_auth::{
    AuthError, ChunkedSessionStore, KeyringKvBackend, SessionStore, apply_set_cookie_headers,
    merge_discovered_accounts, parse_cookie_input,
};
use gt_cast::airplay::{build_raop_sdp, build_rtp_l16_packet, parse_transport_server_port};
use gt_cast::chromecast::{CastLoadRequest, CastMessage};
use gt_cast::dlna::DlnaSession;
use gt_cast::proxy::{CastMediaProxy, ProxyAudioSource};
use gt_core::{
    AccountProfile, AppCommand, AppEvent, AudioCodec, AudioTelemetry, AuthStatus, CastDevice,
    CastProtocol, DeepLinkAction, DynamicPalette, GpuQualityMode, ResolvedStream, SoundLabState,
};
use gt_output::{SharedOutputControls, list_output_devices, open_output_with_mode};
use gt_ui::{GlassTubeApp, SharedWaker};
use gt_visualizer::VisualizerEngine;
use parking_lot::Mutex;
use reqwest::header::{HeaderMap, HeaderValue, SET_COOKIE};
use rust_glass::prelude::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn unique_temp_dir(prefix: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "{prefix}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_stereo_wav(sample_rate: u32, num_frames: u32) -> Vec<u8> {
    let channels: u16 = 2;
    let bits_per_sample: u16 = 16;
    let data_bytes = num_frames * channels as u32 * (bits_per_sample as u32 / 8);
    let mut buf = Vec::with_capacity(44 + data_bytes as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&channels.to_le_bytes());
    buf.extend_from_slice(&sample_rate.to_le_bytes());
    let byte_rate = sample_rate * channels as u32 * (bits_per_sample as u32 / 8);
    buf.extend_from_slice(&byte_rate.to_le_bytes());
    let block_align = channels * (bits_per_sample / 8);
    buf.extend_from_slice(&block_align.to_le_bytes());
    buf.extend_from_slice(&bits_per_sample.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_bytes.to_le_bytes());
    for i in 0..num_frames {
        let l = ((2.0 * std::f32::consts::PI * 440.0 * i as f32 / sample_rate as f32).sin()
            * 12_000.0) as i16;
        let r = ((2.0 * std::f32::consts::PI * 660.0 * i as f32 / sample_rate as f32).cos()
            * 12_000.0) as i16;
        buf.extend_from_slice(&l.to_le_bytes());
        buf.extend_from_slice(&r.to_le_bytes());
    }
    buf
}

#[derive(Default)]
struct MemoryKv {
    map: Mutex<HashMap<String, String>>,
    fail_key: Mutex<Option<String>>,
}

impl KeyringKvBackend for MemoryKv {
    fn backend_name(&self) -> &'static str {
        "xplat-memory-keyring"
    }
    fn get(&self, key: &str) -> Result<Option<String>, AuthError> {
        Ok(self.map.lock().get(key).cloned())
    }
    fn set(&self, key: &str, value: &str) -> Result<(), AuthError> {
        if self.fail_key.lock().as_deref() == Some(key) {
            return Err(AuthError::Keyring(format!(
                "injected write failure on {key}"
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

/// Pillar 1: Playback lifecycle, audio device enumeration, hardware open (when available),
/// graceful fallback on missing devices, and live `AudioEngine` control commands.
#[tokio::test]
async fn cross_platform_playback_engine_and_device_switching() {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    let devices = list_output_devices();
    println!(
        "[cross-platform:{os}/{arch}] enumerated {} audio output device(s): {:?}",
        devices.len(),
        devices
    );

    // Explicitly requesting a nonexistent device must return DeviceNotFound without panicking.
    let controls = Arc::new(SharedOutputControls::default());
    let missing = open_output_with_mode(
        Some("GlassTube-Nonexistent-DAC-9999"),
        Some(48_000),
        true,
        false,
        Arc::clone(&controls),
    );
    assert!(missing.is_err());

    // When the OS runner exposes real/virtual audio output devices (Windows/macOS/desktop Linux),
    // verify actual opening, Bit-Perfect negotiation, and device switching across them!
    if let Some(first) = devices.first() {
        let out_res = open_output_with_mode(
            Some(first),
            Some(48_000),
            false,
            false,
            Arc::clone(&controls),
        );
        if let Ok(out) = out_res {
            println!(
                "[cross-platform:{os}] opened output '{}' @ {} Hz ({} ch, fmt={})",
                out.device_name, out.sample_rate_hz, out.channels, out.sample_format_label
            );
            assert!(out.sample_rate_hz >= 8_000);
            assert!(out.channels >= 1);
            drop(out);

            // Switch to a second device if present, or re-open with Bit-Perfect requested.
            let second = devices.get(1).unwrap_or(first);
            if let Ok(switched) = open_output_with_mode(
                Some(second),
                Some(44_100),
                true,
                false,
                Arc::clone(&controls),
            ) {
                println!(
                    "[cross-platform:{os}] switched output '{}' (bit_perfect_intact={}, reason='{}')",
                    switched.device_name,
                    switched.bit_perfect_status.intact,
                    switched.bit_perfect_status.reason
                );
            }
        }
    }

    // Boot a live AudioEngine thread and exercise real local WAV playback + device switching +
    // Sound Lab DSP updates + Seek/Pause/Resume/Stop/Shutdown cleanly on every OS (including
    // headless Linux CI runners without an ALSA/PulseAudio sink!).
    let temp_dir = unique_temp_dir("gt_xplat_audio");
    let wav_path = temp_dir.join("probe.wav");
    let wav_bytes = make_stereo_wav(48_000, 24_000); // 500 ms
    std::fs::write(&wav_path, &wav_bytes).unwrap();

    let (ev_tx, ev_rx) = mpsc::channel::<EngineEvent>();
    let engine = AudioEngine::start(
        reqwest::Client::new(),
        tokio::runtime::Handle::current(),
        0.75,
        SoundLabState::default(),
        ev_tx,
    )
    .expect("start AudioEngine");

    // Switching to an unknown device must surface an EngineEvent::Error rather than crashing the thread.
    engine.send(EngineCommand::SelectDevice(Some(
        "GlassTube-Missing-Device".into(),
    )));

    // Update Sound Lab live (EQ enabled + smooth crossfade).
    let mut sl = SoundLabState {
        eq_enabled: true,
        ..Default::default()
    };
    sl.graphic_10_gains[1] = 4.0;
    engine.send(EngineCommand::UpdateSoundLab(sl));
    engine.send(EngineCommand::SetVolume(0.6));
    engine.send(EngineCommand::SetMuted(true));
    engine.send(EngineCommand::SetMuted(false));

    // Switch back to system default and play our real local WAV file.
    engine.send(EngineCommand::SelectDevice(None));
    engine.send(EngineCommand::Play {
        stream: ResolvedStream {
            video_id: "xplat_wav_01".into(),
            url: format!("file://{}", wav_path.display()),
            mime_type: "audio/wav".into(),
            codec: AudioCodec::Pcm,
            itag: 0,
            bitrate_bps: 1_536_000,
            sample_rate_hz: 48_000,
            bit_depth: Some(16),
            channels: 2,
            content_length: Some(wav_bytes.len() as u64),
            duration_ms: Some(500),
            local_file_path: Some(wav_path.to_string_lossy().into_owned()),
            loudness_db: Some(0.0),
            expires_at_epoch: None,
            playback_tracking_url: None,
            watchtime_tracking_url: None,
            resolver_source: "Cross-Platform Local WAV".into(),
        },
        override_data: None,
    });
    engine.send(EngineCommand::SeekMs(100));
    engine.send(EngineCommand::Pause);
    engine.send(EngineCommand::Resume);
    engine.send(EngineCommand::Stop);

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut saw_snapshot = false;
    let mut saw_missing_device_error = false;
    while Instant::now() < deadline {
        match ev_rx.recv_timeout(Duration::from_millis(80)) {
            Ok(EngineEvent::Snapshot(_)) => saw_snapshot = true,
            Ok(EngineEvent::Error(msg)) => {
                if msg.contains("GlassTube-Missing-Device") || msg.contains("no audio output") {
                    saw_missing_device_error = true;
                }
            }
            Ok(_) => {}
            Err(mpsc::RecvTimeoutError::Timeout) if saw_snapshot && saw_missing_device_error => {
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    engine.send(EngineCommand::Shutdown);

    assert!(saw_snapshot, "AudioEngine must emit live snapshots on {os}");
    assert!(
        saw_missing_device_error,
        "AudioEngine must report nonexistent device errors cleanly on {os}"
    );

    let _ = std::fs::remove_dir_all(&temp_dir);
}

/// Pillar 2: Real Casting HTTP proxy (`hyper` 1.x), RFC 9110 Range serving, DLNA SOAP transport,
/// Chromecast protobuf framing, and AirPlay RAOP packet generation across all OSes.
#[tokio::test]
async fn cross_platform_casting_proxy_dlna_and_protocols() {
    let temp_dir = unique_temp_dir("gt_xplat_cast");
    let audio_path = temp_dir.join("cast_track.wav");
    let wav = make_stereo_wav(44_100, 4_410);
    std::fs::write(&audio_path, &wav).unwrap();

    // 1. Live `hyper` 1.x CastMediaProxy serving local audio over loopback/LAN HTTP.
    let http = reqwest::Client::new();
    let proxy = CastMediaProxy::start(http.clone())
        .await
        .expect("start hyper cast media proxy");
    let url = proxy.set_source(
        ProxyAudioSource::LocalFile {
            path: audio_path.clone(),
            content_type: "audio/wav".into(),
        },
        "wav",
    );
    // Rewrite host to 127.0.0.1 for guaranteed loopback connectivity on restricted CI firewalls.
    let parsed_url = reqwest::Url::parse(&url).unwrap();
    let loopback_url = format!(
        "http://127.0.0.1:{}{}",
        parsed_url.port().unwrap(),
        parsed_url.path()
    );

    let head = http.head(&loopback_url).send().await.expect("HEAD proxy");
    assert_eq!(head.status().as_u16(), 200);
    assert_eq!(
        head.headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok()),
        Some(wav.len().to_string().as_str())
    );

    let ranged = http
        .get(&loopback_url)
        .header("Range", "bytes=0-127")
        .send()
        .await
        .expect("Range GET proxy");
    assert_eq!(ranged.status().as_u16(), 206);
    assert_eq!(ranged.bytes().await.unwrap().as_ref(), &wav[..128]);

    let bad_token = format!(
        "http://127.0.0.1:{}/stream/wrong-token-value.wav",
        parsed_url.port().unwrap()
    );
    let bad_status = http.get(&bad_token).send().await.unwrap().status().as_u16();
    assert!(
        bad_status == 403 || bad_status == 404,
        "wrong stream token must be rejected with 403/404, got {bad_status}"
    );

    let diag = proxy.diagnostics();
    assert!(diag.total_requests >= 3);
    assert_eq!(diag.upstream_errors, 0);

    // 2. Mock UPnP/DLNA SOAP MediaRenderer over loopback TCP.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dlna_addr = listener.local_addr().unwrap();
    let received_actions: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let actions_clone = Arc::clone(&received_actions);

    let mock_dlna = tokio::spawn(async move {
        for _ in 0..8 {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let actions = Arc::clone(&actions_clone);
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let action = req
                    .lines()
                    .find(|l| l.to_ascii_lowercase().starts_with("soapaction:"))
                    .unwrap_or("")
                    .to_string();
                actions.lock().push(action.clone());

                let body = if action.contains("GetPositionInfo") {
                    "<s:Envelope><s:Body><u:GetPositionInfoResponse><TrackDuration>00:03:45</TrackDuration><RelTime>00:01:12</RelTime></u:GetPositionInfoResponse></s:Body></s:Envelope>"
                } else {
                    "<s:Envelope><s:Body><ok/></s:Body></s:Envelope>"
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });

    let device = CastDevice {
        id: "dlna-xplat".into(),
        name: "Cross-Platform Speaker".into(),
        model: Some("UPnP Renderer".into()),
        host: "127.0.0.1".into(),
        port: dlna_addr.port(),
        protocol: CastProtocol::Dlna,
        control_url: Some(format!("http://{dlna_addr}/AVTransport/control")),
        rendering_control_url: Some(format!("http://{dlna_addr}/RenderingControl/control")),
    };
    let dlna = DlnaSession::new(http.clone(), &device).expect("create DlnaSession");
    dlna.load_and_play(&CastLoadRequest {
        stream_url: loopback_url,
        content_type: "audio/wav".into(),
        title: "Cross-Platform Test".into(),
        subtitle: "GlassTube".into(),
        artwork_url: None,
        duration_secs: Some(225.0),
    })
    .await
    .expect("DLNA load");
    dlna.pause().await.expect("DLNA pause");
    dlna.set_volume(0.65).await.expect("DLNA volume");
    let (pos_ms, dur_ms) = dlna.get_position_info().await.expect("DLNA position");
    assert_eq!(pos_ms, 72_000);
    assert_eq!(dur_ms, 225_000);
    dlna.stop().await.expect("DLNA stop");
    mock_dlna.abort();

    // 3. Chromecast CastV2 protobuf wire framing + AirPlay RAOP SDP & RTP packetization.
    let msg = CastMessage {
        source_id: "sender-0".into(),
        destination_id: "receiver-0".into(),
        namespace: "urn:x-cast:com.google.cast.tp.heartbeat".into(),
        payload_utf8: r#"{"type":"PING"}"#.into(),
    };
    let framed = msg.encode_framed();
    let decoded = CastMessage::decode_body(&framed[4..]).expect("decode CastV2 frame");
    assert_eq!(decoded.payload_utf8, r#"{"type":"PING"}"#);

    let sdp = build_raop_sdp(42, "127.0.0.1", "127.0.0.1");
    assert!(sdp.contains("m=audio 0 RTP/AVP 96"));
    assert_eq!(
        parse_transport_server_port(
            "Transport: RTP/AVP/UDP;unicast;server_port=6000;control_port=6001"
        ),
        Some(6000)
    );
    let rtp = build_rtp_l16_packet(1, 352, 0x1234_5678, &[100, -100, 200, -200]);
    assert_eq!(rtp.len(), 12 + 8);

    let _ = std::fs::remove_dir_all(&temp_dir);
}

/// Pillar 3: Authentication lifecycle — cookie parsing, rotation, interrupted save rollback,
/// multi-account persistence across restarts, and complete Sign Out scrubbing.
#[tokio::test]
async fn cross_platform_auth_persistence_rotation_and_signout() {
    let mut session = parse_cookie_input(
        "SAPISID=xplat_sapisid_001; __Secure-3PAPISID=xplat_sapisid_001; SID=xplat_sid_001; __Secure-1PSIDTS=ts_v1",
    )
    .expect("parse cookies");

    // Apply rotated Set-Cookie header + expire an old short-lived token.
    let mut headers = HeaderMap::new();
    headers.append(
        SET_COOKIE,
        HeaderValue::from_static("__Secure-1PSIDTS=ts_v2; Path=/; Secure; HttpOnly"),
    );
    headers.append(
        SET_COOKIE,
        HeaderValue::from_static("__Secure-3PSIDCC=expired; Max-Age=0; Path=/"),
    );
    headers.append(
        SET_COOKIE,
        HeaderValue::from_static("SAPISID=; Max-Age=0; Path=/"),
    );
    let rotated = apply_set_cookie_headers(&mut session, &headers);
    assert!(rotated);
    assert_eq!(
        session.cookies.get("__Secure-1PSIDTS").map(String::as_str),
        Some("ts_v2")
    );
    assert_eq!(session.primary_sapisid(), Some("xplat_sapisid_001"));

    session.accounts = vec![
        AccountProfile {
            name: "Personal".into(),
            handle: Some("@personal".into()),
            email: Some("personal@example.com".into()),
            avatar_url: None,
            auth_user: "0".into(),
            page_id: None,
            is_brand_account: false,
            is_selected: false,
        },
        AccountProfile {
            name: "Brand Studio".into(),
            handle: Some("@studio".into()),
            email: None,
            avatar_url: None,
            auth_user: "0".into(),
            page_id: Some("1020304050".into()),
            is_brand_account: true,
            is_selected: true,
        },
    ];
    session.page_id = Some("1020304050".into());

    // Transactional v2 store + simulated crash mid-write -> previous generation stays intact!
    let store = ChunkedSessionStore::new(MemoryKv::default());
    store.save(&session).expect("initial v2 save");

    *store.backend().fail_key.lock() = Some("ytmusic_session_v1_g1_part_0".into());
    let mut crashed = session.clone();
    crashed
        .cookies
        .insert("__Secure-1PSIDTS".into(), "ts_crashed".into());
    assert!(store.save(&crashed).is_err());

    let loaded = store.load().unwrap().expect("rolled back session");
    assert_eq!(
        loaded.cookies.get("__Secure-1PSIDTS").map(String::as_str),
        Some("ts_v2")
    );
    assert_eq!(loaded.accounts.len(), 2);

    // SQLite persistence + merge across restart + Sign Out scrub.
    let db = gt_db::Database::open_in_memory().await.unwrap();
    db.save_accounts(&loaded.accounts).await.unwrap();
    let merged = merge_discovered_accounts(
        &loaded.accounts,
        &db.list_accounts().await.unwrap(),
        &loaded.auth_user,
        loaded.page_id.as_deref(),
    );
    assert_eq!(merged.len(), 2);
    assert!(merged[0].is_selected);

    store.clear().unwrap();
    db.clear_user_caches().await.unwrap();
    assert!(store.load().unwrap().is_none());
    assert!(db.list_accounts().await.unwrap().is_empty());
}

/// Pillar 4: GPU -> Software wgpu -> CPU fallback rendering & UI across all 4 `GpuQualityMode` profiles.
#[test]
fn cross_platform_gpu_software_and_cpu_fallback_rendering() {
    let os = std::env::consts::OS;
    let mut tel = AudioTelemetry {
        bass: 0.72,
        mids: 0.55,
        treble: 0.48,
        rms_left: 0.62,
        rms_right: 0.59,
        beat_energy: 0.85,
        ..Default::default()
    };
    for (i, b) in tel.bands_64.iter_mut().enumerate() {
        *b = ((i as f32 / 64.0) * std::f32::consts::PI).sin().abs();
    }
    let palette = DynamicPalette {
        primary: [0.90, 0.24, 0.43],
        secondary: [0.36, 0.45, 0.96],
    };

    // 1. Auto-selected engine (Hardware GPU -> Software wgpu -> CPU) must NEVER panic on any OS!
    let mut auto_engine = VisualizerEngine::new();
    println!(
        "[cross-platform:{os}] VisualizerEngine::new() selected backend: '{}' (is_gpu={})",
        auto_engine.backend_label(),
        auto_engine.is_gpu_backend()
    );
    let auto_frame = auto_engine.render_frame(160, 90, 0.016, &tel, Some(palette));
    assert_eq!(auto_frame.len(), 160 * 90 * 4);
    assert!(auto_frame.iter().any(|&b| b > 0));

    // 2. Explicit software-fallback-or-CPU path must render cleanly everywhere.
    let mut fallback_engine = VisualizerEngine::new_fallback_gpu_or_cpu();
    println!(
        "[cross-platform:{os}] VisualizerEngine::new_fallback_gpu_or_cpu() backend: '{}'",
        fallback_engine.backend_label()
    );
    let fb_frame = fallback_engine.render_frame(160, 90, 0.016, &tel, Some(palette));
    assert_eq!(fb_frame.len(), 160 * 90 * 4);
    assert!(fb_frame.iter().any(|&b| b > 0));

    // 3. Pure-CPU fallback engine must deterministically render every built-in preset.
    let mut cpu_engine = VisualizerEngine::new_cpu();
    assert!(!cpu_engine.is_gpu_backend());
    assert_eq!(cpu_engine.backend_label(), "CPU Fallback");
    for idx in 0..gt_visualizer::BUILTIN_PRESETS.len() {
        cpu_engine.select_preset(idx);
        let rgba = cpu_engine.render_frame(120, 68, 0.016, &tel, Some(palette));
        assert_eq!(rgba.len(), 120 * 68 * 4);
        assert!(rgba.iter().any(|&b| b > 0));
    }

    // 4. UI renders cleanly across all 4 GpuQualityMode profiles without requiring a display server.
    let (cmd_tx, _cmd_rx) = mpsc::channel::<AppCommand>();
    let (_ev_tx, ev_rx) = mpsc::channel::<AppEvent>();
    let waker: SharedWaker = Arc::new(Mutex::new(None));
    let mut app = GlassTubeApp::new(
        gt_config::AppConfig::default(),
        None,
        AuthStatus::GuestPreview,
        cmd_tx,
        ev_rx,
        waker,
    );
    let mut ctx = Context::new();
    app.setup(&mut ctx);
    let frame = FrameInfo::default();
    for (idx, mode) in GpuQualityMode::ALL.into_iter().enumerate() {
        app.config.gpu_quality = mode;
        for step in 0..3 {
            ctx.begin_frame(
                vec2(1280.0, 800.0),
                1.0,
                (idx * 3 + step) as f64 * 0.016,
                &[],
            );
            app.update(&mut ctx, &frame);
            ctx.end_frame();
        }
    }
}

/// Pillar 5: OS-native config paths, deep-links, embedded RGBA icons, and single-instance IPC.
#[test]
fn cross_platform_paths_deeplinks_icons_and_single_instance() {
    let paths = gt_config::AppPaths::resolve().expect("resolve OS paths");
    assert!(paths.database_file().ends_with("glasstube.db"));
    assert!(paths.config_file().ends_with("config.toml"));

    // Config save/load roundtrip on host filesystem.
    let temp_dir = unique_temp_dir("gt_xplat_cfg");
    let cfg_path = temp_dir.join("config.toml");
    let cfg = gt_config::AppConfig {
        volume: 0.64,
        gpu_quality: GpuQualityMode::Balanced,
        ..Default::default()
    };
    cfg.save(&cfg_path).expect("save config");
    let loaded = gt_config::AppConfig::load(&cfg_path).expect("load config");
    assert!((loaded.volume - 0.64).abs() < 1e-4);
    assert_eq!(loaded.gpu_quality, GpuQualityMode::Balanced);

    // Deep-link URL routing across custom schemes and YouTube Music web links.
    assert_eq!(
        gt_platform::parse_deep_link("glasstube://play/dQw4w9WgXcQ"),
        Some(DeepLinkAction::PlayVideo {
            video_id: "dQw4w9WgXcQ".into(),
            playlist_id: None,
        })
    );
    assert_eq!(
        gt_platform::parse_deep_link("https://music.youtube.com/watch?v=dQw4w9WgXcQ"),
        Some(DeepLinkAction::PlayVideo {
            video_id: "dQw4w9WgXcQ".into(),
            playlist_id: None,
        })
    );
    assert_eq!(
        gt_platform::parse_deep_link("ytmusic://search?q=synthwave"),
        Some(DeepLinkAction::Search {
            query: "synthwave".into(),
        })
    );

    // Embedded vacuum-tube RGBA icon decoding for taskbar (64x64) and system tray (32x32).
    let (tw, th, tray_rgba) = gt_platform::glasstube_icon_rgba(32);
    assert_eq!((tw, th), (32, 32));
    assert_eq!(tray_rgba.len(), 32 * 32 * 4);
    assert!(tray_rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 200));

    let (ww, wh, win_rgba) = gt_platform::glasstube_icon_rgba(64);
    assert_eq!((ww, wh), (64, 64));
    assert_eq!(win_rgba.len(), 64 * 64 * 4);

    // Single-instance IPC lock + deep-link forwarding to the primary instance.
    let ipc_dir = unique_temp_dir("gt_xplat_ipc");
    match gt_platform::acquire_or_forward(&ipc_dir, None).expect("acquire primary") {
        gt_platform::InstanceAcquisition::Primary { guard, rx } => {
            let second =
                gt_platform::acquire_or_forward(&ipc_dir, Some("glasstube://play/xplat_forwarded"))
                    .expect("forward to primary");
            assert!(matches!(
                second,
                gt_platform::InstanceAcquisition::ForwardedToPrimary
            ));
            let received = rx
                .recv_timeout(Duration::from_secs(2))
                .expect("primary instance must receive forwarded deep link");
            assert_eq!(received, "glasstube://play/xplat_forwarded");
            drop(guard);
        }
        gt_platform::InstanceAcquisition::ForwardedToPrimary => {
            panic!("first acquire_or_forward in a fresh temp dir must become Primary");
        }
    }

    let _ = std::fs::remove_dir_all(&temp_dir);
    let _ = std::fs::remove_dir_all(&ipc_dir);
}
