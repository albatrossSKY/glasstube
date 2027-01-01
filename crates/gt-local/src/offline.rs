use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use gt_core::{OfflineCacheEntry, OfflineCacheStats, ResolvedStream};
use gt_db::Database;
use reqwest::header::{CONTENT_RANGE, RANGE, USER_AGENT};
use tokio::io::AsyncWriteExt;
use tracing::{debug, info, warn};

use crate::mp4_remux::{
    AudioTagMetadata, build_safe_audio_filename, is_fragmented_mp4, parse_ytm_subtitle,
    remux_fmp4_to_standard_m4a,
};

/// Download audio streams in 1 MB ranged slices. YouTube's `googlevideo.com` CDN throttles or
/// drops full-file un-ranged GETs mid-body, whereas ranged chunks transfer at full line speed
/// without hitting per-request timeouts or buffering the entire song in RAM.
const DOWNLOAD_CHUNK_BYTES: u64 = 1024 * 1024;
const CHUNK_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_CHUNK_RETRIES: usize = 3;

/// Manages explicit offline downloads (`pinned = true`) and predictive queue pre-caching
/// (`pinned = false`) with automatic LRU quota enforcement.
#[derive(Debug, Clone)]
pub struct OfflineCacheManager {
    http: reqwest::Client,
    cache_dir: PathBuf,
    quota_bytes: u64,
}

impl OfflineCacheManager {
    pub fn new(http: reqwest::Client, cache_dir: PathBuf, quota_mb: u64) -> Self {
        let _ = std::fs::create_dir_all(&cache_dir);
        Self {
            http,
            cache_dir,
            quota_bytes: quota_mb.max(64) * 1024 * 1024,
        }
    }

    pub fn quota_bytes(&self) -> u64 {
        self.quota_bytes
    }

    /// Downloads a resolved audio stream into the local offline cache and records it in SQLite.
    pub async fn cache_stream(
        &self,
        db: &Database,
        stream: &ResolvedStream,
        title: &str,
        artist: &str,
        pinned: bool,
    ) -> Result<OfflineCacheEntry> {
        self.cache_stream_with_artwork(db, stream, title, artist, None, pinned)
            .await
    }

    /// Downloads a resolved audio stream, remuxes fragmented DASH MP4 into standard playable `.m4a`
    /// with embedded Title/Artist/Album/Cover Art tags, saves it under a clean `"Artist - Title.ext"`
    /// filename, and records it in SQLite.
    pub async fn cache_stream_with_artwork(
        &self,
        db: &Database,
        stream: &ResolvedStream,
        title: &str,
        artist: &str,
        thumbnail_url: Option<&str>,
        pinned: bool,
    ) -> Result<OfflineCacheEntry> {
        // Already cached on disk? Upgrade legacy fMP4/video-ID filename if needed, then update pinned/access time!
        if let Ok(Some(mut existing)) = db.get_offline_entry(&stream.video_id).await
            && std::path::Path::new(&existing.file_path).exists()
        {
            if let Ok(Some(upgraded)) = self.maybe_upgrade_entry(db, &existing, thumbnail_url).await
            {
                existing = upgraded;
            }
            if pinned && !existing.pinned {
                existing.pinned = true;
                db.upsert_offline_entry(&existing).await?;
            } else {
                db.touch_offline_entry(&stream.video_id).await?;
            }
            return Ok(existing);
        }

        tokio::fs::create_dir_all(&self.cache_dir).await?;
        let ext = stream.codec.container_hint();
        let (clean_artist, album) = parse_ytm_subtitle(artist);
        let file_path =
            self.allocate_target_path(&clean_artist, title, &stream.video_id, ext, None);

        let safe_tmp_id: String = stream
            .video_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        let tmp_path = self.cache_dir.join(format!(".{safe_tmp_id}.part"));
        let download_res = self.download_to_file(stream, &tmp_path).await;
        if let Err(err) = download_res {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return Err(err);
        }

        // Fetch optional cover art (falling back to YouTube thumbnail for googlevideo streams)
        // so downloaded files always include embedded album artwork.
        let cover_art = if let Some(url) = thumbnail_url.filter(|u| !u.trim().is_empty()) {
            self.fetch_cover_art(url).await
        } else if stream.url.contains("googlevideo.com") {
            let fallback_thumb =
                format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", stream.video_id);
            self.fetch_cover_art(&fallback_thumb).await
        } else {
            None
        };
        let tags = AudioTagMetadata {
            title: title.trim().to_string(),
            artist: if clean_artist.is_empty() {
                artist.trim().to_string()
            } else {
                clean_artist.clone()
            },
            album,
            cover_art,
        };

        // If YouTube served a fragmented DASH MP4 (`ftypdash` + `moof`/`mdat`), losslessly remux
        // it into a standard fast-start `.m4a` with full `stts/stsc/stsz/stco` tables and MP4 tags
        // so Windows Media Player, macOS Finder, VLC, phones, and car stereos play and read it cleanly.
        let size_bytes = self
            .finalize_audio_file(&tmp_path, &file_path, &tags)
            .await?;

        let entry = OfflineCacheEntry {
            video_id: stream.video_id.clone(),
            title: title.to_string(),
            artist: artist.to_string(),
            file_path: file_path.to_string_lossy().into_owned(),
            codec: stream.codec,
            sample_rate_hz: stream.sample_rate_hz,
            bitrate_bps: stream.bitrate_bps,
            size_bytes,
            pinned,
            last_accessed_at: String::new(),
        };
        db.upsert_offline_entry(&entry).await?;
        self.enforce_quota(db).await?;

        info!(
            video_id = %entry.video_id,
            file = %file_path.display(),
            kb = size_bytes / 1024,
            pinned,
            "cached standard tagged audio track locally"
        );
        Ok(entry)
    }

    fn allocate_target_path(
        &self,
        artist: &str,
        title: &str,
        video_id: &str,
        ext: &str,
        current_path: Option<&Path>,
    ) -> PathBuf {
        let base_name = build_safe_audio_filename(artist, title, video_id, ext);
        let candidate = self.cache_dir.join(&base_name);
        if !candidate.exists() || current_path.is_some_and(|p| p == candidate) {
            return candidate;
        }
        let stem = candidate
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(video_id);
        for n in 2..=99 {
            let alt = self.cache_dir.join(format!("{stem} ({n}).{ext}"));
            if !alt.exists() || current_path.is_some_and(|p| p == alt) {
                return alt;
            }
        }
        self.cache_dir.join(format!("{stem} [{video_id}].{ext}"))
    }

    async fn fetch_cover_art(&self, url: &str) -> Option<Vec<u8>> {
        let resp = self
            .http
            .get(url)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let bytes = resp.bytes().await.ok()?;
        if bytes.len() >= 16 && bytes.len() <= 4 * 1024 * 1024 {
            Some(bytes.to_vec())
        } else {
            None
        }
    }

    async fn finalize_audio_file(
        &self,
        tmp_path: &Path,
        dest_path: &Path,
        tags: &AudioTagMetadata,
    ) -> Result<u64> {
        let raw = tokio::fs::read(tmp_path).await?;
        let final_bytes = if is_fragmented_mp4(&raw) {
            match remux_fmp4_to_standard_m4a(&raw, tags) {
                Ok(standard_m4a) => standard_m4a,
                Err(err) => {
                    warn!("fMP4 remux failed, keeping original stream: {err}");
                    raw
                }
            }
        } else {
            raw
        };

        let size_bytes = final_bytes.len() as u64;
        tokio::fs::write(tmp_path, &final_bytes).await?;

        if tokio::fs::rename(tmp_path, dest_path).await.is_err() {
            let _ = tokio::fs::remove_file(dest_path).await;
            tokio::fs::rename(tmp_path, dest_path).await?;
        }
        Ok(size_bytes)
    }

    /// Automatically repairs legacy cached files (old `<video_id>.m4a` filenames or unplayable
    /// fragmented `ftypdash` containers) in place so existing downloads immediately become clean,
    /// tagged, universally playable `"Artist - Title.m4a"` files.
    async fn maybe_upgrade_entry(
        &self,
        db: &Database,
        entry: &OfflineCacheEntry,
        thumbnail_url: Option<&str>,
    ) -> Result<Option<OfflineCacheEntry>> {
        let old_path = PathBuf::from(&entry.file_path);
        if !old_path.exists() {
            return Ok(None);
        }

        let ext = old_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_else(|| entry.codec.container_hint());
        let (clean_artist, album) = parse_ytm_subtitle(&entry.artist);
        let desired_path = self.allocate_target_path(
            &clean_artist,
            &entry.title,
            &entry.video_id,
            ext,
            Some(&old_path),
        );

        // Fast 16-byte header sniff: only read the full file when it's a legacy `<video_id>.ext`
        // filename or starts with `ftypdash` (not yet upgraded to standard `ftypM4A `).
        let legacy_name = old_path
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|stem| stem == entry.video_id);
        let mut head = [0u8; 16];
        let head_len = {
            use tokio::io::AsyncReadExt;
            let mut f = tokio::fs::File::open(&old_path).await?;
            f.read(&mut head).await.unwrap_or(0)
        };
        let is_standard_m4a = head_len >= 12 && &head[4..8] == b"ftyp" && &head[8..12] == b"M4A ";
        if is_standard_m4a && !legacy_name {
            return Ok(None);
        }

        let raw_head = tokio::fs::read(&old_path).await?;
        let needs_remux = is_fragmented_mp4(&raw_head);

        if !needs_remux && !legacy_name {
            return Ok(None);
        }

        let fallback_thumb = format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", entry.video_id);
        let art_url = thumbnail_url
            .filter(|u| !u.trim().is_empty())
            .unwrap_or(&fallback_thumb);
        let cover_art = self.fetch_cover_art(art_url).await;
        let tags = AudioTagMetadata {
            title: entry.title.trim().to_string(),
            artist: if clean_artist.is_empty() {
                entry.artist.trim().to_string()
            } else {
                clean_artist
            },
            album,
            cover_art,
        };

        let out_bytes = if needs_remux {
            match remux_fmp4_to_standard_m4a(&raw_head, &tags) {
                Ok(b) => b,
                Err(err) => {
                    warn!(
                        video_id = %entry.video_id,
                        "could not remux legacy cached fMP4: {err}"
                    );
                    raw_head
                }
            }
        } else {
            raw_head
        };

        let tmp_path = self
            .cache_dir
            .join(format!(".upgrade_{}.part", entry.video_id));
        tokio::fs::write(&tmp_path, &out_bytes).await?;
        if tokio::fs::rename(&tmp_path, &desired_path).await.is_err() {
            let _ = tokio::fs::remove_file(&desired_path).await;
            tokio::fs::rename(&tmp_path, &desired_path).await?;
        }
        if desired_path != old_path {
            let _ = tokio::fs::remove_file(&old_path).await;
        }

        let mut updated = entry.clone();
        updated.file_path = desired_path.to_string_lossy().into_owned();
        updated.size_bytes = out_bytes.len() as u64;
        db.upsert_offline_entry(&updated).await?;
        info!(
            video_id = %updated.video_id,
            file = %desired_path.display(),
            "upgraded legacy offline download to standard tagged M4A"
        );
        Ok(Some(updated))
    }

    async fn download_to_file(&self, stream: &ResolvedStream, dest: &Path) -> Result<u64> {
        let mut file = tokio::fs::File::create(dest)
            .await
            .with_context(|| format!("failed creating temp cache file {}", dest.display()))?;

        let use_query_range = stream.url.contains("googlevideo.com");
        let ua = matching_user_agent(&stream.url);
        let mut total_len = stream
            .content_length
            .filter(|&n| n > 0)
            .or_else(|| extract_clen_from_url(&stream.url));
        let mut offset: u64 = 0;

        loop {
            if let Some(total) = total_len
                && offset >= total
            {
                break;
            }

            let end = match total_len {
                Some(total) => (offset + DOWNLOAD_CHUNK_BYTES - 1).min(total - 1),
                None => offset + DOWNLOAD_CHUNK_BYTES - 1,
            };

            let (chunk, status, discovered_total) = self
                .fetch_chunk_with_retry(&stream.url, ua, use_query_range, offset, end)
                .await?;

            if total_len.is_none()
                && let Some(discovered) = discovered_total
                && discovered > 0
            {
                total_len = Some(discovered);
            }

            if chunk.is_empty() {
                break;
            }

            file.write_all(&chunk).await?;
            offset += chunk.len() as u64;

            // If a non-googlevideo server ignored the Range header and returned the entire body (HTTP 200), stop.
            if !use_query_range && status == 200 {
                break;
            }
            // When total length is unknown, a short chunk indicates EOF.
            if total_len.is_none() && (chunk.len() as u64) < DOWNLOAD_CHUNK_BYTES {
                break;
            }
        }

        file.flush().await?;
        drop(file);

        if offset == 0 {
            bail!("downloaded audio stream was empty");
        }
        Ok(offset)
    }

    async fn fetch_chunk_with_retry(
        &self,
        url: &str,
        ua: &str,
        use_query_range: bool,
        start: u64,
        end: u64,
    ) -> Result<(Vec<u8>, u16, Option<u64>)> {
        let mut last_err: Option<anyhow::Error> = None;
        for attempt in 1..=MAX_CHUNK_RETRIES {
            let req = if use_query_range {
                let sep = if url.contains('?') { '&' } else { '?' };
                let ranged_url = format!("{url}{sep}range={start}-{end}");
                self.http.get(&ranged_url).header(USER_AGENT, ua)
            } else {
                let range_header = format!("bytes={start}-{end}");
                self.http
                    .get(url)
                    .header(RANGE, range_header)
                    .header(USER_AGENT, ua)
            };

            match req.timeout(CHUNK_TIMEOUT).send().await {
                Ok(resp) => {
                    let status = resp.status();
                    if !status.is_success() && status.as_u16() != 206 {
                        let code = status.as_u16();
                        let err =
                            anyhow::anyhow!("HTTP {status} downloading chunk bytes={start}-{end}");
                        if code == 403 || code == 404 || code == 410 {
                            return Err(err);
                        }
                        last_err = Some(err);
                    } else {
                        let discovered = resp
                            .headers()
                            .get(CONTENT_RANGE)
                            .and_then(|v| v.to_str().ok())
                            .and_then(|s| s.rsplit('/').next())
                            .and_then(|s| s.parse::<u64>().ok())
                            .or_else(|| {
                                (!use_query_range && status.as_u16() == 200)
                                    .then(|| resp.content_length())
                                    .flatten()
                            });

                        match resp.bytes().await {
                            Ok(bytes) => return Ok((bytes.to_vec(), status.as_u16(), discovered)),
                            Err(err) => {
                                warn!(
                                    attempt,
                                    start, end, "offline chunk read error, retrying: {err}"
                                );
                                last_err = Some(
                                    anyhow::Error::new(err)
                                        .context(format!("reading chunk bytes={start}-{end}")),
                                );
                            }
                        }
                    }
                }
                Err(err) => {
                    warn!(
                        attempt,
                        start, end, "offline chunk request failed, retrying: {err}"
                    );
                    last_err = Some(
                        anyhow::Error::new(err)
                            .context(format!("requesting chunk bytes={start}-{end}")),
                    );
                }
            }

            if attempt < MAX_CHUNK_RETRIES {
                tokio::time::sleep(Duration::from_millis(250 * attempt as u64)).await;
            }
        }

        Err(last_err
            .unwrap_or_else(|| anyhow::anyhow!("chunk download failed bytes={start}-{end}")))
    }

    /// Evicts oldest non-pinned cached tracks until total disk usage fits within `quota_bytes`.
    pub async fn enforce_quota(&self, db: &Database) -> Result<()> {
        let entries = db.list_offline_entries().await?;
        let mut total: u64 = entries.iter().map(|e| e.size_bytes).sum();
        if total <= self.quota_bytes {
            return Ok(());
        }

        // `list_offline_entries` returns newest first; evict unpinned entries from oldest to newest.
        for entry in entries.into_iter().rev() {
            if total <= self.quota_bytes {
                break;
            }
            if entry.pinned {
                continue;
            }
            debug!(video_id = %entry.video_id, "LRU evicting unpinned offline cache track");
            let _ = tokio::fs::remove_file(&entry.file_path).await;
            let _ = db.delete_offline_entry(&entry.video_id).await;
            total = total.saturating_sub(entry.size_bytes);
        }
        Ok(())
    }

    /// Removes all non-pinned predictive pre-cache entries and frees their disk space.
    pub async fn clear_unpinned(&self, db: &Database) -> Result<usize> {
        let entries = db.list_offline_entries().await?;
        let mut removed = 0usize;
        for entry in entries {
            if !entry.pinned {
                let _ = tokio::fs::remove_file(&entry.file_path).await;
                let _ = db.delete_offline_entry(&entry.video_id).await;
                removed += 1;
            }
        }
        Ok(removed)
    }

    pub async fn stats(
        &self,
        db: &Database,
    ) -> Result<(Vec<OfflineCacheEntry>, OfflineCacheStats)> {
        let mut entries = db.list_offline_entries().await?;
        for entry in &mut entries {
            if let Ok(Some(upgraded)) = self.maybe_upgrade_entry(db, entry, None).await {
                *entry = upgraded;
            }
        }
        let pinned_entries = entries.iter().filter(|e| e.pinned).count();
        let total_bytes = entries.iter().map(|e| e.size_bytes).sum();
        let stats = OfflineCacheStats {
            total_entries: entries.len(),
            pinned_entries,
            total_bytes,
            quota_bytes: self.quota_bytes,
        };
        Ok((entries, stats))
    }
}

/// Converts a verified local `OfflineCacheEntry` into a zero-network `ResolvedStream`.
pub fn cache_entry_to_resolved_stream(entry: &OfflineCacheEntry) -> ResolvedStream {
    ResolvedStream {
        video_id: entry.video_id.clone(),
        url: format!("file://{}", entry.file_path),
        mime_type: format!("audio/{}", entry.codec.container_hint()),
        codec: entry.codec,
        itag: 0,
        bitrate_bps: entry.bitrate_bps,
        sample_rate_hz: entry.sample_rate_hz,
        bit_depth: None,
        channels: 2,
        content_length: Some(entry.size_bytes),
        duration_ms: None,
        local_file_path: Some(entry.file_path.clone()),
        loudness_db: None,
        expires_at_epoch: None,
        playback_tracking_url: None,
        watchtime_tracking_url: None,
        resolver_source: if entry.pinned {
            "Offline Download".into()
        } else {
            "Smart Pre-Cache".into()
        },
    }
}

fn matching_user_agent(url: &str) -> &'static str {
    if url.contains("c=IOS_PRODUCER") {
        "com.google.ios.youtubeproducer/0.147.945 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)"
    } else if url.contains("c=ANDROID_VR") {
        "com.google.android.apps.youtube.vr.oculus/1.60.19 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip"
    } else if url.contains("c=IOS") {
        "com.google.ios.youtube/21.26.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)"
    } else {
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/133.0.0.0 Safari/537.36"
    }
}

fn extract_clen_from_url(url: &str) -> Option<u64> {
    let query = url.split_once('?')?.1;
    for pair in query.split('&') {
        if let Some(val) = pair.strip_prefix("clen=")
            && let Ok(n) = val.parse::<u64>()
            && n > 0
        {
            return Some(n);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use gt_core::AudioCodec;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn extracts_clen_from_googlevideo_url() {
        let url =
            "https://rr3---sn.googlevideo.com/videoplayback?expire=1&clen=4821903&c=ANDROID_VR";
        assert_eq!(extract_clen_from_url(url), Some(4_821_903));
        assert!(matching_user_agent(url).contains("vr.oculus"));
    }

    #[tokio::test]
    async fn downloads_chunked_stream_into_offline_cache() {
        // Build a 2.3 MB deterministic synthetic audio payload requiring 3 ranged chunks.
        let payload_len: usize = 2 * 1024 * 1024 + 300_000;
        let payload: Vec<u8> = (0..payload_len).map(|i| (i % 251) as u8).collect();
        let server_payload = std::sync::Arc::new(payload.clone());

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            for _ in 0..8 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let data = std::sync::Arc::clone(&server_payload);
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let range_line = req
                        .lines()
                        .find(|l| l.to_ascii_lowercase().starts_with("range:"))
                        .unwrap_or("");
                    let (start, end) = range_line
                        .split_once("bytes=")
                        .and_then(|(_, r)| r.trim().split_once('-'))
                        .and_then(|(s, e)| {
                            Some((s.parse::<usize>().ok()?, e.parse::<usize>().ok()?))
                        })
                        .unwrap_or((0, data.len() - 1));
                    let end = end.min(data.len() - 1);
                    let slice = &data[start..=end];
                    let header = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Type: audio/webm\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        data.len(),
                        slice.len()
                    );
                    let _ = sock.write_all(header.as_bytes()).await;
                    let _ = sock.write_all(slice).await;
                });
            }
        });

        let temp_dir = std::env::temp_dir().join(format!(
            "gt_offline_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let db = Database::open_in_memory().await.unwrap();
        let mgr = OfflineCacheManager::new(reqwest::Client::new(), temp_dir.clone(), 64);

        let stream = ResolvedStream {
            video_id: "test_chunked_vid".into(),
            url: format!("http://{addr}/audio.webm"),
            mime_type: "audio/webm".into(),
            codec: AudioCodec::Opus,
            itag: 251,
            bitrate_bps: 160_000,
            sample_rate_hz: 48_000,
            bit_depth: None,
            channels: 2,
            content_length: None,
            duration_ms: Some(180_000),
            local_file_path: None,
            loudness_db: None,
            expires_at_epoch: None,
            playback_tracking_url: None,
            watchtime_tracking_url: None,
            resolver_source: "Test".into(),
        };

        let entry = mgr
            .cache_stream(&db, &stream, "Chunked Test", "Artist", true)
            .await
            .expect("chunked offline download should succeed");

        assert_eq!(entry.size_bytes, payload_len as u64);
        let written = tokio::fs::read(&entry.file_path).await.unwrap();
        assert_eq!(written, payload);

        server.abort();
        let _ = tokio::fs::remove_dir_all(&temp_dir).await;
    }
}
