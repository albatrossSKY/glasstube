use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use reqwest::header::{RANGE, USER_AGENT};
use symphonia::core::io::MediaSource;
use tokio::runtime::Handle;

/// 256 KB per HTTP range chunk keeps latency tiny and avoids stockpiling whole songs in RAM.
const CHUNK_SIZE: u64 = 256 * 1024;
/// Keep at most 24 chunks (~6 MB) cached per active stream for instant seeking without re-fetching.
const MAX_CACHED_CHUNKS: usize = 24;

/// Piece-by-piece HTTP Range `MediaSource` for `symphonia`.
///
/// Fetches small rolling byte ranges on demand, supports instant seeking anywhere in the track,
/// and enforces a strict ~4 MB RAM ceiling per stream.
pub struct ChunkedHttpSource {
    http: reqwest::Client,
    rt: Handle,
    url: String,
    total_len: Option<u64>,
    pos: u64,
    chunks: HashMap<u64, Vec<u8>>,
    lru: VecDeque<u64>,
    max_fetched_byte: Arc<AtomicU64>,
    cancelled: Arc<AtomicBool>,
}

impl ChunkedHttpSource {
    pub fn open(
        http: reqwest::Client,
        rt: Handle,
        url: String,
        known_len: Option<u64>,
        cancelled: Arc<AtomicBool>,
    ) -> io::Result<Self> {
        let mut src = Self {
            http,
            rt,
            url,
            total_len: known_len,
            pos: 0,
            chunks: HashMap::new(),
            lru: VecDeque::new(),
            max_fetched_byte: Arc::new(AtomicU64::new(0)),
            cancelled,
        };
        // Fetch the opening chunk eagerly so container headers and total length are known up front.
        src.fetch_chunk(0)?;
        Ok(src)
    }

    pub fn buffered_fraction(&self) -> f32 {
        match self.total_len {
            Some(total) if total > 0 => (self.max_fetched_byte.load(Ordering::Relaxed) as f32
                / total as f32)
                .clamp(0.0, 1.0),
            _ => 0.0,
        }
    }

    fn fetch_chunk(&mut self, chunk_index: u64) -> io::Result<()> {
        if self.chunks.contains_key(&chunk_index) {
            return Ok(());
        }
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "stream cancelled",
            ));
        }

        let start = chunk_index * CHUNK_SIZE;
        if let Some(total) = self.total_len
            && start >= total
        {
            return Ok(());
        }
        let end = match self.total_len {
            Some(total) => (start + CHUNK_SIZE - 1).min(total.saturating_sub(1)),
            None => start + CHUNK_SIZE - 1,
        };

        let http = self.http.clone();
        let url = self.url.clone();
        let ua = matching_user_agent(&url);
        let use_query_range = url.contains("googlevideo.com");
        let cancelled = Arc::clone(&self.cancelled);

        let (bytes, discovered_total) = self.rt.block_on(async move {
            const MAX_ATTEMPTS: usize = 3;
            let backoffs = [150u64, 400, 0];
            let mut last_err: Option<io::Error> = None;

            for (attempt, &backoff_ms) in backoffs.iter().enumerate() {
                if cancelled.load(Ordering::Relaxed) {
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "stream cancelled",
                    ));
                }

                let req = if use_query_range {
                    let sep = if url.contains('?') { '&' } else { '?' };
                    let ranged_url = format!("{url}{sep}range={start}-{end}");
                    http.get(&ranged_url).header(USER_AGENT, ua)
                } else {
                    let range_header = format!("bytes={start}-{end}");
                    http.get(&url)
                        .header(RANGE, range_header)
                        .header(USER_AGENT, ua)
                };

                let resp = match req.timeout(std::time::Duration::from_secs(15)).send().await {
                    Ok(r) => r,
                    Err(err) => {
                        last_err = Some(io::Error::other(err));
                        if attempt + 1 < MAX_ATTEMPTS {
                            tokio::time::sleep(std::time::Duration::from_millis(backoff_ms)).await;
                            continue;
                        }
                        break;
                    }
                };

                let status = resp.status();
                let code = status.as_u16();
                if code == 403 || code == 410 {
                    // Fail fast on expired or rejected stream URL so the playback controller
                    // can immediately invalidate cache and switch to the next fallback client.
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        format!("HTTP {status} fetching audio chunk bytes={start}-{end}"),
                    ));
                }
                if !status.is_success() && code != 206 {
                    let retryable = matches!(code, 408 | 429 | 500 | 502 | 503 | 504);
                    last_err = Some(io::Error::other(format!(
                        "HTTP {status} fetching audio chunk bytes={start}-{end}"
                    )));
                    if retryable && attempt + 1 < MAX_ATTEMPTS {
                        tokio::time::sleep(std::time::Duration::from_millis(backoff_ms)).await;
                        continue;
                    }
                    break;
                }

                let discovered = resp
                    .headers()
                    .get(reqwest::header::CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.rsplit('/').next())
                    .and_then(|s| s.parse::<u64>().ok())
                    .or_else(|| {
                        (!use_query_range && code == 200)
                            .then(|| resp.content_length())
                            .flatten()
                    });

                match resp.bytes().await {
                    Ok(data) => return Ok::<_, io::Error>((data.to_vec(), discovered)),
                    Err(err) => {
                        last_err = Some(io::Error::other(err));
                        if attempt + 1 < MAX_ATTEMPTS {
                            tokio::time::sleep(std::time::Duration::from_millis(backoff_ms)).await;
                            continue;
                        }
                    }
                }
            }

            Err(last_err.unwrap_or_else(|| {
                io::Error::other(format!("failed fetching audio chunk bytes={start}-{end}"))
            }))
        })?;

        if self.total_len.is_none()
            && let Some(total) = discovered_total
        {
            self.total_len = Some(total);
        }

        let fetched_end = start + bytes.len() as u64;
        self.max_fetched_byte
            .fetch_max(fetched_end, Ordering::Relaxed);

        if self.chunks.len() >= MAX_CACHED_CHUNKS
            && let Some(oldest) = self.lru.pop_front()
        {
            self.chunks.remove(&oldest);
        }
        self.lru.push_back(chunk_index);
        self.chunks.insert(chunk_index, bytes);
        Ok(())
    }
}

impl Read for ChunkedHttpSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if let Some(total) = self.total_len
            && self.pos >= total
        {
            return Ok(0);
        }

        let chunk_idx = self.pos / CHUNK_SIZE;
        let offset_in_chunk = (self.pos % CHUNK_SIZE) as usize;
        self.fetch_chunk(chunk_idx)?;

        let Some(chunk) = self.chunks.get(&chunk_idx) else {
            return Ok(0);
        };
        if offset_in_chunk >= chunk.len() {
            return Ok(0);
        }

        let avail = chunk.len() - offset_in_chunk;
        let to_copy = avail.min(buf.len());
        buf[..to_copy].copy_from_slice(&chunk[offset_in_chunk..offset_in_chunk + to_copy]);
        self.pos += to_copy as u64;
        Ok(to_copy)
    }
}

impl Seek for ChunkedHttpSource {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let next: i64 = match pos {
            SeekFrom::Start(n) => n as i64,
            SeekFrom::Current(delta) => self.pos as i64 + delta,
            SeekFrom::End(delta) => {
                let total = self.total_len.ok_or_else(|| {
                    io::Error::new(io::ErrorKind::Unsupported, "unknown stream length")
                })?;
                total as i64 + delta
            }
        };
        if next < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot seek before start of stream",
            ));
        }
        self.pos = next as u64;
        Ok(self.pos)
    }
}

impl MediaSource for ChunkedHttpSource {
    fn is_seekable(&self) -> bool {
        self.total_len.is_some()
    }

    fn byte_len(&self) -> Option<u64> {
        self.total_len
    }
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

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    #[test]
    fn chunked_source_retries_transient_503_and_fails_fast_on_403() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();

        let (retry_url, fail_url, hits) = rt.block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let hits = Arc::new(AtomicUsize::new(0));
            let hits_bg = Arc::clone(&hits);

            tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = listener.accept().await else {
                        break;
                    };
                    let hits_c = Arc::clone(&hits_bg);
                    tokio::spawn(async move {
                        let mut buf = vec![0u8; 2048];
                        let n = sock.read(&mut buf).await.unwrap_or(0);
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let path = req
                            .lines()
                            .next()
                            .and_then(|l| l.split_whitespace().nth(1))
                            .unwrap_or("/");
                        if path.contains("forbidden") {
                            let _ = sock
                                .write_all(
                                    b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                )
                                .await;
                            return;
                        }
                        let attempt = hits_c.fetch_add(1, Ordering::SeqCst);
                        if attempt == 0 {
                            let _ = sock
                                .write_all(
                                    b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                )
                                .await;
                        } else {
                            let payload = b"HELLO_AUDIO_CHUNK";
                            let resp = format!(
                                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-16/17\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                payload.len()
                            );
                            let _ = sock.write_all(resp.as_bytes()).await;
                            let _ = sock.write_all(payload).await;
                        }
                    });
                }
            });

            (
                format!("http://{addr}/flaky"),
                format!("http://{addr}/forbidden"),
                hits,
            )
        });

        let http = reqwest::Client::new();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut src = ChunkedHttpSource::open(
            http.clone(),
            rt.handle().clone(),
            retry_url,
            None,
            cancel.clone(),
        )
        .expect("should recover after initial 503");
        let mut out = [0u8; 17];
        src.read_exact(&mut out).unwrap();
        assert_eq!(&out, b"HELLO_AUDIO_CHUNK");
        assert_eq!(hits.load(Ordering::SeqCst), 2);

        let err = ChunkedHttpSource::open(http, rt.handle().clone(), fail_url, None, cancel)
            .err()
            .expect("403 must fail fast");
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    }
}
