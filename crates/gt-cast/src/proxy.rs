use std::net::{IpAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use parking_lot::RwLock;
use rand::Rng;
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tracing::{debug, warn};

/// Source backed by the local LAN HTTP audio stream proxy so speakers/TVs can fetch
/// signed YouTube Music streams or local lossless FLAC/MP3 files with full Range seeking.
#[derive(Debug, Clone)]
pub enum ProxyAudioSource {
    RemoteUrl {
        url: String,
        content_type: String,
        content_length: Option<u64>,
    },
    LocalFile {
        path: PathBuf,
        content_type: String,
    },
}

#[derive(Debug, Clone)]
struct ActiveProxyEntry {
    token: String,
    source: ProxyAudioSource,
}

/// Detects the machine's primary non-loopback LAN IPv4 address for speaker/TV URLs.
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

fn random_token() -> String {
    let mut rng = rand::rngs::OsRng;
    let a: u64 = rng.r#gen();
    let b: u64 = rng.r#gen();
    format!("{a:016x}{b:016x}")
}

/// Local LAN HTTP/1.1 streaming proxy serving the active audio track to Cast/DLNA receivers.
pub struct CastMediaProxy {
    port: u16,
    lan_host: String,
    current: Arc<RwLock<Option<ActiveProxyEntry>>>,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl CastMediaProxy {
    pub async fn start(http: reqwest::Client) -> Result<Self> {
        let listener = TcpListener::bind(("0.0.0.0", 0)).await?;
        let port = listener.local_addr()?.port();
        let lan_host = detect_lan_ipv4();
        let current: Arc<RwLock<Option<ActiveProxyEntry>>> = Arc::new(RwLock::new(None));
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

        let cur_bg = Arc::clone(&current);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    res = listener.accept() => {
                        let Ok((stream, _peer)) = res else { break };
                        let cur_c = Arc::clone(&cur_bg);
                        let http_c = http.clone();
                        tokio::spawn(async move {
                            if let Err(err) = handle_proxy_conn(stream, cur_c, http_c).await {
                                debug!("cast media proxy connection ended: {err}");
                            }
                        });
                    }
                }
            }
        });

        Ok(Self {
            port,
            lan_host,
            current,
            shutdown_tx: Some(shutdown_tx),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Registers a new stream/file with a fresh random capability token and returns its LAN HTTP URL.
    pub fn set_source(&self, source: ProxyAudioSource, ext_hint: &str) -> String {
        let token = random_token();
        let clean_ext = ext_hint
            .trim_start_matches('.')
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(8)
            .collect::<String>();
        let ext = if clean_ext.is_empty() {
            "m4a".to_string()
        } else {
            clean_ext
        };
        *self.current.write() = Some(ActiveProxyEntry {
            token: token.clone(),
            source,
        });
        format!(
            "http://{}:{}/stream/{token}/track.{ext}",
            self.lan_host, self.port
        )
    }

    pub fn clear(&self) {
        *self.current.write() = None;
    }
}

impl Drop for CastMediaProxy {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

async fn handle_proxy_conn(
    mut stream: TcpStream,
    current: Arc<RwLock<Option<ActiveProxyEntry>>>,
    http: reqwest::Client,
) -> Result<()> {
    let mut buf = vec![0u8; 4096];
    let n = stream.read(&mut buf).await?;
    if n == 0 {
        return Ok(());
    }
    let req_head = String::from_utf8_lossy(&buf[..n]);
    let first = req_head.lines().next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let target = parts.next().unwrap_or("/");
    let path = target.split('?').next().unwrap_or("/");

    if method == "OPTIONS" {
        let resp = "HTTP/1.1 204 No Content\r\n\
                    Access-Control-Allow-Origin: *\r\n\
                    Access-Control-Allow-Methods: GET, HEAD, OPTIONS\r\n\
                    Access-Control-Allow-Headers: Range\r\n\
                    Connection: close\r\n\r\n";
        stream.write_all(resp.as_bytes()).await?;
        return Ok(());
    }

    let entry = current.read().clone();
    let Some(entry) = entry else {
        write_simple(&mut stream, "404 Not Found", "No active cast media").await?;
        return Ok(());
    };

    let expected_prefix = format!("/stream/{}/", entry.token);
    if !path.starts_with(&expected_prefix) {
        write_simple(&mut stream, "403 Forbidden", "Invalid stream token").await?;
        return Ok(());
    }

    let range_hdr = req_head.lines().find_map(|line| {
        let lower = line.to_ascii_lowercase();
        lower
            .starts_with("range:")
            .then(|| line[6..].trim().to_string())
    });
    let is_head = method.eq_ignore_ascii_case("HEAD");

    match entry.source {
        ProxyAudioSource::LocalFile { path, content_type } => {
            serve_local_file(
                &mut stream,
                &path,
                &content_type,
                range_hdr.as_deref(),
                is_head,
            )
            .await?;
        }
        ProxyAudioSource::RemoteUrl {
            url,
            content_type,
            content_length,
        } => {
            serve_remote_url(
                &mut stream,
                &http,
                &url,
                &content_type,
                content_length,
                range_hdr.as_deref(),
                is_head,
            )
            .await?;
        }
    }
    Ok(())
}

async fn serve_local_file(
    stream: &mut TcpStream,
    path: &PathBuf,
    content_type: &str,
    range_hdr: Option<&str>,
    is_head: bool,
) -> Result<()> {
    let mut file = match File::open(path).await {
        Ok(f) => f,
        Err(err) => {
            warn!("cast proxy failed opening {}: {err}", path.display());
            write_simple(stream, "404 Not Found", "Local audio file missing").await?;
            return Ok(());
        }
    };
    let total = file.metadata().await?.len();
    let (start, end, partial) = parse_byte_range(range_hdr, total);
    let len = end.saturating_sub(start).saturating_add(1);

    let status = if partial {
        "206 Partial Content"
    } else {
        "200 OK"
    };
    let range_line = if partial {
        format!("Content-Range: bytes {start}-{end}/{total}\r\n")
    } else {
        String::new()
    };
    let hdr = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {len}\r\n\
         Accept-Ranges: bytes\r\n\
         {range_line}\
         Access-Control-Allow-Origin: *\r\n\
         transferMode.dlna.org: Streaming\r\n\
         Connection: close\r\n\r\n"
    );
    stream.write_all(hdr.as_bytes()).await?;
    if is_head {
        stream.flush().await?;
        return Ok(());
    }

    file.seek(std::io::SeekFrom::Start(start)).await?;
    let mut remaining = len;
    let mut chunk = vec![0u8; 64 * 1024];
    while remaining > 0 {
        let to_read = (remaining as usize).min(chunk.len());
        let n = file.read(&mut chunk[..to_read]).await?;
        if n == 0 {
            break;
        }
        stream.write_all(&chunk[..n]).await?;
        remaining = remaining.saturating_sub(n as u64);
    }
    stream.flush().await?;
    Ok(())
}

async fn serve_remote_url(
    stream: &mut TcpStream,
    http: &reqwest::Client,
    url: &str,
    content_type: &str,
    known_len: Option<u64>,
    range_hdr: Option<&str>,
    is_head: bool,
) -> Result<()> {
    let mut req = http.get(url).header(
        "User-Agent",
        "com.google.android.apps.youtube.vr.oculus/1.56.21 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip",
    );
    if let Some(r) = range_hdr {
        req = req.header("Range", r);
    } else if is_head {
        req = req.header("Range", "bytes=0-0");
    }

    let mut resp = match req.send().await {
        Ok(r) => r,
        Err(err) => {
            warn!("cast proxy upstream fetch failed: {err}");
            write_simple(
                stream,
                "502 Bad Gateway",
                "Upstream audio stream unavailable",
            )
            .await?;
            return Ok(());
        }
    };

    let up_status = resp.status();
    let status_line = if is_head && range_hdr.is_none() {
        "200 OK"
    } else if up_status.as_u16() == 206 {
        "206 Partial Content"
    } else if up_status.is_success() {
        "200 OK"
    } else {
        write_simple(stream, "502 Bad Gateway", "Upstream stream rejected").await?;
        return Ok(());
    };

    let ct = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.is_empty())
        .unwrap_or(content_type)
        .to_string();
    let cr = resp
        .headers()
        .get("content-range")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let cl = if is_head && range_hdr.is_none() {
        cr.as_deref()
            .and_then(|s| s.rsplit('/').next())
            .and_then(|s| s.parse::<u64>().ok())
            .or(known_len)
    } else {
        resp.content_length().or(known_len)
    };

    let mut hdr = format!(
        "HTTP/1.1 {status_line}\r\n\
         Content-Type: {ct}\r\n\
         Accept-Ranges: bytes\r\n\
         Access-Control-Allow-Origin: *\r\n\
         transferMode.dlna.org: Streaming\r\n"
    );
    if let Some(len) = cl {
        hdr.push_str(&format!("Content-Length: {len}\r\n"));
    }
    if !is_head && let Some(range_val) = cr {
        hdr.push_str(&format!("Content-Range: {range_val}\r\n"));
    }
    hdr.push_str("Connection: close\r\n\r\n");

    stream.write_all(hdr.as_bytes()).await?;
    if is_head {
        stream.flush().await?;
        return Ok(());
    }

    while let Some(chunk) = resp.chunk().await? {
        if stream.write_all(&chunk).await.is_err() {
            break;
        }
    }
    let _ = stream.flush().await;
    Ok(())
}

fn parse_byte_range(header: Option<&str>, total: u64) -> (u64, u64, bool) {
    if total == 0 {
        return (0, 0, false);
    }
    let Some(raw) = header.and_then(|h| h.strip_prefix("bytes=")) else {
        return (0, total - 1, false);
    };
    let first = raw.split(',').next().unwrap_or("").trim();
    let Some((s, e)) = first.split_once('-') else {
        return (0, total - 1, false);
    };
    let start = s.trim().parse::<u64>().unwrap_or(0).min(total - 1);
    let end = if e.trim().is_empty() {
        total - 1
    } else {
        e.trim().parse::<u64>().unwrap_or(total - 1).min(total - 1)
    };
    (start, end.max(start), true)
}

async fn write_simple(stream: &mut TcpStream, status: &str, body: &str) -> Result<()> {
    let resp = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.flush().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn proxy_serves_local_audio_with_http_range_206_and_token_guard() {
        let tmp = std::env::temp_dir().join(format!("gt-cast-proxy-{}.bin", std::process::id()));
        let payload: Vec<u8> = (0u8..=199).collect();
        std::fs::write(&tmp, &payload).expect("write temp audio");

        let http = reqwest::Client::new();
        let proxy = CastMediaProxy::start(http.clone())
            .await
            .expect("start proxy");
        let url = proxy.set_source(
            ProxyAudioSource::LocalFile {
                path: tmp.clone(),
                content_type: "audio/flac".into(),
            },
            "flac",
        );
        // Connect over loopback on the bound port for reliable CI testing.
        let local_url = format!(
            "http://127.0.0.1:{}{}",
            proxy.port(),
            &url[url.find("/stream/").unwrap()..]
        );

        // Wrong token must be rejected (403)
        let bad = http
            .get(format!(
                "http://127.0.0.1:{}/stream/wrongtoken/track.flac",
                proxy.port()
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(bad.status(), 403);

        // Range request must return 206 Partial Content with exact bytes
        let range_resp = http
            .get(&local_url)
            .header("Range", "bytes=10-29")
            .send()
            .await
            .unwrap();
        assert_eq!(range_resp.status(), 206);
        assert_eq!(
            range_resp
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok()),
            Some("bytes 10-29/200")
        );
        let bytes = range_resp.bytes().await.unwrap();
        assert_eq!(bytes.as_ref(), &payload[10..=29]);

        let _ = std::fs::remove_file(&tmp);
    }
}
