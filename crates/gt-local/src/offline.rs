use std::path::PathBuf;

use anyhow::{Context, Result};
use gt_core::{OfflineCacheEntry, OfflineCacheStats, ResolvedStream};
use gt_db::Database;
use tracing::{debug, info};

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
        // Already cached on disk? Just update pinned status & access time!
        if let Ok(Some(mut existing)) = db.get_offline_entry(&stream.video_id).await
            && std::path::Path::new(&existing.file_path).exists()
        {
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
        let safe_id: String = stream
            .video_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        let file_path = self.cache_dir.join(format!("{safe_id}.{ext}"));

        let bytes = self
            .http
            .get(&stream.url)
            .header(
                reqwest::header::USER_AGENT,
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/133.0.0.0 Safari/537.36",
            )
            .send()
            .await
            .context("offline cache download request failed")?
            .error_for_status()?
            .bytes()
            .await?;

        let size_bytes = bytes.len() as u64;
        let tmp_path = file_path.with_extension("part");
        tokio::fs::write(&tmp_path, &bytes).await?;
        if tokio::fs::rename(&tmp_path, &file_path).await.is_err() {
            let _ = tokio::fs::remove_file(&file_path).await;
            tokio::fs::rename(&tmp_path, &file_path).await?;
        }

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
            kb = size_bytes / 1024,
            pinned,
            "cached audio track locally"
        );
        Ok(entry)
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
        let entries = db.list_offline_entries().await?;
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
