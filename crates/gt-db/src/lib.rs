mod discovery;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::str::FromStr;

use anyhow::{Context, Result};
use chrono::{DateTime, Datelike, Duration, NaiveDate, Timelike, Utc};
use gt_core::{
    AccountProfile, AlarmSourceKind, AudioCodec, LocalTrack, MediaItem, MediaKind,
    OfflineCacheEntry, PendingScrobble, RecapPeriod, RecapReport, RecentPlayStat, Shelf,
    SmartPlaylist, SmartPlaylistRule, SoundLabState, TopArtistStat, TopTrackStat, TrackAnalysis,
    TrackOverride, WakeAlarm, default_smart_playlists,
};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Row, SqlitePool};

/// Result of running SQLite `PRAGMA integrity_check` and `PRAGMA foreign_key_check`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbHealthReport {
    pub integrity_ok: bool,
    pub integrity_messages: Vec<String>,
    pub foreign_key_violations: usize,
}

/// Async SQLite database handle backing local metadata, accounts, overrides, and analytics.
#[derive(Debug, Clone)]
pub struct Database {
    pool: SqlitePool,
}

impl Database {
    /// Opens (or creates) a persistent SQLite database at `path` and runs all migrations.
    pub async fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed creating DB directory {}", parent.display()))?;
        }
        let opts = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true);

        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(opts)
            .await
            .with_context(|| format!("failed opening SQLite database at {}", path.display()))?;

        let db = Self { pool };
        db.migrate().await?;
        Ok(db)
    }

    /// Opens a persistent SQLite database with automatic integrity verification, hot `.bak`
    /// maintenance, and corruption recovery.
    ///
    /// Returns `(database, recovered_from_corruption)`:
    /// - When healthy, refreshes `<path>.bak` via atomic `VACUUM INTO` and returns `recovered = false`.
    /// - If the primary DB cannot be opened, fails migrations, or fails `PRAGMA integrity_check`,
    ///   quarantines the damaged DB + WAL/SHM sidecars as `<path>.corrupt.<epoch>`, restores from
    ///   `<path>.bak` when valid, or initializes a fresh migrated DB if no valid backup exists,
    ///   returning `recovered = true`.
    pub async fn open_with_recovery(path: &Path) -> Result<(Self, bool)> {
        let bak_path = backup_path_for(path);

        let header_valid = has_valid_sqlite_header_or_empty(path);
        if !header_valid {
            tracing::error!(
                path = %path.display(),
                "SQLite database file header is corrupted; initiating automatic recovery"
            );
        }

        if header_valid {
            if let Ok(db) = Self::open(path).await {
                match db.verify_integrity().await {
                    Ok(report) if report.integrity_ok => {
                        if let Err(err) = db.backup_to(&bak_path).await {
                            tracing::warn!(
                                path = %bak_path.display(),
                                "non-fatal SQLite hot backup skipped: {err:#}"
                            );
                        }
                        return Ok((db, false));
                    }
                    Ok(report) => {
                        tracing::error!(
                            path = %path.display(),
                            messages = ?report.integrity_messages,
                            "SQLite integrity_check failed; initiating automatic recovery"
                        );
                        db.pool.close().await;
                    }
                    Err(err) => {
                        tracing::error!(
                            path = %path.display(),
                            "SQLite integrity probe errored ({err:#}); initiating automatic recovery"
                        );
                        db.pool.close().await;
                    }
                }
            } else {
                tracing::error!(
                    path = %path.display(),
                    "failed opening SQLite database; initiating automatic recovery"
                );
            }
        }

        quarantine_corrupt_sqlite_files(path);

        if bak_path.exists() {
            if let Err(err) = std::fs::copy(&bak_path, path) {
                tracing::warn!(
                    backup = %bak_path.display(),
                    "failed copying SQLite backup into place: {err}"
                );
            } else if let Ok(restored) = Self::open(path).await {
                if let Ok(report) = restored.verify_integrity().await
                    && report.integrity_ok
                {
                    tracing::warn!(
                        path = %path.display(),
                        backup = %bak_path.display(),
                        "recovered SQLite database from healthy backup snapshot"
                    );
                    return Ok((restored, true));
                }
                restored.pool.close().await;
                remove_sqlite_file_set(path);
            } else {
                remove_sqlite_file_set(path);
            }
        }

        let fresh = Self::open(path).await.with_context(|| {
            format!("failed initializing fresh SQLite DB at {}", path.display())
        })?;
        let _ = fresh.backup_to(&bak_path).await;
        tracing::warn!(
            path = %path.display(),
            "initialized fresh SQLite database after quarantining unrecoverable file"
        );
        Ok((fresh, true))
    }

    /// Runs `PRAGMA integrity_check` and `PRAGMA foreign_key_check` against this SQLite database.
    pub async fn verify_integrity(&self) -> Result<DbHealthReport> {
        let rows = sqlx::query("PRAGMA integrity_check")
            .fetch_all(&self.pool)
            .await
            .context("PRAGMA integrity_check failed")?;
        let integrity_messages: Vec<String> =
            rows.into_iter().map(|r| r.get::<String, _>(0)).collect();
        let integrity_ok =
            integrity_messages.len() == 1 && integrity_messages[0].eq_ignore_ascii_case("ok");

        let fk_rows = sqlx::query("PRAGMA foreign_key_check")
            .fetch_all(&self.pool)
            .await
            .unwrap_or_default();

        Ok(DbHealthReport {
            integrity_ok,
            integrity_messages,
            foreign_key_violations: fk_rows.len(),
        })
    }

    /// Creates a consistent online backup at `dest` using SQLite's `VACUUM INTO` written to a
    /// temporary sibling file and atomically renamed into place.
    pub async fn backup_to(&self, dest: &Path) -> Result<()> {
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp_name = format!(
            ".{}.tmp",
            dest.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("glasstube.db.bak")
        );
        let tmp_path = dest.with_file_name(tmp_name);
        let _ = std::fs::remove_file(&tmp_path);

        let tmp_str = tmp_path.to_string_lossy().into_owned();
        sqlx::query("VACUUM INTO ?")
            .bind(&tmp_str)
            .execute(&self.pool)
            .await
            .with_context(|| format!("SQLite VACUUM INTO {} failed", tmp_path.display()))?;

        if std::fs::rename(&tmp_path, dest).is_err() {
            let _ = std::fs::remove_file(dest);
            std::fs::rename(&tmp_path, dest)
                .with_context(|| format!("failed finalizing SQLite backup {}", dest.display()))?;
        }
        Ok(())
    }

    /// Opens an isolated in-memory SQLite database for automated testing.
    pub async fn open_in_memory() -> Result<Self> {
        let opts = SqliteConnectOptions::from_str("sqlite::memory:")?.foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .context("failed opening in-memory SQLite database")?;

        let db = Self { pool };
        db.migrate().await?;
        Ok(db)
    }

    async fn migrate(&self) -> Result<()> {
        let migrator = sqlx::migrate!("./migrations");
        if let Err(err) = migrator.run(&self.pool).await {
            if matches!(err, sqlx::migrate::MigrateError::VersionMismatch(_)) {
                // Reconcile checksums if an older build applied the same SQL migration with
                // different line endings (e.g. LF vs CRLF between local and CI Windows builds).
                tracing::warn!(
                    "reconciling SQLite migration checksums after line-ending change: {err}"
                );
                for m in migrator.iter() {
                    let _ =
                        sqlx::query("UPDATE _sqlx_migrations SET checksum = ? WHERE version = ?")
                            .bind(m.checksum.as_ref())
                            .bind(m.version)
                            .execute(&self.pool)
                            .await;
                }
                migrator
                    .run(&self.pool)
                    .await
                    .context("failed running GlassTube SQLite migrations after checksum sync")?;
            } else {
                return Err(err).context("failed running GlassTube SQLite migrations");
            }
        }
        Ok(())
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Upserts a generic key/value pair into `kv_store`.
    pub async fn set_kv(&self, key: &str, value: &str) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO kv_store (key, value, updated_at)
             VALUES (?, ?, ?)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        )
        .bind(key)
        .bind(value)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Fetches a generic key/value pair from `kv_store`.
    pub async fn get_kv(&self, key: &str) -> Result<Option<String>> {
        let row = sqlx::query("SELECT value FROM kv_store WHERE key = ?")
            .bind(key)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|r| r.get::<String, _>(0)))
    }

    /// Upserts discovered Google / Brand Accounts without destructively wiping previously known
    /// non-active accounts when YouTube returns a single-account header, while keeping `is_selected`
    /// accurately synchronized.
    pub async fn save_accounts(&self, accounts: &[AccountProfile]) -> Result<()> {
        if accounts.is_empty() {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        let has_selected = accounts.iter().any(|a| a.is_selected);
        if has_selected {
            sqlx::query("UPDATE accounts SET is_selected = 0")
                .execute(&mut *tx)
                .await?;
        }
        let now = Utc::now().to_rfc3339();
        for acc in accounts {
            sqlx::query(
                "INSERT INTO accounts
                 (stable_id, name, handle, email, avatar_url, auth_user, page_id, is_brand_account, is_selected, updated_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                 ON CONFLICT(stable_id) DO UPDATE SET
                   name = CASE WHEN TRIM(excluded.name) != '' THEN excluded.name ELSE accounts.name END,
                   handle = COALESCE(excluded.handle, accounts.handle),
                   email = COALESCE(excluded.email, accounts.email),
                   avatar_url = COALESCE(excluded.avatar_url, accounts.avatar_url),
                   auth_user = excluded.auth_user,
                   page_id = excluded.page_id,
                   is_brand_account = excluded.is_brand_account,
                   is_selected = excluded.is_selected,
                   updated_at = excluded.updated_at",
            )
            .bind(acc.stable_id())
            .bind(&acc.name)
            .bind(&acc.handle)
            .bind(&acc.email)
            .bind(&acc.avatar_url)
            .bind(&acc.auth_user)
            .bind(&acc.page_id)
            .bind(i64::from(acc.is_brand_account))
            .bind(i64::from(acc.is_selected))
            .bind(&now)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Loads previously cached account profiles.
    pub async fn list_accounts(&self) -> Result<Vec<AccountProfile>> {
        let rows = sqlx::query(
            "SELECT name, handle, email, avatar_url, auth_user, page_id, is_brand_account, is_selected
             FROM accounts
             ORDER BY is_selected DESC, name ASC",
        )
        .fetch_all(&self.pool)
        .await?;

        Ok(rows
            .into_iter()
            .map(|r| AccountProfile {
                name: r.get(0),
                handle: r.get(1),
                email: r.get(2),
                avatar_url: r.get(3),
                auth_user: r.get(4),
                page_id: r.get(5),
                is_brand_account: r.get::<i64, _>(6) != 0,
                is_selected: r.get::<i64, _>(7) != 0,
            })
            .collect())
    }

    /// Clears all cached accounts (called on Sign Out).
    pub async fn clear_accounts(&self) -> Result<()> {
        sqlx::query("DELETE FROM accounts")
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Scrubs all account-scoped cached records (`accounts`, `release_radar_cache`,
    /// `discovery_hub_cache`) on explicit Sign Out so zero account state leaks between users.
    pub async fn clear_user_caches(&self) -> Result<()> {
        self.clear_accounts().await?;
        let _ = sqlx::query("DELETE FROM release_radar_cache")
            .execute(&self.pool)
            .await;
        let _ = sqlx::query("DELETE FROM discovery_hub_cache")
            .execute(&self.pool)
            .await;
        Ok(())
    }

    /// Records a search query in recent history (deduplicated, newest first).
    pub async fn record_search(&self, query: &str) -> Result<()> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO search_history (query, searched_at)
             VALUES (?, ?)
             ON CONFLICT(query) DO UPDATE SET searched_at = excluded.searched_at",
        )
        .bind(trimmed)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Returns the most recent search queries.
    pub async fn recent_searches(&self, limit: i64) -> Result<Vec<String>> {
        let rows =
            sqlx::query("SELECT query FROM search_history ORDER BY searched_at DESC LIMIT ?")
                .bind(limit)
                .fetch_all(&self.pool)
                .await?;
        Ok(rows.into_iter().map(|r| r.get(0)).collect())
    }

    /// Logs a played track into local SQLite `listening_history` for local analytics & recap.
    pub async fn record_listen(
        &self,
        video_id: &str,
        title: &str,
        artist: &str,
        album: Option<&str>,
        duration_ms: Option<u64>,
        played_ms: u64,
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO listening_history
             (video_id, title, artist, album, duration_ms, played_ms, played_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(video_id)
        .bind(title)
        .bind(artist)
        .bind(album)
        .bind(duration_ms.map(|d| d as i64))
        .bind(played_ms as i64)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Saves user-edited synced LRC lyrics for a track locally.
    pub async fn save_custom_lyrics(&self, video_id: &str, lrc_text: &str) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO custom_lyrics (video_id, lrc_text, updated_at)
             VALUES (?, ?, ?)
             ON CONFLICT(video_id) DO UPDATE SET lrc_text = excluded.lrc_text, updated_at = excluded.updated_at",
        )
        .bind(video_id)
        .bind(lrc_text)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Loads user-edited custom LRC lyrics for a track if saved locally.
    pub async fn get_custom_lyrics(&self, video_id: &str) -> Result<Option<String>> {
        let row = sqlx::query("SELECT lrc_text FROM custom_lyrics WHERE video_id = ?")
            .bind(video_id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|r| r.get::<String, _>(0)))
    }

    /// Saves per-track overrides (start/end trim, volume offset, EQ preset, speed, reverb).
    pub async fn save_track_override(&self, ov: &TrackOverride) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO track_overrides
             (video_id, custom_title, custom_artist, trim_start_ms, trim_end_ms, volume_db, eq_preset, speed, reverb, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(video_id) DO UPDATE SET
                custom_title = excluded.custom_title,
                custom_artist = excluded.custom_artist,
                trim_start_ms = excluded.trim_start_ms,
                trim_end_ms = excluded.trim_end_ms,
                volume_db = excluded.volume_db,
                eq_preset = excluded.eq_preset,
                speed = excluded.speed,
                reverb = excluded.reverb,
                updated_at = excluded.updated_at",
        )
        .bind(&ov.video_id)
        .bind(&ov.custom_title)
        .bind(&ov.custom_artist)
        .bind(ov.trim_start_ms.map(|v| v as i64))
        .bind(ov.trim_end_ms.map(|v| v as i64))
        .bind(ov.volume_db.map(f64::from))
        .bind(&ov.eq_preset)
        .bind(ov.speed.map(f64::from))
        .bind(ov.reverb.map(f64::from))
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Loads per-track overrides for `video_id`, if any.
    pub async fn get_track_override(&self, video_id: &str) -> Result<Option<TrackOverride>> {
        let row = sqlx::query(
            "SELECT video_id, custom_title, custom_artist, trim_start_ms, trim_end_ms, volume_db, eq_preset, speed, reverb
             FROM track_overrides WHERE video_id = ?",
        )
        .bind(video_id)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.map(|r| TrackOverride {
            video_id: r.get(0),
            custom_title: r.get(1),
            custom_artist: r.get(2),
            trim_start_ms: r.get::<Option<i64>, _>(3).map(|v| v.max(0) as u64),
            trim_end_ms: r.get::<Option<i64>, _>(4).map(|v| v.max(0) as u64),
            volume_db: r.get::<Option<f64>, _>(5).map(|v| v as f32),
            eq_preset: r.get(6),
            speed: r.get::<Option<f64>, _>(7).map(|v| v as f32),
            reverb: r.get::<Option<f64>, _>(8).map(|v| v as f32),
        }))
    }

    /// Deletes saved per-track overrides for `video_id`.
    pub async fn delete_track_override(&self, video_id: &str) -> Result<()> {
        sqlx::query("DELETE FROM track_overrides WHERE video_id = ?")
            .bind(video_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    // --- Milestone 6: Local Hi-Res Library, Offline Cache & Smart Playlists ---

    /// Replaces the indexed local tracks catalog after a folder scan.
    pub async fn replace_local_tracks(&self, tracks: &[LocalTrack]) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM local_tracks")
            .execute(&mut *tx)
            .await?;
        for t in tracks {
            sqlx::query(
                "INSERT INTO local_tracks
                 (path, title, artist, album, duration_ms, codec, sample_rate_hz, bit_depth, bitrate_kbps, channels, file_size_bytes, is_lossless, modified_epoch)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&t.path)
            .bind(&t.title)
            .bind(&t.artist)
            .bind(&t.album)
            .bind(t.duration_ms as i64)
            .bind(codec_to_str(t.codec))
            .bind(t.sample_rate_hz as i64)
            .bind(t.bit_depth.map(i64::from))
            .bind(t.bitrate_kbps.map(i64::from))
            .bind(i64::from(t.channels))
            .bind(t.file_size_bytes as i64)
            .bind(i64::from(t.is_lossless))
            .bind(t.modified_epoch)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Upserts a single local track (e.g., when dropped onto the window).
    pub async fn upsert_local_track(&self, t: &LocalTrack) -> Result<()> {
        sqlx::query(
            "INSERT INTO local_tracks
             (path, title, artist, album, duration_ms, codec, sample_rate_hz, bit_depth, bitrate_kbps, channels, file_size_bytes, is_lossless, modified_epoch)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(path) DO UPDATE SET
                title = excluded.title,
                artist = excluded.artist,
                album = excluded.album,
                duration_ms = excluded.duration_ms,
                codec = excluded.codec,
                sample_rate_hz = excluded.sample_rate_hz,
                bit_depth = excluded.bit_depth,
                bitrate_kbps = excluded.bitrate_kbps,
                channels = excluded.channels,
                file_size_bytes = excluded.file_size_bytes,
                is_lossless = excluded.is_lossless,
                modified_epoch = excluded.modified_epoch",
        )
        .bind(&t.path)
        .bind(&t.title)
        .bind(&t.artist)
        .bind(&t.album)
        .bind(t.duration_ms as i64)
        .bind(codec_to_str(t.codec))
        .bind(t.sample_rate_hz as i64)
        .bind(t.bit_depth.map(i64::from))
        .bind(t.bitrate_kbps.map(i64::from))
        .bind(i64::from(t.channels))
        .bind(t.file_size_bytes as i64)
        .bind(i64::from(t.is_lossless))
        .bind(t.modified_epoch)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Returns all locally indexed audio files (lossless Hi-Res first, then artist/title).
    pub async fn list_local_tracks(&self) -> Result<Vec<LocalTrack>> {
        let rows = sqlx::query(
            "SELECT path, title, artist, album, duration_ms, codec, sample_rate_hz, bit_depth, bitrate_kbps, channels, file_size_bytes, is_lossless, modified_epoch
             FROM local_tracks
             ORDER BY is_lossless DESC, artist ASC, title ASC",
        )
        .fetch_all(&self.pool)
        .await?;

        Ok(rows
            .into_iter()
            .map(|r| LocalTrack {
                path: r.get(0),
                title: r.get(1),
                artist: r.get(2),
                album: r.get(3),
                duration_ms: r.get::<i64, _>(4).max(0) as u64,
                codec: str_to_codec(&r.get::<String, _>(5)),
                sample_rate_hz: r.get::<i64, _>(6).max(8000) as u32,
                bit_depth: r.get::<Option<i64>, _>(7).map(|v| v as u16),
                bitrate_kbps: r.get::<Option<i64>, _>(8).map(|v| v as u32),
                channels: r.get::<i64, _>(9).max(1) as u16,
                file_size_bytes: r.get::<i64, _>(10).max(0) as u64,
                is_lossless: r.get::<i64, _>(11) != 0,
                modified_epoch: r.get(12),
            })
            .collect())
    }

    /// Upserts an offline-cached audio stream record.
    pub async fn upsert_offline_entry(&self, entry: &OfflineCacheEntry) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO offline_cache
             (video_id, title, artist, file_path, codec, sample_rate_hz, bitrate_bps, size_bytes, pinned, last_accessed_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(video_id) DO UPDATE SET
                title = excluded.title,
                artist = excluded.artist,
                file_path = excluded.file_path,
                codec = excluded.codec,
                sample_rate_hz = excluded.sample_rate_hz,
                bitrate_bps = excluded.bitrate_bps,
                size_bytes = excluded.size_bytes,
                pinned = MAX(offline_cache.pinned, excluded.pinned),
                last_accessed_at = excluded.last_accessed_at",
        )
        .bind(&entry.video_id)
        .bind(&entry.title)
        .bind(&entry.artist)
        .bind(&entry.file_path)
        .bind(codec_to_str(entry.codec))
        .bind(entry.sample_rate_hz as i64)
        .bind(entry.bitrate_bps as i64)
        .bind(entry.size_bytes as i64)
        .bind(i64::from(entry.pinned))
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn get_offline_entry(&self, video_id: &str) -> Result<Option<OfflineCacheEntry>> {
        let row = sqlx::query(
            "SELECT video_id, title, artist, file_path, codec, sample_rate_hz, bitrate_bps, size_bytes, pinned, last_accessed_at
             FROM offline_cache WHERE video_id = ?",
        )
        .bind(video_id)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.map(|r| OfflineCacheEntry {
            video_id: r.get(0),
            title: r.get(1),
            artist: r.get(2),
            file_path: r.get(3),
            codec: str_to_codec(&r.get::<String, _>(4)),
            sample_rate_hz: r.get::<i64, _>(5).max(8000) as u32,
            bitrate_bps: r.get::<i64, _>(6).max(0) as u32,
            size_bytes: r.get::<i64, _>(7).max(0) as u64,
            pinned: r.get::<i64, _>(8) != 0,
            last_accessed_at: r.get(9),
        }))
    }

    pub async fn touch_offline_entry(&self, video_id: &str) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        sqlx::query("UPDATE offline_cache SET last_accessed_at = ? WHERE video_id = ?")
            .bind(now)
            .bind(video_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn list_offline_entries(&self) -> Result<Vec<OfflineCacheEntry>> {
        let rows = sqlx::query(
            "SELECT video_id, title, artist, file_path, codec, sample_rate_hz, bitrate_bps, size_bytes, pinned, last_accessed_at
             FROM offline_cache
             ORDER BY pinned DESC, last_accessed_at DESC",
        )
        .fetch_all(&self.pool)
        .await?;

        Ok(rows
            .into_iter()
            .map(|r| OfflineCacheEntry {
                video_id: r.get(0),
                title: r.get(1),
                artist: r.get(2),
                file_path: r.get(3),
                codec: str_to_codec(&r.get::<String, _>(4)),
                sample_rate_hz: r.get::<i64, _>(5).max(8000) as u32,
                bitrate_bps: r.get::<i64, _>(6).max(0) as u32,
                size_bytes: r.get::<i64, _>(7).max(0) as u64,
                pinned: r.get::<i64, _>(8) != 0,
                last_accessed_at: r.get(9),
            })
            .collect())
    }

    pub async fn delete_offline_entry(&self, video_id: &str) -> Result<Option<String>> {
        let existing = self.get_offline_entry(video_id).await?;
        sqlx::query("DELETE FROM offline_cache WHERE video_id = ?")
            .bind(video_id)
            .execute(&self.pool)
            .await?;
        Ok(existing.map(|e| e.file_path))
    }

    pub async fn save_smart_playlist(
        &self,
        id: &str,
        name: &str,
        rules: &[SmartPlaylistRule],
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        let json = serde_json::to_string(rules)?;
        sqlx::query(
            "INSERT INTO smart_playlists (id, name, rules_json, updated_at)
             VALUES (?, ?, ?, ?)
             ON CONFLICT(id) DO UPDATE SET name = excluded.name, rules_json = excluded.rules_json, updated_at = excluded.updated_at",
        )
        .bind(id)
        .bind(name)
        .bind(json)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn delete_smart_playlist(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM smart_playlists WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Evaluates built-in + custom Smart Playlists live against `local_tracks` and `listening_history`.
    pub async fn evaluate_smart_playlists(&self) -> Result<Vec<SmartPlaylist>> {
        let mut playlists = default_smart_playlists();

        let custom_rows = sqlx::query(
            "SELECT id, name, rules_json FROM smart_playlists ORDER BY updated_at DESC",
        )
        .fetch_all(&self.pool)
        .await?;
        for r in custom_rows {
            let id: String = r.get(0);
            let name: String = r.get(1);
            let raw_rules: String = r.get(2);
            if let Ok(rules) = serde_json::from_str::<Vec<SmartPlaylistRule>>(&raw_rules) {
                playlists.push(SmartPlaylist {
                    id,
                    name,
                    rules,
                    matched_items: Vec::new(),
                });
            }
        }

        let local_tracks = self.list_local_tracks().await?;

        for pl in &mut playlists {
            let uses_history = pl.rules.iter().any(|r| {
                matches!(
                    r,
                    SmartPlaylistRule::PlayedWithinDays(_) | SmartPlaylistRule::MinPlayCount(_)
                )
            });

            if uses_history {
                pl.matched_items = self.eval_history_rules(&pl.rules).await?;
            } else {
                pl.matched_items = local_tracks
                    .iter()
                    .filter(|t| matches_local_rules(t, &pl.rules))
                    .map(LocalTrack::to_media_item)
                    .collect();
            }
        }

        Ok(playlists)
    }

    async fn eval_history_rules(&self, rules: &[SmartPlaylistRule]) -> Result<Vec<MediaItem>> {
        let mut min_days: Option<u32> = None;
        let mut min_plays: u32 = 1;
        let mut artist_filter: Option<String> = None;
        let mut title_filter: Option<String> = None;

        for rule in rules {
            match rule {
                SmartPlaylistRule::PlayedWithinDays(d) => min_days = Some(*d),
                SmartPlaylistRule::MinPlayCount(n) => min_plays = min_plays.max(*n),
                SmartPlaylistRule::ArtistContains(s) => {
                    artist_filter = Some(s.to_ascii_lowercase())
                }
                SmartPlaylistRule::TitleContains(s) => title_filter = Some(s.to_ascii_lowercase()),
                _ => {}
            }
        }

        let since_iso = min_days
            .map(|d| (Utc::now() - Duration::days(i64::from(d))).to_rfc3339())
            .unwrap_or_else(|| "1970-01-01T00:00:00Z".into());

        let rows = sqlx::query(
            "SELECT video_id, title, artist, COUNT(*) as plays
             FROM listening_history
             WHERE played_at >= ?
             GROUP BY video_id
             HAVING plays >= ?
             ORDER BY plays DESC, MAX(played_at) DESC
             LIMIT 100",
        )
        .bind(since_iso)
        .bind(i64::from(min_plays))
        .fetch_all(&self.pool)
        .await?;

        let mut items = Vec::new();
        for r in rows {
            let vid: String = r.get(0);
            let title: String = r.get(1);
            let artist: String = r.get(2);
            let plays: i64 = r.get(3);

            if let Some(af) = &artist_filter
                && !artist.to_ascii_lowercase().contains(af)
            {
                continue;
            }
            if let Some(tf) = &title_filter
                && !title.to_ascii_lowercase().contains(tf)
            {
                continue;
            }

            let thumb = (!vid.starts_with("local:"))
                .then(|| format!("https://i.ytimg.com/vi/{vid}/hqdefault.jpg"));
            items.push(MediaItem {
                kind: MediaKind::Song,
                title,
                subtitle: format!("{artist} • {plays} plays"),
                video_id: Some(vid),
                thumbnail_url: thumb,
                ..Default::default()
            });
        }
        Ok(items)
    }

    // --- Milestone 7: Offline Scrobble Retry Queue & Always-On Local Recap ---

    #[allow(clippy::too_many_arguments)]
    pub async fn enqueue_scrobble(
        &self,
        service: &str,
        artist: &str,
        title: &str,
        album: Option<&str>,
        duration_secs: Option<u32>,
        played_at_unix: i64,
        last_error: Option<&str>,
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO scrobble_queue (service, artist, title, album, duration_secs, played_at_unix, attempts, last_error)
             VALUES (?, ?, ?, ?, ?, ?, 1, ?)",
        )
        .bind(service)
        .bind(artist)
        .bind(title)
        .bind(album)
        .bind(duration_secs.map(i64::from))
        .bind(played_at_unix)
        .bind(last_error)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn list_pending_scrobbles(&self, limit: u32) -> Result<Vec<PendingScrobble>> {
        let rows = sqlx::query(
            "SELECT id, service, artist, title, album, duration_secs, played_at_unix, attempts, last_error
             FROM scrobble_queue
             ORDER BY played_at_unix ASC
             LIMIT ?",
        )
        .bind(i64::from(limit))
        .fetch_all(&self.pool)
        .await?;

        Ok(rows
            .into_iter()
            .map(|r| PendingScrobble {
                id: r.get(0),
                service: r.get(1),
                artist: r.get(2),
                title: r.get(3),
                album: r.get(4),
                duration_secs: r.get::<Option<i64>, _>(5).map(|v| v.max(0) as u32),
                played_at_unix: r.get(6),
                attempts: r.get::<i64, _>(7).max(0) as u32,
                last_error: r.get(8),
            })
            .collect())
    }

    pub async fn delete_scrobble(&self, id: i64) -> Result<()> {
        sqlx::query("DELETE FROM scrobble_queue WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn mark_scrobble_attempt(&self, id: i64, error: &str) -> Result<()> {
        sqlx::query(
            "UPDATE scrobble_queue SET attempts = attempts + 1, last_error = ? WHERE id = ?",
        )
        .bind(error)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn pending_scrobble_count(&self) -> Result<usize> {
        let row = sqlx::query("SELECT COUNT(*) FROM scrobble_queue")
            .fetch_one(&self.pool)
            .await?;
        Ok(row.get::<i64, _>(0).max(0) as usize)
    }

    /// Computes Always-On Local Recap listening analytics directly from `listening_history`.
    pub async fn compute_recap(&self, period: RecapPeriod) -> Result<RecapReport> {
        let cutoff = period
            .days()
            .map(|days| (Utc::now() - Duration::days(days)).to_rfc3339());

        let rows = if let Some(since) = cutoff {
            sqlx::query(
                "SELECT video_id, title, artist, duration_ms, played_ms, played_at
                 FROM listening_history
                 WHERE played_at >= ?
                 ORDER BY played_at ASC",
            )
            .bind(since)
            .fetch_all(&self.pool)
            .await?
        } else {
            sqlx::query(
                "SELECT video_id, title, artist, duration_ms, played_ms, played_at
                 FROM listening_history
                 ORDER BY played_at ASC",
            )
            .fetch_all(&self.pool)
            .await?
        };

        #[derive(Default)]
        struct ArtistAgg {
            display_name: String,
            plays: u64,
            secs: u64,
            vids: HashSet<String>,
            per_track: HashMap<String, (String, u64)>,
        }
        let pct_u8 = |num: u64, den: u64| -> u8 {
            num.saturating_mul(100)
                .checked_div(den)
                .unwrap_or(0)
                .min(100) as u8
        };

        let mut total_plays: u64 = 0;
        let mut total_ms: u64 = 0;
        let mut unique_tracks: HashSet<String> = HashSet::new();
        let mut unique_artists: HashSet<String> = HashSet::new();
        let mut artist_agg: HashMap<String, ArtistAgg> = HashMap::new();
        // video_id -> (title, artist, plays, secs, last_played_at)
        let mut track_agg: HashMap<String, (String, String, u64, u64, String)> = HashMap::new();
        let mut recent_plays: Vec<RecentPlayStat> = Vec::new();
        let mut hour_distribution = [0u32; 24];
        let mut weekday_distribution = [0u32; 7];
        let mut active_days: BTreeSet<NaiveDate> = BTreeSet::new();

        for r in rows {
            let video_id: String = r.get(0);
            let title: String = r.get(1);
            let raw_artist: String = r.get(2);
            let duration_ms: Option<i64> = r.get(3);
            let played_ms: i64 = r.get(4);
            let played_at: String = r.get(5);

            // Use played_ms if meaningful, otherwise fall back to duration_ms (capped sensibly).
            let effective_ms = if played_ms > 1_000 {
                played_ms as u64
            } else {
                duration_ms.unwrap_or(180_000).clamp(0, 3_600_000) as u64
            };
            let effective_secs = effective_ms / 1000;

            let artist = raw_artist
                .split(['•', '·'])
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Unknown Artist")
                .to_string();
            let artist_key = artist.to_ascii_lowercase();

            total_plays += 1;
            total_ms += effective_ms;
            unique_tracks.insert(video_id.clone());
            unique_artists.insert(artist_key.clone());

            let a = artist_agg.entry(artist_key).or_insert_with(|| ArtistAgg {
                display_name: artist.clone(),
                ..Default::default()
            });
            a.plays += 1;
            a.secs += effective_secs;
            a.vids.insert(video_id.clone());
            let at = a
                .per_track
                .entry(video_id.clone())
                .or_insert_with(|| (title.clone(), 0));
            at.1 += 1;

            let t = track_agg
                .entry(video_id.clone())
                .or_insert_with(|| (title.clone(), artist.clone(), 0, 0, played_at.clone()));
            t.2 += 1;
            t.3 += effective_secs;
            t.4 = played_at.clone();

            recent_plays.push(RecentPlayStat {
                video_id,
                title,
                artist,
                played_at: played_at.clone(),
                duration_secs: effective_secs,
            });

            if let Ok(dt) = DateTime::parse_from_rfc3339(&played_at) {
                let local = dt.with_timezone(&chrono::Local);
                hour_distribution[local.hour() as usize % 24] += 1;
                weekday_distribution[local.weekday().num_days_from_monday() as usize % 7] += 1;
                active_days.insert(local.date_naive());
            }
        }

        let total_secs = total_ms / 1000;

        let mut top_artists: Vec<TopArtistStat> = artist_agg
            .into_values()
            .map(|agg| {
                let top_song = agg.per_track.into_iter().max_by(|a, b| a.1.1.cmp(&b.1.1));
                let share_percent = if total_secs > 0 {
                    pct_u8(agg.secs, total_secs)
                } else {
                    pct_u8(agg.plays, total_plays)
                };
                TopArtistStat {
                    artist: agg.display_name,
                    play_count: agg.plays,
                    total_secs: agg.secs,
                    unique_tracks: agg.vids.len() as u64,
                    top_track_video_id: top_song.as_ref().map(|(vid, _)| vid.clone()),
                    top_track_title: top_song.map(|(_, (t, _))| t),
                    share_percent,
                }
            })
            .collect();
        top_artists.sort_by(|a, b| {
            b.play_count
                .cmp(&a.play_count)
                .then_with(|| b.total_secs.cmp(&a.total_secs))
        });
        top_artists.truncate(15);

        let mut top_tracks: Vec<TopTrackStat> = track_agg
            .into_iter()
            .map(
                |(video_id, (title, artist, play_count, track_secs, last_played_at))| {
                    let share_percent = pct_u8(play_count, total_plays);
                    TopTrackStat {
                        video_id,
                        title,
                        artist,
                        play_count,
                        total_secs: track_secs,
                        last_played_at: Some(last_played_at),
                        share_percent,
                    }
                },
            )
            .collect();
        top_tracks.sort_by(|a, b| {
            b.play_count
                .cmp(&a.play_count)
                .then_with(|| b.total_secs.cmp(&a.total_secs))
        });
        top_tracks.truncate(15);

        recent_plays.reverse();
        recent_plays.truncate(12);

        let (current_streak_days, longest_streak_days) = compute_streaks(&active_days);
        let active_days_count = active_days.len() as u32;
        let avg_daily_mins = (total_secs / 60)
            .checked_div(u64::from(active_days_count))
            .unwrap_or(0);
        let peak_hour = hour_distribution
            .iter()
            .enumerate()
            .filter(|(_, c)| **c > 0)
            .max_by_key(|(_, c)| **c)
            .map(|(h, _)| h as u8);
        let peak_weekday = weekday_distribution
            .iter()
            .enumerate()
            .filter(|(_, c)| **c > 0)
            .max_by_key(|(_, c)| **c)
            .map(|(d, _)| d as u8);
        let discovery_percent = pct_u8(unique_tracks.len() as u64, total_plays);
        let listening_persona =
            classify_listening_persona(total_plays, peak_hour, discovery_percent);

        Ok(RecapReport {
            period,
            total_plays,
            total_secs,
            unique_tracks: unique_tracks.len() as u64,
            unique_artists: unique_artists.len() as u64,
            current_streak_days,
            longest_streak_days,
            active_days_count,
            avg_daily_mins,
            peak_hour,
            peak_weekday,
            discovery_percent,
            listening_persona,
            top_artists,
            top_tracks,
            recent_plays,
            hour_distribution,
            weekday_distribution,
        })
    }
}

fn classify_listening_persona(
    total_plays: u64,
    peak_hour: Option<u8>,
    discovery_percent: u8,
) -> String {
    if total_plays == 0 {
        return "Ready to Listen".to_string();
    }
    let time_vibe = match peak_hour.unwrap_or(14) {
        0..=4 | 22..=23 => "Night Owl",
        5..=10 => "Morning Ritualist",
        11..=16 => "Afternoon Groover",
        17..=21 => "Golden-Hour Listener",
        _ => "Sound Seeker",
    };
    let style = if discovery_percent >= 75 {
        "Explorer"
    } else if discovery_percent <= 35 {
        "Heavy Repeater"
    } else {
        "Curator"
    };
    format!("{time_vibe} · {style}")
}

fn compute_streaks(days: &BTreeSet<NaiveDate>) -> (u32, u32) {
    if days.is_empty() {
        return (0, 0);
    }
    let mut longest: u32 = 0;
    let mut run: u32 = 0;
    let mut prev: Option<NaiveDate> = None;

    for &day in days {
        if let Some(p) = prev
            && day.signed_duration_since(p).num_days() == 1
        {
            run += 1;
        } else {
            run = 1;
        }
        longest = longest.max(run);
        prev = Some(day);
    }

    // Current streak counts backwards from today (or yesterday if not played yet today).
    let today = chrono::Local::now().date_naive();
    let mut cursor = if days.contains(&today) {
        today
    } else if days.contains(&(today - Duration::days(1))) {
        today - Duration::days(1)
    } else {
        return (0, longest);
    };

    let mut current: u32 = 0;
    while days.contains(&cursor) {
        current += 1;
        cursor -= Duration::days(1);
    }
    (current, longest)
}

fn matches_local_rules(t: &LocalTrack, rules: &[SmartPlaylistRule]) -> bool {
    rules.iter().all(|rule| match rule {
        SmartPlaylistRule::LosslessOnly => t.is_lossless,
        SmartPlaylistRule::MinSampleRateHz(sr) => t.sample_rate_hz >= *sr,
        SmartPlaylistRule::ArtistContains(q) => t
            .artist
            .to_ascii_lowercase()
            .contains(&q.to_ascii_lowercase()),
        SmartPlaylistRule::TitleContains(q) => t
            .title
            .to_ascii_lowercase()
            .contains(&q.to_ascii_lowercase()),
        SmartPlaylistRule::PlayedWithinDays(_) | SmartPlaylistRule::MinPlayCount(_) => true,
    })
}

fn codec_to_str(c: AudioCodec) -> &'static str {
    match c {
        AudioCodec::Aac => "aac",
        AudioCodec::Opus => "opus",
        AudioCodec::Flac => "flac",
        AudioCodec::Alac => "alac",
        AudioCodec::Mp3 => "mp3",
        AudioCodec::Vorbis => "vorbis",
        AudioCodec::Pcm => "pcm",
        AudioCodec::Unknown => "unknown",
    }
}

fn str_to_codec(s: &str) -> AudioCodec {
    match s {
        "aac" => AudioCodec::Aac,
        "opus" => AudioCodec::Opus,
        "flac" => AudioCodec::Flac,
        "alac" => AudioCodec::Alac,
        "mp3" => AudioCodec::Mp3,
        "vorbis" => AudioCodec::Vorbis,
        "pcm" => AudioCodec::Pcm,
        _ => AudioCodec::Unknown,
    }
}

impl Database {
    /// Saves the active `SoundLabState` (EQ, AutoEq, bass, crossfeed, reverb, speed/pitch, silence skip)
    /// keyed by audio output device name (or `"System Default"`).
    pub async fn save_device_sound_profile(
        &self,
        device_name: &str,
        state: &SoundLabState,
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        let json = serde_json::to_string(state)?;
        sqlx::query(
            "INSERT INTO device_sound_profiles (device_name, profile_json, updated_at)
             VALUES (?, ?, ?)
             ON CONFLICT(device_name) DO UPDATE SET
               profile_json = excluded.profile_json,
               updated_at = excluded.updated_at",
        )
        .bind(device_name)
        .bind(json)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Loads a previously saved per-device `SoundLabState` profile, if present.
    pub async fn load_device_sound_profile(
        &self,
        device_name: &str,
    ) -> Result<Option<SoundLabState>> {
        let row =
            sqlx::query("SELECT profile_json FROM device_sound_profiles WHERE device_name = ?")
                .bind(device_name)
                .fetch_optional(&self.pool)
                .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let raw: String = row.get(0);
        let mut state: SoundLabState = serde_json::from_str(&raw)?;
        state.sanitize();
        Ok(Some(state))
    }

    /// Persists exact resume position for long-form podcasts or DJ mixes.
    pub async fn save_resume_position(
        &self,
        video_id: &str,
        position_ms: u64,
        duration_ms: u64,
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO resume_positions (video_id, position_ms, duration_ms, updated_at)
             VALUES (?, ?, ?, ?)
             ON CONFLICT(video_id) DO UPDATE SET
               position_ms = excluded.position_ms,
               duration_ms = excluded.duration_ms,
               updated_at = excluded.updated_at",
        )
        .bind(video_id)
        .bind(position_ms as i64)
        .bind(duration_ms as i64)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Returns `(position_ms, duration_ms)` if a saved resume marker exists for `video_id`.
    pub async fn load_resume_position(&self, video_id: &str) -> Result<Option<(u64, u64)>> {
        let row =
            sqlx::query("SELECT position_ms, duration_ms FROM resume_positions WHERE video_id = ?")
                .bind(video_id)
                .fetch_optional(&self.pool)
                .await?;
        Ok(row.map(|r| {
            (
                r.get::<i64, _>(0).max(0) as u64,
                r.get::<i64, _>(1).max(0) as u64,
            )
        }))
    }

    /// Clears a saved resume marker once the episode/mix finishes.
    pub async fn clear_resume_position(&self, video_id: &str) -> Result<()> {
        sqlx::query("DELETE FROM resume_positions WHERE video_id = ?")
            .bind(video_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Caches computed BPM & Camelot musical key analysis for instant Auto-DJ Harmonic Queue Sort.
    pub async fn save_track_analysis(
        &self,
        video_id: &str,
        analysis: &TrackAnalysis,
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO track_analyses (video_id, bpm, camelot_key, musical_key, energy, updated_at)
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT(video_id) DO UPDATE SET
               bpm = excluded.bpm,
               camelot_key = excluded.camelot_key,
               musical_key = excluded.musical_key,
               energy = excluded.energy,
               updated_at = excluded.updated_at",
        )
        .bind(video_id)
        .bind(analysis.bpm.map(f64::from))
        .bind(&analysis.camelot_key)
        .bind(&analysis.musical_key)
        .bind(f64::from(analysis.energy))
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Loads cached musical analyses for a set of track IDs.
    pub async fn load_track_analyses(
        &self,
        video_ids: &[String],
    ) -> Result<HashMap<String, TrackAnalysis>> {
        let mut out = HashMap::new();
        for vid in video_ids {
            let row = sqlx::query(
                "SELECT bpm, camelot_key, musical_key, energy FROM track_analyses WHERE video_id = ?",
            )
            .bind(vid)
            .fetch_optional(&self.pool)
            .await?;
            if let Some(r) = row {
                let bpm: Option<f64> = r.get(0);
                let camelot_key: Option<String> = r.get(1);
                let musical_key: Option<String> = r.get(2);
                let energy: f64 = r.get(3);
                out.insert(
                    vid.clone(),
                    TrackAnalysis {
                        bpm: bpm.map(|v| v as f32),
                        camelot_key,
                        musical_key,
                        energy: energy as f32,
                    },
                );
            }
        }
        Ok(out)
    }

    /// Saves the computed Artist Release Radar shelf in SQLite with the current Unix epoch timestamp.
    pub async fn save_release_radar(&self, shelf: &Shelf) -> Result<()> {
        let now_epoch = Utc::now().timestamp();
        let json = serde_json::to_string(shelf)?;
        sqlx::query(
            "INSERT INTO release_radar_cache (id, payload_json, fetched_at_epoch)
             VALUES (1, ?, ?)
             ON CONFLICT(id) DO UPDATE SET
               payload_json = excluded.payload_json,
               fetched_at_epoch = excluded.fetched_at_epoch",
        )
        .bind(json)
        .bind(now_epoch)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Returns the cached Release Radar shelf if present and fresher than `max_age_secs`.
    pub async fn load_release_radar(&self, max_age_secs: i64) -> Result<Option<Shelf>> {
        let row = sqlx::query(
            "SELECT payload_json, fetched_at_epoch FROM release_radar_cache WHERE id = 1",
        )
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let fetched_at: i64 = row.get(1);
        let age = Utc::now().timestamp().saturating_sub(fetched_at);
        if age > max_age_secs {
            return Ok(None);
        }
        let raw: String = row.get(0);
        let shelf: Shelf = serde_json::from_str(&raw)?;
        Ok(Some(shelf))
    }

    /// Returns the user's most-listened artist names from local `listening_history` (deduplicated).
    pub async fn top_listened_artists(&self, limit: usize) -> Result<Vec<String>> {
        let rows = sqlx::query(
            "SELECT artist, COUNT(*) AS plays
             FROM listening_history
             WHERE artist IS NOT NULL AND TRIM(artist) != ''
             GROUP BY artist
             ORDER BY plays DESC
             LIMIT ?",
        )
        .bind((limit * 3) as i64)
        .fetch_all(&self.pool)
        .await?;

        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for r in rows {
            let raw: String = r.get(0);
            let primary = raw
                .split(['•', '·', ','])
                .map(str::trim)
                .find(|s| !s.is_empty() && !s.eq_ignore_ascii_case("song"))
                .unwrap_or("")
                .to_string();
            let key = primary.to_ascii_lowercase();
            if !key.is_empty() && seen.insert(key) {
                out.push(primary);
                if out.len() >= limit {
                    break;
                }
            }
        }
        Ok(out)
    }

    // --- Milestone 18: Wake-Up Alarms ---

    /// Lists all saved Wake-Up Alarms ordered by local clock time (`hour`, `minute`).
    pub async fn list_alarms(&self) -> Result<Vec<WakeAlarm>> {
        let rows = sqlx::query(
            "SELECT id, label, enabled, hour, minute, days_mask, source_kind, source_id,
                    source_title, fade_in_secs, target_volume, shuffle
             FROM wake_alarms
             ORDER BY hour ASC, minute ASC, id ASC",
        )
        .fetch_all(&self.pool)
        .await?;

        Ok(rows
            .into_iter()
            .map(|r| WakeAlarm {
                id: r.get(0),
                label: r.get(1),
                enabled: r.get::<i64, _>(2) != 0,
                hour: (r.get::<i64, _>(3).clamp(0, 23)) as u8,
                minute: (r.get::<i64, _>(4).clamp(0, 59)) as u8,
                days_mask: (r.get::<i64, _>(5) & 0x7F) as u8,
                source_kind: AlarmSourceKind::from_db_str(&r.get::<String, _>(6)),
                source_id: r.get(7),
                source_title: r.get(8),
                fade_in_secs: (r.get::<i64, _>(9).clamp(5, 300)) as u16,
                target_volume: (r.get::<f64, _>(10) as f32).clamp(0.10, 1.0),
                shuffle: r.get::<i64, _>(11) != 0,
            })
            .collect())
    }

    /// Inserts a new Wake-Up Alarm (when `alarm.id <= 0`) or updates an existing alarm, returning its ID.
    pub async fn upsert_alarm(&self, alarm: &WakeAlarm) -> Result<i64> {
        let now = Utc::now().timestamp();
        let label = if alarm.label.trim().is_empty() {
            "Wake-Up Alarm"
        } else {
            alarm.label.trim()
        };
        let hour = i64::from(alarm.hour.min(23));
        let minute = i64::from(alarm.minute.min(59));
        let days_mask = i64::from(alarm.days_mask & 0x7F);
        let fade_in_secs = i64::from(alarm.fade_in_secs.clamp(5, 300));
        let target_vol = f64::from(alarm.target_volume.clamp(0.10, 1.0));

        if alarm.id > 0 {
            sqlx::query(
                "UPDATE wake_alarms
                 SET label = ?, enabled = ?, hour = ?, minute = ?, days_mask = ?,
                     source_kind = ?, source_id = ?, source_title = ?,
                     fade_in_secs = ?, target_volume = ?, shuffle = ?, updated_at = ?
                 WHERE id = ?",
            )
            .bind(label)
            .bind(i64::from(alarm.enabled))
            .bind(hour)
            .bind(minute)
            .bind(days_mask)
            .bind(alarm.source_kind.as_db_str())
            .bind(alarm.source_id.trim())
            .bind(alarm.source_title.trim())
            .bind(fade_in_secs)
            .bind(target_vol)
            .bind(i64::from(alarm.shuffle))
            .bind(now)
            .bind(alarm.id)
            .execute(&self.pool)
            .await?;
            Ok(alarm.id)
        } else {
            let res = sqlx::query(
                "INSERT INTO wake_alarms
                    (label, enabled, hour, minute, days_mask, source_kind, source_id,
                     source_title, fade_in_secs, target_volume, shuffle, updated_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(label)
            .bind(i64::from(alarm.enabled))
            .bind(hour)
            .bind(minute)
            .bind(days_mask)
            .bind(alarm.source_kind.as_db_str())
            .bind(alarm.source_id.trim())
            .bind(alarm.source_title.trim())
            .bind(fade_in_secs)
            .bind(target_vol)
            .bind(i64::from(alarm.shuffle))
            .bind(now)
            .execute(&self.pool)
            .await?;
            Ok(res.last_insert_rowid())
        }
    }

    /// Toggles an existing Wake-Up Alarm on or off.
    pub async fn set_alarm_enabled(&self, id: i64, enabled: bool) -> Result<()> {
        let now = Utc::now().timestamp();
        sqlx::query("UPDATE wake_alarms SET enabled = ?, updated_at = ? WHERE id = ?")
            .bind(i64::from(enabled))
            .bind(now)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Deletes a saved Wake-Up Alarm by ID.
    pub async fn delete_alarm(&self, id: i64) -> Result<()> {
        sqlx::query("DELETE FROM wake_alarms WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

fn has_valid_sqlite_header_or_empty(db_path: &Path) -> bool {
    use std::io::Read;
    let Ok(meta) = std::fs::metadata(db_path) else {
        return true; // file does not exist yet
    };
    if meta.len() == 0 {
        return true;
    }
    if meta.len() < 16 {
        return false;
    }
    let Ok(mut f) = std::fs::File::open(db_path) else {
        return false;
    };
    let mut header = [0u8; 16];
    f.read_exact(&mut header).is_ok() && &header == b"SQLite format 3\0"
}

fn backup_path_for(db_path: &Path) -> std::path::PathBuf {
    let mut os = db_path.as_os_str().to_os_string();
    os.push(".bak");
    std::path::PathBuf::from(os)
}

fn sidecar_path_for(db_path: &Path, suffix: &str) -> std::path::PathBuf {
    let mut os = db_path.as_os_str().to_os_string();
    os.push(suffix);
    std::path::PathBuf::from(os)
}

fn quarantine_corrupt_sqlite_files(db_path: &Path) {
    let stamp = Utc::now().timestamp();
    let quarantine_suffix = format!(".corrupt.{stamp}");
    for suffix in ["", "-wal", "-shm"] {
        let src = if suffix.is_empty() {
            db_path.to_path_buf()
        } else {
            sidecar_path_for(db_path, suffix)
        };
        if src.exists() {
            let dst = sidecar_path_for(&src, &quarantine_suffix);
            if std::fs::rename(&src, &dst).is_err() {
                let _ = std::fs::copy(&src, &dst);
                let _ = std::fs::remove_file(&src);
            }
        }
    }
}

fn remove_sqlite_file_set(db_path: &Path) {
    for suffix in ["", "-wal", "-shm"] {
        let p = if suffix.is_empty() {
            db_path.to_path_buf()
        } else {
            sidecar_path_for(db_path, suffix)
        };
        let _ = std::fs::remove_file(&p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn accounts_kv_and_search_history_roundtrip() {
        let db = Database::open_in_memory().await.expect("open memory db");

        db.set_kv("onboarding_done", "true").await.expect("set kv");
        assert_eq!(
            db.get_kv("onboarding_done")
                .await
                .expect("get kv")
                .as_deref(),
            Some("true")
        );

        let accounts = vec![
            AccountProfile {
                name: "Primary Listener".into(),
                handle: Some("@primary".into()),
                email: None,
                avatar_url: Some("https://example.com/a.jpg".into()),
                auth_user: "0".into(),
                page_id: None,
                is_brand_account: false,
                is_selected: true,
            },
            AccountProfile {
                name: "Synthwave Brand".into(),
                handle: Some("@synthbrand".into()),
                email: None,
                avatar_url: None,
                auth_user: "0".into(),
                page_id: Some("1029384756".into()),
                is_brand_account: true,
                is_selected: false,
            },
        ];

        db.save_accounts(&accounts).await.expect("save accounts");
        let loaded = db.list_accounts().await.expect("list accounts");
        assert_eq!(loaded.len(), 2);
        assert!(loaded[0].is_selected);
        assert_eq!(loaded[0].name, "Primary Listener");
        assert!(loaded[1].is_brand_account);

        db.record_search("daft punk").await.expect("search 1");
        db.record_search("nujabes").await.expect("search 2");
        let searches = db.recent_searches(10).await.expect("recent searches");
        assert_eq!(searches.len(), 2);
        assert!(searches.contains(&"daft punk".to_string()));
        assert!(searches.contains(&"nujabes".to_string()));
    }

    #[tokio::test]
    async fn recap_and_scrobble_queue_roundtrip() {
        let db = Database::open_in_memory().await.expect("open memory db");

        db.record_listen(
            "vidA",
            "Aruarian Dance",
            "Nujabes • Modal Soul",
            Some("Modal Soul"),
            Some(250_000),
            240_000,
        )
        .await
        .expect("play 1");
        db.record_listen(
            "vidA",
            "Aruarian Dance",
            "Nujabes",
            Some("Modal Soul"),
            Some(250_000),
            245_000,
        )
        .await
        .expect("play 2");
        db.record_listen(
            "vidB",
            "Instant Crush",
            "Daft Punk",
            Some("RAM"),
            Some(337_000),
            330_000,
        )
        .await
        .expect("play 3");

        let report = db
            .compute_recap(RecapPeriod::AllTime)
            .await
            .expect("compute recap");
        assert_eq!(report.total_plays, 3);
        assert_eq!(report.unique_tracks, 2);
        assert_eq!(report.unique_artists, 2);
        assert_eq!(report.current_streak_days, 1);
        assert_eq!(report.top_artists[0].artist, "Nujabes");
        assert_eq!(report.top_artists[0].play_count, 2);
        assert_eq!(report.top_tracks[0].video_id, "vidA");

        db.enqueue_scrobble(
            "lastfm",
            "Nujabes",
            "Aruarian Dance",
            Some("Modal Soul"),
            Some(250),
            1_700_000_000,
            Some("offline"),
        )
        .await
        .expect("enqueue");
        assert_eq!(db.pending_scrobble_count().await.expect("count"), 1);
        let pending = db.list_pending_scrobbles(10).await.expect("list");
        assert_eq!(pending.len(), 1);
        db.delete_scrobble(pending[0].id).await.expect("delete");
        assert_eq!(db.pending_scrobble_count().await.expect("count 0"), 0);
    }

    #[tokio::test]
    async fn milestone11_device_profiles_resume_and_analyses_roundtrip() {
        let db = Database::open_in_memory().await.expect("open memory db");

        let profile = SoundLabState {
            eq_enabled: true,
            bass_boost_db: 4.5,
            pitch_semitones: -2.0,
            preserve_pitch: true,
            skip_silence: true,
            active_eq_preset: Some("Sony WH-1000XM5".into()),
            ..Default::default()
        };

        db.save_device_sound_profile("Headphones (Sony WH-1000XM5)", &profile)
            .await
            .expect("save device profile");
        let loaded = db
            .load_device_sound_profile("Headphones (Sony WH-1000XM5)")
            .await
            .expect("load device profile")
            .expect("profile present");
        assert!(loaded.eq_enabled);
        assert_eq!(loaded.active_eq_preset.as_deref(), Some("Sony WH-1000XM5"));
        assert!((loaded.pitch_semitones + 2.0).abs() < 1e-4);
        assert!(loaded.preserve_pitch);
        assert!(loaded.skip_silence);

        db.save_resume_position("mix_01", 1_425_000, 3_600_000)
            .await
            .expect("save resume");
        assert_eq!(
            db.load_resume_position("mix_01")
                .await
                .expect("load resume"),
            Some((1_425_000, 3_600_000))
        );
        db.clear_resume_position("mix_01").await.expect("clear");
        assert_eq!(
            db.load_resume_position("mix_01").await.expect("cleared"),
            None
        );

        let analysis = TrackAnalysis {
            bpm: Some(126.0),
            camelot_key: Some("8A".into()),
            musical_key: Some("A Minor".into()),
            energy: 0.72,
        };
        db.save_track_analysis("track_dj_1", &analysis)
            .await
            .expect("save analysis");
        let map = db
            .load_track_analyses(&["track_dj_1".to_string(), "missing".to_string()])
            .await
            .expect("load analyses");
        assert_eq!(map.len(), 1);
        assert_eq!(map["track_dj_1"].camelot_key.as_deref(), Some("8A"));

        // Milestone 12: Release Radar cache & top listened artists
        let radar_shelf = Shelf {
            title: "New Releases from Your Artists".into(),
            strapline: Some("RELEASE RADAR".into()),
            layout: gt_core::ShelfLayout::Carousel,
            items: vec![MediaItem {
                kind: MediaKind::Album,
                title: "Echoes of Glass".into(),
                subtitle: "Nujabes • Album • 2026".into(),
                browse_id: Some("MPREb_echoes".into()),
                ..Default::default()
            }],
            more_browse_id: None,
            more_browse_params: None,
        };
        db.save_release_radar(&radar_shelf)
            .await
            .expect("save radar");
        let cached = db
            .load_release_radar(21_600)
            .await
            .expect("load radar")
            .expect("radar cached");
        assert_eq!(cached.items.len(), 1);
        assert_eq!(cached.items[0].title, "Echoes of Glass");

        db.record_listen(
            "v1",
            "Song 1",
            "Daft Punk • RAM",
            None,
            Some(200_000),
            180_000,
        )
        .await
        .expect("listen");
        let artists = db.top_listened_artists(5).await.expect("top artists");
        assert_eq!(artists, vec!["Daft Punk".to_string()]);
    }

    #[tokio::test]
    async fn milestone18_wake_alarms_crud_roundtrip() {
        let db = Database::open_in_memory().await.expect("in-memory db");
        assert!(db.list_alarms().await.expect("empty").is_empty());

        let mut alarm = WakeAlarm {
            id: 0,
            label: "Weekday Coffee".into(),
            enabled: true,
            hour: 6,
            minute: 45,
            days_mask: 0b001_1111,
            source_kind: AlarmSourceKind::Playlist,
            source_id: "VLPL_MORNING".into(),
            source_title: "Morning Acoustic".into(),
            fade_in_secs: 60,
            target_volume: 0.75,
            shuffle: true,
        };
        let id = db.upsert_alarm(&alarm).await.expect("insert alarm");
        assert!(id > 0);

        let list = db.list_alarms().await.expect("list alarms");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, id);
        assert_eq!(list[0].time_string(), "06:45");
        assert_eq!(list[0].days_summary(), "Weekdays");
        assert!(list[0].matches_local_time(6, 45, 0)); // Monday
        assert!(!list[0].matches_local_time(6, 45, 6)); // Sunday

        db.set_alarm_enabled(id, false).await.expect("disable");
        let disabled = db.list_alarms().await.expect("list after disable");
        assert!(!disabled[0].enabled);

        alarm.id = id;
        alarm.hour = 8;
        alarm.minute = 15;
        alarm.enabled = true;
        db.upsert_alarm(&alarm).await.expect("update alarm");
        let updated = db.list_alarms().await.expect("list after update");
        assert_eq!(updated[0].time_string(), "08:15");

        db.delete_alarm(id).await.expect("delete alarm");
        assert!(db.list_alarms().await.expect("after delete").is_empty());
    }

    #[tokio::test]
    async fn reconciles_migration_checksum_mismatch_from_line_ending_drift() {
        let db = Database::open_in_memory().await.expect("open db");
        // Simulate a migration previously applied with CRLF vs LF checksum drift.
        sqlx::query("UPDATE _sqlx_migrations SET checksum = X'DEADBEEF' WHERE version = 1")
            .execute(db.pool())
            .await
            .expect("corrupt checksum");
        // Re-running migrate() must automatically reconcile and succeed cleanly.
        db.migrate().await.expect("reconcile migration checksums");
    }

    #[tokio::test]
    async fn milestone24_database_integrity_backup_and_corruption_recovery() {
        let temp_dir = std::env::temp_dir().join(format!(
            "gt_db_recovery_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let source_db_path = temp_dir.join("source.db");
        let db_path = temp_dir.join("glasstube.db");
        let bak_path = backup_path_for(&db_path);

        // 1. Open healthy DB, populate data, verify integrity, and write an online hot backup
        //    at `glasstube.db.bak`.
        let (db, recovered) = Database::open_with_recovery(&source_db_path)
            .await
            .expect("open fresh db");
        assert!(!recovered);
        db.set_kv("favorite_genre", "Synthwave").await.unwrap();
        db.record_listen(
            "vid_rec",
            "Midnight City",
            "M83",
            None,
            Some(240_000),
            200_000,
        )
        .await
        .unwrap();
        let health = db.verify_integrity().await.unwrap();
        assert!(health.integrity_ok);
        assert_eq!(health.foreign_key_violations, 0);

        db.backup_to(&bak_path).await.expect("hot backup");
        assert!(bak_path.exists());
        db.pool().close().await;
        drop(db);

        // 2. Simulate power-loss / disk corruption on `glasstube.db` with a valid `.bak` alongside it.
        std::fs::write(
            &db_path,
            [0xDEu8, 0xAD, 0xBE, 0xEF, 0x00, 0xFF, 0x13, 0x37].repeat(512),
        )
        .unwrap();

        // 3. Opening via open_with_recovery must quarantine the corrupt DB, restore from .bak,
        //    and preserve all committed rows!
        let (restored, was_recovered) = Database::open_with_recovery(&db_path)
            .await
            .expect("recover from backup");
        assert!(was_recovered);
        assert_eq!(
            restored.get_kv("favorite_genre").await.unwrap().as_deref(),
            Some("Synthwave")
        );
        let top_artists = restored.top_listened_artists(5).await.unwrap();
        assert_eq!(top_artists, vec!["M83".to_string()]);
        assert!(restored.verify_integrity().await.unwrap().integrity_ok);

        // Quarantined .corrupt.* artifact should exist for forensic inspection.
        let has_quarantined = std::fs::read_dir(&temp_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().contains(".corrupt."));
        assert!(has_quarantined, "expected quarantined .corrupt.* DB file");
        restored.pool().close().await;
        drop(restored);

        // 4. Corrupt DB with NO backup -> must quarantine and cleanly re-initialize a fresh DB.
        let no_bak_db_path = temp_dir.join("unrecoverable.db");
        std::fs::write(&no_bak_db_path, b"not a valid sqlite database at all").unwrap();
        let (fresh, was_recovered_fresh) = Database::open_with_recovery(&no_bak_db_path)
            .await
            .expect("recover fresh db");
        assert!(was_recovered_fresh);
        assert!(fresh.verify_integrity().await.unwrap().integrity_ok);
        assert_eq!(fresh.get_kv("favorite_genre").await.unwrap(), None);
        fresh.pool().close().await;
        drop(fresh);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
