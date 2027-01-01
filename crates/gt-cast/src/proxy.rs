use std::convert::Infallible;
use std::io;
use std::net::{IpAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::Result;
use bytes::Bytes;
use futures_util::{StreamExt, TryStreamExt};
use http::{HeaderValue, Method, Request, Response, StatusCode, header};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Empty, Full, StreamBody};
use hyper::body::{Frame, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use parking_lot::RwLock;
use rand::Rng;
use serde::{Deserialize, Serialize};
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, oneshot};
use tokio_util::io::ReaderStream;
use tracing::{debug, warn};

type ProxyBody = BoxBody<Bytes, io::Error>;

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

/// Runtime resource & timeout limits for [`CastMediaProxy`].
#[derive(Debug, Clone, Copy)]
pub struct ProxyConfig {
    /// Maximum concurrent in-flight HTTP media streams (excess requests receive `503`).
    pub max_concurrent_requests: usize,
    /// Maximum simultaneous open TCP connections accepted on the listener.
    pub max_open_connections: usize,
    /// Maximum time allowed for a client to send HTTP request headers (Slowloris defense).
    pub header_read_timeout: Duration,
    /// Maximum time to wait for upstream response headers on remote YouTube streams.
    pub upstream_timeout: Duration,
    /// Maximum idle time between chunks while streaming from an upstream origin.
    pub chunk_idle_timeout: Duration,
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            max_concurrent_requests: 16,
            max_open_connections: 32,
            header_read_timeout: Duration::from_secs(10),
            upstream_timeout: Duration::from_secs(15),
            chunk_idle_timeout: Duration::from_secs(30),
        }
    }
}

/// Live health & load telemetry snapshot for the LAN Cast HTTP proxy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyDiagnostics {
    pub port: u16,
    pub lan_host: String,
    pub active_connections: usize,
    pub total_requests: u64,
    pub rejected_over_limit: u64,
    pub upstream_errors: u64,
}

#[derive(Debug, Clone)]
struct ActiveProxyEntry {
    token: String,
    source: ProxyAudioSource,
}

struct ProxySharedState {
    current: RwLock<Option<ActiveProxyEntry>>,
    http: reqwest::Client,
    config: ProxyConfig,
    request_sem: Arc<Semaphore>,
    active_connections: AtomicUsize,
    total_requests: AtomicU64,
    rejected_over_limit: AtomicU64,
    upstream_errors: AtomicU64,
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

fn matching_user_agent(url: &str) -> &'static str {
    if url.contains("c=IOS_PRODUCER") {
        "com.google.ios.youtubeproducer/0.147.945 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)"
    } else if url.contains("c=ANDROID_VR") {
        "com.google.android.apps.youtube.vr.oculus/1.60.19 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip"
    } else if url.contains("c=ANDROID_MUSIC") {
        "com.google.android.apps.youtube.music/7.27.52 (Linux; U; Android 14; Pixel 8 Pro Build/AP2A.240805.005) gzip"
    } else if url.contains("c=TVHTML5_SIMPLY_EMBEDDED_PLAYER") {
        "Mozilla/5.0 (SMART-TV; Linux; Tizen 6.5) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 TV Safari/537.36"
    } else if url.contains("c=IOS") {
        "com.google.ios.youtube/21.26.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)"
    } else {
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/133.0.0.0 Safari/537.36"
    }
}

/// Mature `hyper` 1.x HTTP/1.1 LAN streaming proxy serving the active audio track to
/// Chromecast, DLNA/UPnP, and AirPlay receivers with RFC 9110 Range seeking, header/upstream
/// timeouts, bounded concurrency, and streaming backpressure.
pub struct CastMediaProxy {
    port: u16,
    lan_host: String,
    state: Arc<ProxySharedState>,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl CastMediaProxy {
    pub async fn start(http: reqwest::Client) -> Result<Self> {
        Self::start_with_config(http, ProxyConfig::default()).await
    }

    pub async fn start_with_config(http: reqwest::Client, config: ProxyConfig) -> Result<Self> {
        let listener = TcpListener::bind(("0.0.0.0", 0)).await?;
        let port = listener.local_addr()?.port();
        let lan_host = detect_lan_ipv4();

        let state = Arc::new(ProxySharedState {
            current: RwLock::new(None),
            http,
            config,
            request_sem: Arc::new(Semaphore::new(config.max_concurrent_requests.max(1))),
            active_connections: AtomicUsize::new(0),
            total_requests: AtomicU64::new(0),
            rejected_over_limit: AtomicU64::new(0),
            upstream_errors: AtomicU64::new(0),
        });
        let conn_sem = Arc::new(Semaphore::new(config.max_open_connections.max(2)));
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

        let state_bg = Arc::clone(&state);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    res = listener.accept() => {
                        let Ok((stream, _peer)) = res else { break };
                        let Ok(conn_permit) = Arc::clone(&conn_sem).try_acquire_owned() else {
                            state_bg.rejected_over_limit.fetch_add(1, Ordering::Relaxed);
                            drop(stream);
                            continue;
                        };
                        let _ = stream.set_nodelay(true);
                        let state_conn = Arc::clone(&state_bg);
                        state_conn.active_connections.fetch_add(1, Ordering::Relaxed);

                        tokio::spawn(async move {
                            let _permit = conn_permit;
                            let io = TokioIo::new(stream);
                            let state_svc = Arc::clone(&state_conn);
                            let service = service_fn(move |req: Request<Incoming>| {
                                let st = Arc::clone(&state_svc);
                                async move { Ok::<_, Infallible>(handle_request(req, st).await) }
                            });

                            let mut builder = http1::Builder::new();
                            builder
                                .timer(TokioTimer::new())
                                .header_read_timeout(state_conn.config.header_read_timeout)
                                .max_buf_size(16 * 1024)
                                .keep_alive(true);

                            if let Err(err) = builder.serve_connection(io, service).await {
                                debug!("cast media proxy connection closed: {err}");
                            }
                            state_conn.active_connections.fetch_sub(1, Ordering::Relaxed);
                        });
                    }
                }
            }
        });

        Ok(Self {
            port,
            lan_host,
            state,
            shutdown_tx: Some(shutdown_tx),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn diagnostics(&self) -> ProxyDiagnostics {
        ProxyDiagnostics {
            port: self.port,
            lan_host: self.lan_host.clone(),
            active_connections: self.state.active_connections.load(Ordering::Relaxed),
            total_requests: self.state.total_requests.load(Ordering::Relaxed),
            rejected_over_limit: self.state.rejected_over_limit.load(Ordering::Relaxed),
            upstream_errors: self.state.upstream_errors.load(Ordering::Relaxed),
        }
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
        *self.state.current.write() = Some(ActiveProxyEntry {
            token: token.clone(),
            source,
        });
        format!(
            "http://{}:{}/stream/{token}/track.{ext}",
            self.lan_host, self.port
        )
    }

    pub fn clear(&self) {
        *self.state.current.write() = None;
    }
}

impl Drop for CastMediaProxy {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

async fn handle_request(
    req: Request<Incoming>,
    state: Arc<ProxySharedState>,
) -> Response<ProxyBody> {
    state.total_requests.fetch_add(1, Ordering::Relaxed);

    let method = req.method().clone();
    if method == Method::OPTIONS {
        return Response::builder()
            .status(StatusCode::NO_CONTENT)
            .header(header::ALLOW, "GET, HEAD, OPTIONS")
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .header(header::ACCESS_CONTROL_ALLOW_METHODS, "GET, HEAD, OPTIONS")
            .header(header::ACCESS_CONTROL_ALLOW_HEADERS, "Range")
            .header(
                header::ACCESS_CONTROL_EXPOSE_HEADERS,
                "Content-Length, Content-Range, Accept-Ranges",
            )
            .body(empty_body())
            .unwrap();
    }

    if method != Method::GET && method != Method::HEAD {
        return Response::builder()
            .status(StatusCode::METHOD_NOT_ALLOWED)
            .header(header::ALLOW, "GET, HEAD, OPTIONS")
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(full_body("Method Not Allowed"))
            .unwrap();
    }

    // Enforce bounded concurrent media streams; return 503 cleanly under overload.
    let Ok(req_permit) = Arc::clone(&state.request_sem).try_acquire_owned() else {
        state.rejected_over_limit.fetch_add(1, Ordering::Relaxed);
        return Response::builder()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .header(header::RETRY_AFTER, "1")
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(full_body("Too many concurrent cast streams"))
            .unwrap();
    };

    let path = req.uri().path();
    let Some(rest) = path.strip_prefix("/stream/") else {
        return text_response(StatusCode::NOT_FOUND, "Unknown cast proxy route");
    };
    let Some((req_token, _file_part)) = rest.split_once('/') else {
        return text_response(StatusCode::NOT_FOUND, "Malformed stream path");
    };

    let entry = state.current.read().clone();
    let Some(entry) = entry else {
        return text_response(StatusCode::NOT_FOUND, "No active cast media");
    };

    if !constant_time_eq(req_token, &entry.token) {
        return text_response(StatusCode::FORBIDDEN, "Invalid stream token");
    }

    let range_hdr = req
        .headers()
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let is_head = method == Method::HEAD;

    match entry.source {
        ProxyAudioSource::LocalFile { path, content_type } => {
            serve_local_file(
                &path,
                &content_type,
                range_hdr.as_deref(),
                is_head,
                req_permit,
            )
            .await
        }
        ProxyAudioSource::RemoteUrl {
            url,
            content_type,
            content_length,
        } => {
            serve_remote_url(
                &state,
                &url,
                &content_type,
                content_length,
                range_hdr.as_deref(),
                is_head,
                req_permit,
            )
            .await
        }
    }
}

async fn serve_local_file(
    path: &PathBuf,
    content_type: &str,
    range_hdr: Option<&str>,
    is_head: bool,
    req_permit: tokio::sync::OwnedSemaphorePermit,
) -> Response<ProxyBody> {
    let mut file = match File::open(path).await {
        Ok(f) => f,
        Err(err) => {
            warn!("cast proxy failed opening {}: {err}", path.display());
            return text_response(StatusCode::NOT_FOUND, "Local audio file missing");
        }
    };
    let Ok(meta) = file.metadata().await else {
        return text_response(StatusCode::INTERNAL_SERVER_ERROR, "Metadata read failed");
    };
    let total = meta.len();

    let (start, end, partial) = match parse_byte_range(range_hdr, total) {
        ByteRangeOutcome::Full => {
            if total == 0 {
                return build_media_headers(
                    Response::builder().status(StatusCode::OK),
                    content_type,
                    Some(0),
                    None,
                )
                .body(empty_body())
                .unwrap();
            }
            (0, total - 1, false)
        }
        ByteRangeOutcome::Satisfiable { start, end } => (start, end, true),
        ByteRangeOutcome::Unsatisfiable => {
            return Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{total}"))
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
                .body(full_body("Range Not Satisfiable"))
                .unwrap();
        }
    };

    let len = end.saturating_sub(start).saturating_add(1);
    let status = if partial {
        StatusCode::PARTIAL_CONTENT
    } else {
        StatusCode::OK
    };
    let content_range = partial.then(|| format!("bytes {start}-{end}/{total}"));

    if is_head {
        drop(req_permit);
        return build_media_headers(
            Response::builder().status(status),
            content_type,
            Some(len),
            content_range.as_deref(),
        )
        .body(empty_body())
        .unwrap();
    }

    if let Err(err) = file.seek(io::SeekFrom::Start(start)).await {
        warn!("cast proxy seek failed on {}: {err}", path.display());
        return text_response(StatusCode::INTERNAL_SERVER_ERROR, "Seek failed");
    }

    let limited = file.take(len);
    let reader_stream = ReaderStream::with_capacity(limited, 64 * 1024);
    // Hold `req_permit` inside the stream until the body completes or is dropped!
    let guarded = PermitGuardedStream {
        inner: reader_stream,
        _permit: req_permit,
    };
    let body = BodyExt::boxed(StreamBody::new(guarded.map_ok(Frame::data)));

    build_media_headers(
        Response::builder().status(status),
        content_type,
        Some(len),
        content_range.as_deref(),
    )
    .body(body)
    .unwrap()
}

async fn serve_remote_url(
    state: &Arc<ProxySharedState>,
    url: &str,
    content_type: &str,
    known_len: Option<u64>,
    range_hdr: Option<&str>,
    is_head: bool,
    req_permit: tokio::sync::OwnedSemaphorePermit,
) -> Response<ProxyBody> {
    // Validate incoming Range syntax upfront when total length is known so out-of-bounds seeks
    // get an instant RFC 9110 416 without wasting an upstream roundtrip.
    let parsed_range = if let Some(total) = known_len {
        match parse_byte_range(range_hdr, total) {
            ByteRangeOutcome::Unsatisfiable => {
                return Response::builder()
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{total}"))
                    .header(header::ACCEPT_RANGES, "bytes")
                    .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
                    .body(full_body("Range Not Satisfiable"))
                    .unwrap();
            }
            other => Some(other),
        }
    } else {
        None
    };

    let ua = matching_user_agent(url);
    let is_googlevideo = url.contains("googlevideo.com");

    let req = if is_googlevideo {
        if let Some(ByteRangeOutcome::Satisfiable { start, end }) = parsed_range {
            let sep = if url.contains('?') { '&' } else { '?' };
            let ranged_url = format!("{url}{sep}range={start}-{end}");
            state.http.get(&ranged_url).header(header::USER_AGENT, ua)
        } else if is_head && range_hdr.is_none() {
            let sep = if url.contains('?') { '&' } else { '?' };
            let ranged_url = format!("{url}{sep}range=0-0");
            state.http.get(&ranged_url).header(header::USER_AGENT, ua)
        } else {
            let mut r = state.http.get(url).header(header::USER_AGENT, ua);
            if let Some(rh) = range_hdr {
                r = r.header(header::RANGE, rh);
            }
            r
        }
    } else {
        let mut r = state.http.get(url).header(header::USER_AGENT, ua);
        if let Some(rh) = range_hdr {
            r = r.header(header::RANGE, rh);
        } else if is_head {
            r = r.header(header::RANGE, "bytes=0-0");
        }
        r
    };

    let send_res = tokio::time::timeout(state.config.upstream_timeout, req.send()).await;
    let resp = match send_res {
        Ok(Ok(r)) => r,
        Ok(Err(err)) => {
            state.upstream_errors.fetch_add(1, Ordering::Relaxed);
            warn!("cast proxy upstream fetch failed: {err}");
            return text_response(StatusCode::BAD_GATEWAY, "Upstream audio stream unavailable");
        }
        Err(_) => {
            state.upstream_errors.fetch_add(1, Ordering::Relaxed);
            warn!("cast proxy upstream fetch timed out");
            return text_response(
                StatusCode::GATEWAY_TIMEOUT,
                "Upstream audio stream timed out",
            );
        }
    };

    let up_status = resp.status();
    if up_status.as_u16() == 416 {
        let cr = resp
            .headers()
            .get(header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
            .or_else(|| known_len.map(|t| format!("bytes */{t}")))
            .unwrap_or_else(|| "bytes */*".to_string());
        return Response::builder()
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(header::CONTENT_RANGE, cr)
            .header(header::ACCEPT_RANGES, "bytes")
            .body(full_body("Range Not Satisfiable"))
            .unwrap();
    }

    if !up_status.is_success() && up_status.as_u16() != 206 {
        state.upstream_errors.fetch_add(1, Ordering::Relaxed);
        return text_response(StatusCode::BAD_GATEWAY, "Upstream stream rejected");
    }

    let synthetic_partial = matches!(parsed_range, Some(ByteRangeOutcome::Satisfiable { .. }));
    let status = if is_head && range_hdr.is_none() {
        StatusCode::OK
    } else if up_status.as_u16() == 206 || (is_googlevideo && synthetic_partial) {
        StatusCode::PARTIAL_CONTENT
    } else {
        StatusCode::OK
    };

    let ct = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.is_empty())
        .unwrap_or(content_type)
        .to_string();

    let cr = resp
        .headers()
        .get(header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .or_else(|| {
            if let (Some(ByteRangeOutcome::Satisfiable { start, end }), Some(total)) =
                (parsed_range, known_len)
            {
                Some(format!("bytes {start}-{end}/{total}"))
            } else {
                None
            }
        });

    let cl = if is_head && range_hdr.is_none() {
        cr.as_deref()
            .and_then(|s| s.rsplit('/').next())
            .and_then(|s| s.parse::<u64>().ok())
            .or(known_len)
    } else if let Some(ByteRangeOutcome::Satisfiable { start, end }) = parsed_range {
        resp.content_length()
            .or_else(|| Some(end.saturating_sub(start).saturating_add(1)))
    } else {
        resp.content_length().or(known_len)
    };

    if is_head {
        drop(req_permit);
        return build_media_headers(Response::builder().status(status), &ct, cl, None)
            .body(empty_body())
            .unwrap();
    }

    let chunk_timeout = state.config.chunk_idle_timeout;
    let raw_stream = resp.bytes_stream();
    let timed_stream = futures_util::stream::unfold(
        (raw_stream, chunk_timeout, req_permit),
        |(mut s, timeout, permit)| async move {
            match tokio::time::timeout(timeout, s.next()).await {
                Ok(Some(Ok(chunk))) => Some((Ok(Frame::data(chunk)), (s, timeout, permit))),
                Ok(Some(Err(err))) => Some((Err(io::Error::other(err)), (s, timeout, permit))),
                Ok(None) => None,
                Err(_) => Some((
                    Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "upstream chunk idle timeout",
                    )),
                    (s, timeout, permit),
                )),
            }
        },
    );

    let body = BodyExt::boxed(StreamBody::new(timed_stream));
    build_media_headers(Response::builder().status(status), &ct, cl, cr.as_deref())
        .body(body)
        .unwrap()
}

/// Stream wrapper holding a `Semaphore` permit until the response stream completes or drops.
struct PermitGuardedStream<S> {
    inner: S,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

impl<S> futures_util::Stream for PermitGuardedStream<S>
where
    S: futures_util::Stream + Unpin,
{
    type Item = S::Item;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        std::pin::Pin::new(&mut self.inner).poll_next(cx)
    }
}

fn build_media_headers(
    mut builder: http::response::Builder,
    content_type: &str,
    content_length: Option<u64>,
    content_range: Option<&str>,
) -> http::response::Builder {
    let ct_val = HeaderValue::from_str(content_type)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
    builder = builder
        .header(header::CONTENT_TYPE, ct_val)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            "Content-Length, Content-Range, Accept-Ranges",
        )
        .header("transferMode.dlna.org", "Streaming");
    if let Some(len) = content_length {
        builder = builder.header(header::CONTENT_LENGTH, len.to_string());
    }
    if let Some(cr) = content_range
        && let Ok(hv) = HeaderValue::from_str(cr)
    {
        builder = builder.header(header::CONTENT_RANGE, hv);
    }
    builder
}

fn empty_body() -> ProxyBody {
    Empty::<Bytes>::new()
        .map_err(|never| match never {})
        .boxed()
}

fn full_body(msg: &'static str) -> ProxyBody {
    Full::new(Bytes::from_static(msg.as_bytes()))
        .map_err(|never| match never {})
        .boxed()
}

fn text_response(status: StatusCode, msg: &'static str) -> Response<ProxyBody> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .body(full_body(msg))
        .unwrap()
}

/// Outcome of RFC 9110 `Range: bytes=...` parsing against a known `total` byte length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByteRangeOutcome {
    /// No valid `Range` header present -> serve full `200 OK`.
    Full,
    /// Valid single byte-range (`start..=end` inclusive) -> serve `206 Partial Content`.
    Satisfiable { start: u64, end: u64 },
    /// Out-of-bounds or malformed range -> serve `416 Range Not Satisfiable`.
    Unsatisfiable,
}

/// Strictly parses RFC 9110 `Range: bytes=...` headers (`start-end`, `start-`, and `-suffix`).
pub fn parse_byte_range(header_val: Option<&str>, total: u64) -> ByteRangeOutcome {
    let Some(raw_hdr) = header_val else {
        return ByteRangeOutcome::Full;
    };
    let trimmed = raw_hdr.trim();
    let Some(spec) = trimmed
        .strip_prefix("bytes=")
        .or_else(|| trimmed.strip_prefix("BYTES="))
    else {
        // Non-bytes range units are ignored per RFC 9110 §14.2 -> serve full 200 OK.
        return ByteRangeOutcome::Full;
    };

    if total == 0 {
        return ByteRangeOutcome::Unsatisfiable;
    }

    let first = spec.split(',').next().unwrap_or("").trim();
    let Some((start_str, end_str)) = first.split_once('-') else {
        return ByteRangeOutcome::Unsatisfiable;
    };
    let s = start_str.trim();
    let e = end_str.trim();

    if s.is_empty() {
        // Suffix byte-range: `bytes=-N` (last N bytes)
        let Ok(suffix) = e.parse::<u64>() else {
            return ByteRangeOutcome::Unsatisfiable;
        };
        if suffix == 0 {
            return ByteRangeOutcome::Unsatisfiable;
        }
        let start = total.saturating_sub(suffix);
        return ByteRangeOutcome::Satisfiable {
            start,
            end: total - 1,
        };
    }

    let Ok(start) = s.parse::<u64>() else {
        return ByteRangeOutcome::Unsatisfiable;
    };
    if start >= total {
        return ByteRangeOutcome::Unsatisfiable;
    }

    if e.is_empty() {
        // Open-ended range: `bytes=start-`
        return ByteRangeOutcome::Satisfiable {
            start,
            end: total - 1,
        };
    }

    let Ok(raw_end) = e.parse::<u64>() else {
        return ByteRangeOutcome::Unsatisfiable;
    };
    if raw_end < start {
        return ByteRangeOutcome::Unsatisfiable;
    }

    ByteRangeOutcome::Satisfiable {
        start,
        end: raw_end.min(total - 1),
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    use super::*;

    #[test]
    fn rfc9110_byte_range_parsing_covers_all_forms_and_416() {
        assert_eq!(parse_byte_range(None, 200), ByteRangeOutcome::Full);
        assert_eq!(
            parse_byte_range(Some("bytes=10-29"), 200),
            ByteRangeOutcome::Satisfiable { start: 10, end: 29 }
        );
        assert_eq!(
            parse_byte_range(Some("bytes=180-"), 200),
            ByteRangeOutcome::Satisfiable {
                start: 180,
                end: 199
            }
        );
        assert_eq!(
            parse_byte_range(Some("bytes=-10"), 200),
            ByteRangeOutcome::Satisfiable {
                start: 190,
                end: 199
            }
        );
        assert_eq!(
            parse_byte_range(Some("bytes=150-9999"), 200),
            ByteRangeOutcome::Satisfiable {
                start: 150,
                end: 199
            }
        );
        assert_eq!(
            parse_byte_range(Some("bytes=200-250"), 200),
            ByteRangeOutcome::Unsatisfiable
        );
        assert_eq!(
            parse_byte_range(Some("bytes=50-10"), 200),
            ByteRangeOutcome::Unsatisfiable
        );
        assert_eq!(
            parse_byte_range(Some("bytes=-0"), 200),
            ByteRangeOutcome::Unsatisfiable
        );
        assert_eq!(
            parse_byte_range(Some("bytes=0-10"), 0),
            ByteRangeOutcome::Unsatisfiable
        );
    }

    #[tokio::test]
    async fn proxy_serves_local_audio_with_http_range_206_416_head_and_token_guard() {
        let tmp = std::env::temp_dir().join(format!(
            "gt-cast-proxy-{}-{}.bin",
            std::process::id(),
            rand::random::<u32>()
        ));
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
        let local_url = format!(
            "http://127.0.0.1:{}{}",
            proxy.port(),
            &url[url.find("/stream/").unwrap()..]
        );

        // 1. Wrong token rejected (403)
        let bad = http
            .get(format!(
                "http://127.0.0.1:{}/stream/wrongtoken/track.flac",
                proxy.port()
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(bad.status(), 403);

        // 2. Unsupported method rejected (405)
        let post_resp = http.post(&local_url).send().await.unwrap();
        assert_eq!(post_resp.status(), 405);

        // 3. Exact byte range (206 Partial Content)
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

        // 4. Suffix byte range (`bytes=-15`)
        let suffix_resp = http
            .get(&local_url)
            .header("Range", "bytes=-15")
            .send()
            .await
            .unwrap();
        assert_eq!(suffix_resp.status(), 206);
        assert_eq!(
            suffix_resp
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok()),
            Some("bytes 185-199/200")
        );
        assert_eq!(suffix_resp.bytes().await.unwrap().as_ref(), &payload[185..]);

        // 5. Out-of-bounds range -> 416 Range Not Satisfiable
        let oob = http
            .get(&local_url)
            .header("Range", "bytes=500-600")
            .send()
            .await
            .unwrap();
        assert_eq!(oob.status(), 416);
        assert_eq!(
            oob.headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok()),
            Some("bytes */200")
        );

        // 6. HEAD returns Content-Length with empty body
        let head_resp = http.head(&local_url).send().await.unwrap();
        assert_eq!(head_resp.status(), 200);
        assert_eq!(
            head_resp
                .headers()
                .get("content-length")
                .and_then(|v| v.to_str().ok()),
            Some("200")
        );
        assert!(head_resp.bytes().await.unwrap().is_empty());

        let diag = proxy.diagnostics();
        assert!(diag.total_requests >= 6);

        let _ = std::fs::remove_file(&tmp);
    }

    #[tokio::test]
    async fn proxy_enforces_timeouts_and_concurrency_limits() {
        // Spin up a mock upstream server that deliberately stalls forever so we test:
        // (a) 503 overload when max_concurrent_requests = 1 is saturated
        // (b) 504 Gateway Timeout when upstream never sends headers
        let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = upstream.local_addr().unwrap();
        let up_task = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = upstream.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 512];
                    let _ = sock.read(&mut buf).await;
                    // Hold open longer than upstream_timeout
                    tokio::time::sleep(Duration::from_secs(5)).await;
                });
            }
        });

        let cfg = ProxyConfig {
            max_concurrent_requests: 1,
            max_open_connections: 8,
            header_read_timeout: Duration::from_millis(250),
            upstream_timeout: Duration::from_millis(350),
            chunk_idle_timeout: Duration::from_millis(350),
        };
        let http = reqwest::Client::new();
        let proxy = CastMediaProxy::start_with_config(http.clone(), cfg)
            .await
            .expect("start limited proxy");
        let url = proxy.set_source(
            ProxyAudioSource::RemoteUrl {
                url: format!("http://{up_addr}/stalled.m4a"),
                content_type: "audio/mp4".into(),
                content_length: Some(1024),
            },
            "m4a",
        );
        let local_url = format!(
            "http://127.0.0.1:{}{}",
            proxy.port(),
            &url[url.find("/stream/").unwrap()..]
        );

        // Fire 2 simultaneous requests against max_concurrent_requests = 1:
        // One must get 503 Service Unavailable immediately, the other must hit 504 Gateway Timeout!
        let c1 = http.clone();
        let u1 = local_url.clone();
        let h1 = tokio::spawn(async move { c1.get(&u1).send().await.unwrap().status().as_u16() });
        tokio::time::sleep(Duration::from_millis(40)).await;
        let s2 = http.get(&local_url).send().await.unwrap().status().as_u16();
        let s1 = h1.await.unwrap();

        assert!(
            (s1 == 504 && s2 == 503) || (s1 == 503 && s2 == 504),
            "expected one 504 timeout and one 503 overload, got s1={s1}, s2={s2}"
        );
        let diag = proxy.diagnostics();
        assert!(diag.rejected_over_limit >= 1);
        assert!(diag.upstream_errors >= 1);

        // Verify Slowloris header timeout: open TCP, send incomplete HTTP headers, assert server closes!
        let mut slow = TcpStream::connect(("127.0.0.1", proxy.port()))
            .await
            .unwrap();
        slow.write_all(b"GET /stream/partial HTTP/1.1\r\nHost: localhost\r\n")
            .await
            .unwrap();
        let mut probe = [0u8; 64];
        let closed = tokio::time::timeout(Duration::from_secs(2), slow.read(&mut probe))
            .await
            .expect("header_read_timeout should terminate Slowloris connection");
        assert!(
            matches!(closed, Ok(0) | Err(_)),
            "expected closed connection after header timeout, got {closed:?}"
        );

        up_task.abort();
    }
}
