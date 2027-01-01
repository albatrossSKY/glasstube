use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use gt_core::{OfflineCacheEntry, OfflineCacheStats, ResolvedStream};
use gt_db::Database;
use reqwest::header::{CONTENT_RANGE, RANGE, USER_AGENT};
use tokio::io::AsyncWriteExt;
use tracing::{debug, info, warn};

use crate::matcher::normalize_music_text;
use crate::mp4_remux::{
    AudioTagMetadata, build_safe_audio_filename, is_fragmented_mp4, parse_ytm_subtitle,
    remux_fmp4_to_standard_m4a,
};

/// Minimum plausible size for a valid downloaded audio file (rejects empty/stub responses).
const MIN_VALID_AUDIO_BYTES: usize = 64;

/// Summary of startup / on-demand offline cache verification & self-healing audit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OfflineAuditReport {
    /// Orphaned `.part` temporary files left behind by crashed or interrupted downloads.
    pub cleaned_part_files: usize,
    /// SQLite rows whose underlying cached file no longer existed on disk.
    pub removed_missing_entries: usize,
    /// Corrupted, zero-byte, truncated, or HTML-overwritten cached files removed from disk & SQLite.
    pub quarantined_corrupt_entries: usize,
    /// Duplicate offline entries matching the same normalized `(artist, title)` cleaned up.
    pub deduplicated_entries: usize,
    /// Healthy verified audio entries remaining in the offline library.
    pub verified_ok_entries: usize,
}

impl OfflineAuditReport {
    pub fn total_repaired(&self) -> usize {
        self.cleaned_part_files
            + self.removed_missing_entries
            + self.quarantined_corrupt_entries
            + self.deduplicated_entries
    }
}

/// Computes a canonical normalized key for `(artist, title)` duplicate detection across
/// YouTube Music variants (e.g. `"Artist • Album"` / `"Song (Official Audio)"` → `"artist::song"`).
pub fn normalize_offline_track_key(artist: &str, title: &str) -> String {
    let (clean_artist, _) = parse_ytm_subtitle(artist);
    let norm_artist = normalize_music_text(if clean_artist.is_empty() {
        artist
    } else {
        &clean_artist
    });
    let norm_title = normalize_music_text(title);
    if norm_title.is_empty() {
        return String::new();
    }
    format!("{norm_artist}::{norm_title}")
}

/// Validates that `bytes` represent a plausible audio container rather than an empty payload,
/// truncated transfer, or HTML/JSON CDN error page.
pub fn validate_audio_bytes(bytes: &[u8], expected_len: Option<u64>) -> Result<()> {
    if bytes.len() < MIN_VALID_AUDIO_BYTES {
        bail!(
            "audio payload too small ({} bytes; minimum {MIN_VALID_AUDIO_BYTES})",
            bytes.len()
        );
    }
    if let Some(expected) = expected_len
        && expected > 0
        && (bytes.len() as u64) != expected
    {
        bail!(
            "audio download truncated: received {} bytes of expected {expected}",
            bytes.len()
        );
    }

    // Reject HTML / XML / JSON error bodies masquerading as HTTP 200 audio.
    let prefix_len = bytes.len().min(64);
    let trimmed_start = bytes[..prefix_len]
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(0);
    let head = &bytes[trimmed_start..prefix_len];
    if head.starts_with(b"<!DOCTYPE")
        || head.starts_with(b"<!doctype")
        || head.starts_with(b"<html")
        || head.starts_with(b"<HTML")
        || head.starts_with(b"<?xml")
        || head.starts_with(b"{\"error\"")
        || head.starts_with(b"{ \"error\"")
    {
        bail!("downloaded payload is an HTML/XML/JSON error page instead of audio");
    }

    if !has_known_audio_magic(bytes) {
        bail!("downloaded payload does not match any recognized audio container header");
    }
    Ok(())
}

/// Validates an audio file already stored on disk by inspecting its size and container header.
pub fn validate_audio_file(path: &Path) -> Result<u64> {
    use std::io::Read;
    let meta = std::fs::metadata(path)
        .with_context(|| format!("missing cached audio file {}", path.display()))?;
    let size = meta.len();
    if (size as usize) < MIN_VALID_AUDIO_BYTES {
        bail!("cached audio file is empty or truncated ({size} bytes)");
    }
    let mut file = std::fs::File::open(path)?;
    let mut buf = [0u8; 64];
    let n = file.read(&mut buf)?;
    validate_audio_bytes(&buf[..n], None)?;
    Ok(size)
}

fn has_known_audio_magic(bytes: &[u8]) -> bool {
    if bytes.len() < 12 {
        return false;
    }
    // ISO BMFF / MP4 / M4A (`....ftyp`)
    if &bytes[4..8] == b"ftyp" {
        return true;
    }
    // WebM / Matroska EBML header
    if bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return true;
    }
    // Ogg (Opus / Vorbis)
    if bytes.starts_with(b"OggS") {
        return true;
    }
    // FLAC
    if bytes.starts_with(b"fLaC") {
        return true;
    }
    // WAV / RIFF
    if &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        return true;
    }
    // MP3 ID3v2 tag
    if bytes.starts_with(b"ID3") {
        return true;
    }
    // Raw MPEG audio frame sync (MP3 / ADTS AAC)
    if bytes[0] == 0xFF && (bytes[1] & 0xE0) == 0xE0 {
        return true;
    }
    false
}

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
        // 1. Already cached by exact `video_id`? Verify file health on disk before reusing!
        if let Ok(Some(mut existing)) = db.get_offline_entry(&stream.video_id).await {
            let path = PathBuf::from(&existing.file_path);
            if validate_audio_file(&path).is_ok() {
                if let Ok(Some(upgraded)) =
                    self.maybe_upgrade_entry(db, &existing, thumbnail_url).await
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
            // Cached file was missing or corrupted on disk — purge stale record and re-download cleanly!
            warn!(
                video_id = %existing.video_id,
                file = %existing.file_path,
                "existing offline file failed integrity check; removing corrupt copy before re-download"
            );
            let _ = tokio::fs::remove_file(&path).await;
            let _ = db.delete_offline_entry(&existing.video_id).await;
        }

        // 2. Normalized `(artist, title)` duplicate detection: avoid downloading duplicate copies
        //    of the exact same song under a different YouTube Music video_id variant.
        let target_key = normalize_offline_track_key(artist, title);
        if !target_key.is_empty()
            && let Ok(all_entries) = db.list_offline_entries().await
        {
            for mut candidate in all_entries {
                if normalize_offline_track_key(&candidate.artist, &candidate.title) == target_key
                    && validate_audio_file(Path::new(&candidate.file_path)).is_ok()
                {
                    if pinned && !candidate.pinned {
                        candidate.pinned = true;
                        db.upsert_offline_entry(&candidate).await?;
                    } else {
                        db.touch_offline_entry(&candidate.video_id).await?;
                    }
                    info!(
                        requested_video_id = %stream.video_id,
                        reused_video_id = %candidate.video_id,
                        key = %target_key,
                        "deduplicated offline download against existing verified cached track"
                    );
                    return Ok(candidate);
                }
            }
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
        let expected_len = match self.download_to_file(stream, &tmp_path).await {
            Ok((_written, expected)) => expected,
            Err(err) => {
                let _ = tokio::fs::remove_file(&tmp_path).await;
                return Err(err);
            }
        };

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

        // Validate container integrity & length, then losslessly remux fragmented DASH MP4
        // into standard fast-start `.m4a` with full `stts/stsc/stsz/stco` tables and MP4 tags.
        let size_bytes = match self
            .finalize_audio_file(&tmp_path, &file_path, expected_len, &tags)
            .await
        {
            Ok(sz) => sz,
            Err(err) => {
                let _ = tokio::fs::remove_file(&tmp_path).await;
                return Err(err);
            }
        };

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
        expected_len: Option<u64>,
        tags: &AudioTagMetadata,
    ) -> Result<u64> {
        let raw = tokio::fs::read(tmp_path).await?;
        validate_audio_bytes(&raw, expected_len)?;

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

    async fn download_to_file(
        &self,
        stream: &ResolvedStream,
        dest: &Path,
    ) -> Result<(u64, Option<u64>)> {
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
        if let Some(total) = total_len
            && offset < total
        {
            bail!("interrupted audio download: received only {offset} of {total} expected bytes");
        }
        Ok((offset, total_len))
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

    /// Audits the offline cache directory and SQLite catalog, automatically healing:
    /// 1. Leftover `.part` temp files from interrupted/crashed downloads.
    /// 2. SQLite rows pointing to deleted/missing audio files.
    /// 3. Zero-byte, truncated, HTML-error, or corrupted cached audio files.
    /// 4. Duplicate entries matching the same normalized `(artist, title)` (keeping the pinned,
    ///    highest-bitrate, most recent copy).
    pub async fn audit_and_repair_cache(&self, db: &Database) -> Result<OfflineAuditReport> {
        let mut report = OfflineAuditReport::default();

        // 1. Clean orphaned `.part` files left behind by interrupted downloads.
        if let Ok(mut dir) = tokio::fs::read_dir(&self.cache_dir).await {
            while let Ok(Some(entry)) = dir.next_entry().await {
                let path = entry.path();
                let is_part = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("part"));
                if is_part && tokio::fs::remove_file(&path).await.is_ok() {
                    report.cleaned_part_files += 1;
                }
            }
        }

        // 2. Verify every SQLite entry against disk + container magic integrity.
        let entries = db.list_offline_entries().await?;
        let mut healthy: Vec<OfflineCacheEntry> = Vec::with_capacity(entries.len());
        for entry in entries {
            let path = PathBuf::from(&entry.file_path);
            if !path.exists() {
                let _ = db.delete_offline_entry(&entry.video_id).await;
                report.removed_missing_entries += 1;
                continue;
            }
            if let Err(err) = validate_audio_file(&path) {
                warn!(
                    video_id = %entry.video_id,
                    file = %path.display(),
                    "removing corrupted offline audio file during audit: {err}"
                );
                let _ = tokio::fs::remove_file(&path).await;
                let _ = db.delete_offline_entry(&entry.video_id).await;
                report.quarantined_corrupt_entries += 1;
                continue;
            }
            healthy.push(entry);
        }

        // 3. Deduplicate normalized `(artist, title)` collisions, preferring pinned > higher bitrate > newest.
        let mut kept_by_key: HashMap<String, OfflineCacheEntry> = HashMap::new();
        let mut unique_count = 0usize;
        for entry in healthy {
            let key = normalize_offline_track_key(&entry.artist, &entry.title);
            if key.is_empty() {
                unique_count += 1;
                continue;
            }
            match kept_by_key.get(&key) {
                None => {
                    kept_by_key.insert(key, entry);
                }
                Some(existing) => {
                    let existing_rank =
                        (existing.pinned, existing.bitrate_bps, existing.size_bytes);
                    let candidate_rank = (entry.pinned, entry.bitrate_bps, entry.size_bytes);
                    if candidate_rank > existing_rank {
                        let new_path = entry.file_path.clone();
                        let replaced = kept_by_key.insert(key, entry).unwrap();
                        if replaced.file_path != new_path {
                            let _ = tokio::fs::remove_file(&replaced.file_path).await;
                        }
                        let _ = db.delete_offline_entry(&replaced.video_id).await;
                    } else {
                        if entry.file_path != existing.file_path {
                            let _ = tokio::fs::remove_file(&entry.file_path).await;
                        }
                        let _ = db.delete_offline_entry(&entry.video_id).await;
                    }
                    report.deduplicated_entries += 1;
                }
            }
        }
        report.verified_ok_entries = unique_count + kept_by_key.len();

        if report.total_repaired() > 0 {
            info!(
                cleaned_parts = report.cleaned_part_files,
                removed_missing = report.removed_missing_entries,
                quarantined_corrupt = report.quarantined_corrupt_entries,
                deduplicated = report.deduplicated_entries,
                verified_ok = report.verified_ok_entries,
                "completed offline cache self-healing audit"
            );
        }

        Ok(report)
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
    } else if url.contains("c=ANDROID_MUSIC") {
        "com.google.android.apps.youtube.music/7.29.52 (Linux; U; Android 14) gzip"
    } else if url.contains("c=TVHTML5") {
        "Mozilla/5.0 (ChromiumStylePlatform) Cobalt/Version"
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

    fn make_valid_webm_payload(len: usize) -> Vec<u8> {
        let mut payload: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
        payload[0..4].copy_from_slice(&[0x1A, 0x45, 0xDF, 0xA3]);
        payload
    }

    #[tokio::test]
    async fn downloads_chunked_stream_into_offline_cache() {
        // Build a 2.3 MB deterministic synthetic WebM audio payload requiring 3 ranged chunks.
        let payload_len: usize = 2 * 1024 * 1024 + 300_000;
        let payload = make_valid_webm_payload(payload_len);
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

        // Normalized duplicate detection: caching same song under a different video_id + YouTube
        // subtitle suffix must reuse the existing verified offline entry instead of duplicating!
        let mut dup_stream = stream.clone();
        dup_stream.video_id = "test_chunked_vid_alt".into();
        let reused = mgr
            .cache_stream(
                &db,
                &dup_stream,
                "Chunked Test (Official Audio)",
                "Artist • Greatest Hits",
                true,
            )
            .await
            .expect("duplicate should reuse existing entry");
        assert_eq!(reused.video_id, "test_chunked_vid");
        assert_eq!(db.list_offline_entries().await.unwrap().len(), 1);

        server.abort();
        let _ = tokio::fs::remove_dir_all(&temp_dir).await;
    }

    #[tokio::test]
    async fn rejects_interrupted_and_html_downloads_leaving_no_corrupt_entries_or_parts() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            for _ in 0..8 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    if req.contains("/truncated.webm") {
                        // Advertises 200_000 total bytes, returns only 128 bytes with HTTP 200.
                        let body = make_valid_webm_payload(128);
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: audio/webm\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = sock.write_all(hdr.as_bytes()).await;
                        let _ = sock.write_all(&body).await;
                    } else if req.contains("/html_error.webm") {
                        let body = b"<!DOCTYPE html><html><body>403 Edge Rate Limit</body></html>\
                                     padding-to-exceed-minimum-length-check-1234567890";
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = sock.write_all(hdr.as_bytes()).await;
                        let _ = sock.write_all(body).await;
                    }
                });
            }
        });

        let temp_dir = std::env::temp_dir().join(format!(
            "gt_offline_reliability_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let db = Database::open_in_memory().await.unwrap();
        let mgr = OfflineCacheManager::new(reqwest::Client::new(), temp_dir.clone(), 64);

        let truncated_stream = ResolvedStream {
            video_id: "vid_trunc".into(),
            url: format!("http://{addr}/truncated.webm"),
            mime_type: "audio/webm".into(),
            codec: AudioCodec::Opus,
            itag: 251,
            bitrate_bps: 160_000,
            sample_rate_hz: 48_000,
            bit_depth: None,
            channels: 2,
            content_length: Some(200_000),
            duration_ms: Some(10_000),
            local_file_path: None,
            loudness_db: None,
            expires_at_epoch: None,
            playback_tracking_url: None,
            watchtime_tracking_url: None,
            resolver_source: "Test".into(),
        };
        assert!(
            mgr.cache_stream(&db, &truncated_stream, "Half Track", "Artist", true)
                .await
                .is_err()
        );

        let html_stream = ResolvedStream {
            video_id: "vid_html".into(),
            url: format!("http://{addr}/html_error.webm"),
            content_length: None,
            ..truncated_stream.clone()
        };
        assert!(
            mgr.cache_stream(&db, &html_stream, "Html Error", "Artist", true)
                .await
                .is_err()
        );

        // Zero corrupt rows in DB and zero leftover `.part` files on disk!
        assert!(db.list_offline_entries().await.unwrap().is_empty());
        let leftover_parts = std::fs::read_dir(&temp_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("part"))
            .count();
        assert_eq!(leftover_parts, 0);

        server.abort();
        let _ = tokio::fs::remove_dir_all(&temp_dir).await;
    }

    #[tokio::test]
    async fn audit_and_repair_heals_parts_corrupt_files_missing_rows_and_duplicates() {
        let temp_dir = std::env::temp_dir().join(format!(
            "gt_offline_audit_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let db = Database::open_in_memory().await.unwrap();
        let mgr = OfflineCacheManager::new(reqwest::Client::new(), temp_dir.clone(), 64);

        // 1. Orphaned `.part` file from a crashed download.
        let part_file = temp_dir.join(".interrupted_vid.part");
        std::fs::write(&part_file, b"partial bytes").unwrap();

        // 2. Missing file row in SQLite.
        db.upsert_offline_entry(&OfflineCacheEntry {
            video_id: "vid_missing".into(),
            title: "Ghost Track".into(),
            artist: "Nobody".into(),
            file_path: temp_dir.join("does_not_exist.m4a").to_string_lossy().into(),
            codec: AudioCodec::Aac,
            sample_rate_hz: 44_100,
            bitrate_bps: 128_000,
            size_bytes: 5000,
            pinned: true,
            last_accessed_at: String::new(),
        })
        .await
        .unwrap();

        // 3. Corrupted (HTML-overwritten) cached file.
        let corrupt_path = temp_dir.join("Corrupt - Song.m4a");
        std::fs::write(
            &corrupt_path,
            b"<html><body>Corrupted disk sector or error body padding 1234567890</body></html>",
        )
        .unwrap();
        db.upsert_offline_entry(&OfflineCacheEntry {
            video_id: "vid_corrupt".into(),
            title: "Song".into(),
            artist: "Corrupt".into(),
            file_path: corrupt_path.to_string_lossy().into(),
            codec: AudioCodec::Aac,
            sample_rate_hz: 44_100,
            bitrate_bps: 128_000,
            size_bytes: 80,
            pinned: true,
            last_accessed_at: String::new(),
        })
        .await
        .unwrap();

        // 4. Two valid files representing duplicate variants of the same song (one pinned high-bitrate,
        //    one unpinned lower-bitrate).
        let hi_path = temp_dir.join("Daft Punk - Instant Crush.webm");
        let lo_path = temp_dir.join("Daft Punk - Instant Crush (2).webm");
        let valid_audio = make_valid_webm_payload(4096);
        std::fs::write(&hi_path, &valid_audio).unwrap();
        std::fs::write(&lo_path, &valid_audio).unwrap();
        db.upsert_offline_entry(&OfflineCacheEntry {
            video_id: "vid_hi".into(),
            title: "Instant Crush".into(),
            artist: "Daft Punk".into(),
            file_path: hi_path.to_string_lossy().into(),
            codec: AudioCodec::Opus,
            sample_rate_hz: 48_000,
            bitrate_bps: 160_000,
            size_bytes: valid_audio.len() as u64,
            pinned: true,
            last_accessed_at: String::new(),
        })
        .await
        .unwrap();
        db.upsert_offline_entry(&OfflineCacheEntry {
            video_id: "vid_lo".into(),
            title: "Instant Crush (Official Audio)".into(),
            artist: "Daft Punk • Random Access Memories".into(),
            file_path: lo_path.to_string_lossy().into(),
            codec: AudioCodec::Opus,
            sample_rate_hz: 48_000,
            bitrate_bps: 96_000,
            size_bytes: valid_audio.len() as u64,
            pinned: false,
            last_accessed_at: String::new(),
        })
        .await
        .unwrap();

        let report = mgr.audit_and_repair_cache(&db).await.expect("audit cache");
        assert_eq!(report.cleaned_part_files, 1);
        assert_eq!(report.removed_missing_entries, 1);
        assert_eq!(report.quarantined_corrupt_entries, 1);
        assert_eq!(report.deduplicated_entries, 1);
        assert_eq!(report.verified_ok_entries, 1);

        assert!(!part_file.exists());
        assert!(!corrupt_path.exists());
        assert!(!lo_path.exists());
        assert!(hi_path.exists());

        let remaining = db.list_offline_entries().await.unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].video_id, "vid_hi");

        let _ = tokio::fs::remove_dir_all(&temp_dir).await;
    }
}
