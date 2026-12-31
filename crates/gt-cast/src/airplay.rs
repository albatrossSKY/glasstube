use std::io::Cursor;
use std::net::UdpSocket;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use rand::Rng;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tracing::{debug, info, warn};

const RAOP_SAMPLE_RATE: u32 = 44_100;
const RAOP_FRAMES_PER_PACKET: usize = 352;

/// Pure-Rust AirPlay 1 (RAOP) RTSP + UDP RTP L16 44.1kHz stereo audio session.
/// Works seamlessly with AirPlay 1 speakers, Shairport-Sync, Apple TV / AirPort Express, and compatible AVRs.
pub struct AirPlaySession {
    host: String,
    session_uri: String,
    dacp_id: String,
    rtsp: Arc<Mutex<TcpStream>>,
    cseq: AtomicU32,
    server_port: u16,
    rtp_ssrc: u32,
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    position_ms: Arc<AtomicU64>,
    duration_ms: Arc<AtomicU64>,
    stream_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl AirPlaySession {
    pub async fn connect(host: &str, port: u16, local_ip: &str) -> Result<Self> {
        let mut tcp =
            tokio::time::timeout(Duration::from_secs(5), TcpStream::connect((host, port)))
                .await
                .context("timed out connecting to AirPlay RTSP server")??;
        let _ = tcp.set_nodelay(true);

        let mut rng = rand::rngs::OsRng;
        let session_id: u32 = rng.r#gen();
        let dacp_id = format!("{:016X}", rng.r#gen::<u64>());
        let rtp_ssrc: u32 = rng.r#gen();
        let session_uri = format!("rtsp://{local_ip}/{session_id}");
        let cseq = AtomicU32::new(1);

        // 1. OPTIONS
        let _ = send_rtsp(&mut tcp, "OPTIONS", "*", &cseq, &dacp_id, &[], None).await?;

        // 2. ANNOUNCE (SDP describing 44.1 kHz 16-bit uncompressed L16 stereo PCM, payload type 96)
        let sdp = build_raop_sdp(session_id, local_ip, host);
        let ann = send_rtsp(
            &mut tcp,
            "ANNOUNCE",
            &session_uri,
            &cseq,
            &dacp_id,
            &[("Content-Type", "application/sdp")],
            Some(sdp.as_bytes()),
        )
        .await?;
        if ann.status >= 400 {
            return Err(anyhow!(
                "AirPlay ANNOUNCE rejected with RTSP {} (device may require AirPlay 2 HAP pairing)",
                ann.status
            ));
        }

        // 3. SETUP (UDP transport ports)
        let setup = send_rtsp(
            &mut tcp,
            "SETUP",
            &session_uri,
            &cseq,
            &dacp_id,
            &[(
                "Transport",
                "RTP/AVP/UDP;unicast;interleaved=0-1;mode=record;control_port=6001;timing_port=6002",
            )],
            None,
        )
        .await?;
        if setup.status >= 400 {
            return Err(anyhow!("AirPlay SETUP rejected with RTSP {}", setup.status));
        }
        let server_port = parse_transport_server_port(&setup.headers)
            .ok_or_else(|| anyhow!("AirPlay SETUP response missing server_port"))?;

        // 4. RECORD
        let rec = send_rtsp(
            &mut tcp,
            "RECORD",
            &session_uri,
            &cseq,
            &dacp_id,
            &[("Range", "npt=0-"), ("RTP-Info", "seq=1;rtptime=0")],
            None,
        )
        .await?;
        if rec.status >= 400 {
            return Err(anyhow!("AirPlay RECORD rejected with RTSP {}", rec.status));
        }

        info!(
            host,
            port, server_port, "AirPlay RAOP RTSP session established"
        );

        Ok(Self {
            host: host.to_string(),
            session_uri,
            dacp_id,
            rtsp: Arc::new(Mutex::new(tcp)),
            cseq,
            server_port,
            rtp_ssrc,
            paused: Arc::new(AtomicBool::new(false)),
            stopped: Arc::new(AtomicBool::new(false)),
            position_ms: Arc::new(AtomicU64::new(0)),
            duration_ms: Arc::new(AtomicU64::new(0)),
            stream_thread: Mutex::new(None),
        })
    }

    /// Downloads/reads the audio source, decodes to 44.1 kHz L16 stereo PCM via `symphonia`,
    /// and streams real-time paced UDP RTP packets to the AirPlay speaker.
    pub async fn stream_audio_bytes(&self, audio_bytes: Vec<u8>, ext_hint: &str) -> Result<()> {
        self.stop_stream_thread().await;

        let paused = Arc::clone(&self.paused);
        paused.store(false, Ordering::Relaxed);
        let stopped = Arc::new(AtomicBool::new(false));
        let prev_stop = Arc::clone(&self.stopped);
        prev_stop.store(false, Ordering::Relaxed);

        let pos_ms = Arc::clone(&self.position_ms);
        let dur_ms = Arc::clone(&self.duration_ms);
        pos_ms.store(0, Ordering::Relaxed);

        let dest_addr = format!("{}:{}", self.host, self.server_port);
        let ssrc = self.rtp_ssrc;
        let ext = ext_hint.to_string();
        let stop_flag = Arc::clone(&self.stopped);
        let _ = stopped;

        let handle = std::thread::Builder::new()
            .name("gt-airplay-rtp".into())
            .spawn(move || {
                if let Err(err) = stream_pcm_over_rtp(
                    audio_bytes,
                    &ext,
                    &dest_addr,
                    ssrc,
                    paused,
                    stop_flag,
                    pos_ms,
                    dur_ms,
                ) {
                    warn!("AirPlay RTP audio stream ended: {err}");
                }
            })?;

        *self.stream_thread.lock().await = Some(handle);
        Ok(())
    }

    pub async fn set_paused(&self, is_paused: bool) -> Result<()> {
        self.paused.store(is_paused, Ordering::Relaxed);
        if is_paused {
            let mut tcp = self.rtsp.lock().await;
            let _ = send_rtsp(
                &mut tcp,
                "FLUSH",
                &self.session_uri,
                &self.cseq,
                &self.dacp_id,
                &[("RTP-Info", "seq=0;rtptime=0")],
                None,
            )
            .await;
        }
        Ok(())
    }

    /// Sets AirPlay volume (`0.0..=1.0`), mapped onto Apple's RAOP dB scale (`-144.0` mute, `-30.0..=0.0` dB).
    pub async fn set_volume(&self, level: f32) -> Result<()> {
        let db = linear_to_raop_db(level);
        let body = format!("volume: {db:.6}\r\n");
        let mut tcp = self.rtsp.lock().await;
        let _ = send_rtsp(
            &mut tcp,
            "SET_PARAMETER",
            &self.session_uri,
            &self.cseq,
            &self.dacp_id,
            &[("Content-Type", "text/parameters")],
            Some(body.as_bytes()),
        )
        .await?;
        Ok(())
    }

    pub fn position_and_duration_ms(&self) -> (u64, u64) {
        (
            self.position_ms.load(Ordering::Relaxed),
            self.duration_ms.load(Ordering::Relaxed),
        )
    }

    pub fn is_playing(&self) -> bool {
        !self.paused.load(Ordering::Relaxed) && !self.stopped.load(Ordering::Relaxed)
    }

    async fn stop_stream_thread(&self) {
        self.stopped.store(true, Ordering::Relaxed);
        if let Some(h) = self.stream_thread.lock().await.take() {
            let _ = tokio::task::spawn_blocking(move || {
                let _ = h.join();
            })
            .await;
        }
    }

    pub async fn teardown(self) {
        self.stop_stream_thread().await;
        let mut tcp = self.rtsp.lock().await;
        let _ = send_rtsp(
            &mut tcp,
            "TEARDOWN",
            &self.session_uri,
            &self.cseq,
            &self.dacp_id,
            &[],
            None,
        )
        .await;
    }
}

pub fn linear_to_raop_db(level: f32) -> f32 {
    let v = level.clamp(0.0, 1.0);
    if v <= 0.001 {
        -144.0
    } else {
        -30.0 * (1.0 - v)
    }
}

pub fn build_raop_sdp(session_id: u32, local_ip: &str, remote_ip: &str) -> String {
    format!(
        "v=0\r\n\
         o=iTunes {session_id} 0 IN IP4 {local_ip}\r\n\
         s=GlassTube\r\n\
         c=IN IP4 {remote_ip}\r\n\
         t=0 0\r\n\
         m=audio 0 RTP/AVP 96\r\n\
         a=rtpmap:96 L16/44100/2\r\n\
         a=fmtp:96 352 0 16 40 10 14 2 255 0 0 44100\r\n"
    )
}

pub fn parse_transport_server_port(headers: &str) -> Option<u16> {
    for line in headers.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("transport:") {
            for part in line[10..].split(';') {
                if let Some((k, v)) = part.trim().split_once('=')
                    && k.eq_ignore_ascii_case("server_port")
                    && let Ok(port) = v.trim().parse::<u16>()
                {
                    return Some(port);
                }
            }
        }
    }
    None
}

/// Builds a 12-byte RTP header + big-endian signed 16-bit stereo L16 audio payload (payload type 96).
pub fn build_rtp_l16_packet(seq: u16, timestamp: u32, ssrc: u32, stereo_i16: &[i16]) -> Vec<u8> {
    let mut pkt = Vec::with_capacity(12 + stereo_i16.len() * 2);
    pkt.push(0x80); // V=2, P=0, X=0, CC=0
    pkt.push(0x60); // M=0, PT=96 (dynamic L16)
    pkt.extend_from_slice(&seq.to_be_bytes());
    pkt.extend_from_slice(&timestamp.to_be_bytes());
    pkt.extend_from_slice(&ssrc.to_be_bytes());
    for &sample in stereo_i16 {
        pkt.extend_from_slice(&sample.to_be_bytes());
    }
    pkt
}

#[allow(clippy::too_many_arguments)]
fn stream_pcm_over_rtp(
    audio_bytes: Vec<u8>,
    ext_hint: &str,
    dest_addr: &str,
    ssrc: u32,
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    pos_ms: Arc<AtomicU64>,
    dur_ms: Arc<AtomicU64>,
) -> Result<()> {
    let mss = MediaSourceStream::new(Box::new(Cursor::new(audio_bytes)), Default::default());
    let mut hint = Hint::new();
    if !ext_hint.is_empty() {
        hint.with_extension(ext_hint);
    }
    let probed = symphonia::default::get_probe().format(
        &hint,
        mss,
        &FormatOptions::default(),
        &MetadataOptions::default(),
    )?;
    let mut format = probed.format;
    let track = format
        .default_track()
        .ok_or_else(|| anyhow!("no audio track found for AirPlay stream"))?;
    let track_id = track.id;
    let src_rate = track.codec_params.sample_rate.unwrap_or(RAOP_SAMPLE_RATE);
    let src_channels = track
        .codec_params
        .channels
        .map(|c| c.count())
        .unwrap_or(2)
        .max(1);
    if let (Some(n_frames), Some(sr)) =
        (track.codec_params.n_frames, track.codec_params.sample_rate)
    {
        dur_ms.store(n_frames * 1000 / u64::from(sr.max(1)), Ordering::Relaxed);
    }

    let mut decoder =
        symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default())?;
    let udp = UdpSocket::bind("0.0.0.0:0")?;
    udp.connect(dest_addr)?;

    let mut pcm_queue: Vec<i16> = Vec::with_capacity(RAOP_FRAMES_PER_PACKET * 4);
    let mut seq: u16 = 1;
    let mut rtp_ts: u32 = 0;
    let mut total_frames_sent: u64 = 0;
    let mut next_send = Instant::now();
    let packet_interval =
        Duration::from_secs_f64(RAOP_FRAMES_PER_PACKET as f64 / RAOP_SAMPLE_RATE as f64);

    while !stopped.load(Ordering::Relaxed) {
        while paused.load(Ordering::Relaxed) && !stopped.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(25));
            next_send = Instant::now();
        }
        if stopped.load(Ordering::Relaxed) {
            break;
        }

        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(_) => break,
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(_) => continue,
        };
        let spec = *decoded.spec();
        let mut sbuf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        sbuf.copy_interleaved_ref(decoded);
        let samples = sbuf.samples();
        let frame_count = samples.len() / src_channels;

        // Linear-interpolate to 44.1 kHz stereo i16 when source rate differs (e.g. 48 kHz Opus).
        let out_frames = if src_rate == RAOP_SAMPLE_RATE {
            frame_count
        } else {
            ((frame_count as f64 * f64::from(RAOP_SAMPLE_RATE)) / f64::from(src_rate.max(1)))
                .round() as usize
        };
        for i in 0..out_frames {
            let src_idx = if src_rate == RAOP_SAMPLE_RATE {
                i
            } else {
                ((i as f64 * f64::from(src_rate)) / f64::from(RAOP_SAMPLE_RATE))
                    .floor()
                    .min((frame_count.saturating_sub(1)) as f64) as usize
            };
            let base = src_idx * src_channels;
            let l = samples.get(base).copied().unwrap_or(0.0).clamp(-1.0, 1.0);
            let r = if src_channels >= 2 {
                samples.get(base + 1).copied().unwrap_or(l).clamp(-1.0, 1.0)
            } else {
                l
            };
            pcm_queue.push((l * 32767.0) as i16);
            pcm_queue.push((r * 32767.0) as i16);
        }

        let chunk_samples = RAOP_FRAMES_PER_PACKET * 2;
        while pcm_queue.len() >= chunk_samples && !stopped.load(Ordering::Relaxed) {
            let frame_slice: Vec<i16> = pcm_queue.drain(..chunk_samples).collect();
            let rtp = build_rtp_l16_packet(seq, rtp_ts, ssrc, &frame_slice);
            let now = Instant::now();
            if next_send > now {
                std::thread::sleep(next_send - now);
            }
            let _ = udp.send(&rtp);
            seq = seq.wrapping_add(1);
            rtp_ts = rtp_ts.wrapping_add(RAOP_FRAMES_PER_PACKET as u32);
            total_frames_sent += RAOP_FRAMES_PER_PACKET as u64;
            pos_ms.store(
                total_frames_sent * 1000 / u64::from(RAOP_SAMPLE_RATE),
                Ordering::Relaxed,
            );
            next_send += packet_interval;
        }
    }

    debug!("AirPlay RTP loop finished after {total_frames_sent} frames");
    Ok(())
}

struct RtspResponse {
    status: u16,
    headers: String,
}

async fn send_rtsp(
    tcp: &mut TcpStream,
    method: &str,
    uri: &str,
    cseq: &AtomicU32,
    dacp_id: &str,
    extra_headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> Result<RtspResponse> {
    let seq = cseq.fetch_add(1, Ordering::Relaxed);
    let mut req = format!(
        "{method} {uri} RTSP/1.0\r\n\
         CSeq: {seq}\r\n\
         User-Agent: GlassTube/0.3.0\r\n\
         DACP-ID: {dacp_id}\r\n\
         Active-Remote: 1986535575\r\n"
    );
    for (k, v) in extra_headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if let Some(b) = body {
        req.push_str(&format!("Content-Length: {}\r\n", b.len()));
    }
    req.push_str("\r\n");

    tcp.write_all(req.as_bytes()).await?;
    if let Some(b) = body {
        tcp.write_all(b).await?;
    }
    tcp.flush().await?;

    let mut resp_buf = vec![0u8; 4096];
    let n = tokio::time::timeout(Duration::from_secs(4), tcp.read(&mut resp_buf))
        .await
        .context("AirPlay RTSP response timeout")??;
    let text = String::from_utf8_lossy(&resp_buf[..n]).into_owned();
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(500);
    Ok(RtspResponse {
        status,
        headers: text,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_raop_transport_server_port_and_builds_rtp_l16_packet() {
        let hdrs = "RTSP/1.0 200 OK\r\nCSeq: 3\r\nTransport: RTP/AVP/UDP;unicast;mode=record;server_port=6000;control_port=6001;timing_port=6002\r\n\r\n";
        assert_eq!(parse_transport_server_port(hdrs), Some(6000));
        assert_eq!(linear_to_raop_db(0.0), -144.0);
        assert!((linear_to_raop_db(1.0) - 0.0).abs() < 0.01);
        assert!((linear_to_raop_db(0.5) - (-15.0)).abs() < 0.01);

        let pkt = build_rtp_l16_packet(42, 3520, 0x12345678, &[1000, -1000]);
        assert_eq!(pkt.len(), 12 + 4);
        assert_eq!(pkt[0], 0x80);
        assert_eq!(pkt[1], 0x60);
        assert_eq!(u16::from_be_bytes([pkt[2], pkt[3]]), 42);
        assert_eq!(u32::from_be_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]), 3520);
        assert_eq!(
            u32::from_be_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]),
            0x12345678
        );
    }
}
