use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gt_audio::{AudioEngine, EngineCommand, EngineEvent};
use gt_core::{
    AppEvent, AudioQuality, AudioTelemetry, AuthSession, AutoMixMode, LyricsDocument, MediaItem,
    MediaMode, PlaybackSnapshot, PlaybackStatus, PlaylistIntelligenceConfig,
    PlaylistIntelligencePreview, QueueItem, QueueState, RepeatMode, SoundLabState, SponsorSegment,
    TrackOverride, VideoFramePayload, VideoVariant,
};
use gt_db::Database;
use gt_dsp::{
    IntelligenceTrackInput, parse_apo_profile, plan_playlist_intelligence, sort_harmonic_indices,
};
use gt_innertube::InnerTubeClient;
use gt_local::{
    OfflineCacheManager, cache_entry_to_resolved_stream, find_local_lossless_match,
    local_track_to_resolved_stream, probe_local_file, scan_folders,
};
use gt_lyrics::{
    active_skip_target, fetch_dislike_stats, fetch_lyrics_for_track, fetch_sponsor_segments,
    parse_chapters_from_description, parse_lrc, plain_text_to_document,
};
use gt_output::list_output_devices;
use gt_resolver::CompositeResolver;
use gt_ui::SharedWaker;
use gt_video::{VideoSession, is_ffmpeg_available, resolve_video_variants};
use rand::Rng;
use rand::seq::SliceRandom;
use tracing::{info, warn};

/// Internal async messages returned by background track-enrichment tasks (SponsorBlock, Video variants).
pub enum EnrichmentUpdate {
    SponsorSegments {
        video_id: String,
        segments: Vec<SponsorSegment>,
    },
    VideoVariants {
        video_id: String,
        variants: Vec<VideoVariant>,
    },
    VideoFrame(VideoFramePayload),
    DeviceProfileLoaded {
        device_name: String,
        state: SoundLabState,
    },
    AutoDjOrderReady {
        anchor_queue_id: Option<u64>,
        ordered_queue_ids: Vec<u64>,
        analyzed_count: usize,
    },
    PlaylistIntelligenceReady {
        preview: PlaylistIntelligencePreview,
        apply: bool,
    },
    LyricsLoaded(LyricsDocument),
}

/// Coordinates the playback queue, stream resolution, gapless preloading,
/// YouTube Music radio tuning chips, sleep timer, SponsorBlock auto-skip,
/// synced music videos, and listening history logging.
pub struct PlaybackController {
    pub queue: QueueState,
    pub quality: AudioQuality,
    pub active_device: Option<String>,
    pub last_snapshot: PlaybackSnapshot,
    pub last_telemetry: AudioTelemetry,
    pub current_lyrics: Option<LyricsDocument>,
    pub volume: f32,
    pub sponsorblock_enabled: bool,
    pub hybrid_flac_matching: bool,
    pub predictive_precache: bool,
    pub auto_switch_device_eq: bool,
    pub sound_lab: SoundLabState,
    /// Per-pair automatic transition plan `(from_queue_id, to_queue_id) -> (AutoMixMode, seconds)`
    /// populated by Advanced Playlist Intelligence.
    planned_transitions: HashMap<(u64, u64), (AutoMixMode, u8)>,
    /// Tracks whether the active video already received an automatic 403/410 fallback re-resolution.
    retried_edge_video_id: Option<String>,
    last_resume_save: Instant,
    media_mode: MediaMode,
    preferred_video_height: Option<u32>,
    ffmpeg_available: bool,
    sponsor_segments: Vec<SponsorSegment>,
    skipped_segment_uuids: HashSet<String>,
    video_variants: Vec<VideoVariant>,
    video_session: Option<VideoSession>,
    next_queue_id: u64,
    sleep_deadline: Option<Instant>,
    radio_playlist_id: Option<String>,
    radio_continuation: Option<String>,
    http: reqwest::Client,
    resolver: Arc<CompositeResolver>,
    innertube: Arc<InnerTubeClient>,
    offline_cache: Arc<OfflineCacheManager>,
    engine: AudioEngine,
    db: Option<Arc<Database>>,
    radio_tx: tokio::sync::mpsc::UnboundedSender<gt_core::WatchPlaylist>,
    enrich_tx: tokio::sync::mpsc::UnboundedSender<EnrichmentUpdate>,
    event_tx: mpsc::Sender<AppEvent>,
    waker: SharedWaker,
}

/// Background receivers owned by the runtime event loop alongside `PlaybackController`.
pub struct PlaybackChannels {
    pub engine_rx: mpsc::Receiver<EngineEvent>,
    pub radio_rx: tokio::sync::mpsc::UnboundedReceiver<gt_core::WatchPlaylist>,
    pub enrich_rx: tokio::sync::mpsc::UnboundedReceiver<EnrichmentUpdate>,
}

impl PlaybackController {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        http: reqwest::Client,
        rt_handle: tokio::runtime::Handle,
        innertube: Arc<InnerTubeClient>,
        db: Option<Arc<Database>>,
        offline_cache_dir: std::path::PathBuf,
        offline_quota_mb: u64,
        hybrid_flac_matching: bool,
        predictive_precache: bool,
        initial_volume: f32,
        initial_quality: AudioQuality,
        sponsorblock_enabled: bool,
        initial_bit_perfect: bool,
        event_tx: mpsc::Sender<AppEvent>,
        waker: SharedWaker,
    ) -> anyhow::Result<(Self, PlaybackChannels)> {
        let (eng_tx, engine_rx) = mpsc::channel::<EngineEvent>();
        let (radio_tx, radio_rx) = tokio::sync::mpsc::unbounded_channel();
        let (enrich_tx, enrich_rx) = tokio::sync::mpsc::unbounded_channel();
        let initial_sound_lab = SoundLabState {
            bit_perfect: initial_bit_perfect,
            ..Default::default()
        };
        let engine = AudioEngine::start(
            http.clone(),
            rt_handle,
            initial_volume,
            initial_sound_lab.clone(),
            eng_tx,
        )?;
        let resolver = Arc::new(CompositeResolver::new(http.clone()));
        let offline_cache = Arc::new(OfflineCacheManager::new(
            http.clone(),
            offline_cache_dir,
            offline_quota_mb,
        ));
        let ffmpeg_available = is_ffmpeg_available();

        let ctrl = Self {
            queue: QueueState {
                autoplay: true,
                ..Default::default()
            },
            quality: initial_quality,
            active_device: None,
            last_snapshot: PlaybackSnapshot::default(),
            last_telemetry: AudioTelemetry::default(),
            current_lyrics: None,
            volume: initial_volume.clamp(0.0, 1.0),
            sponsorblock_enabled,
            hybrid_flac_matching,
            predictive_precache,
            auto_switch_device_eq: true,
            sound_lab: initial_sound_lab,
            planned_transitions: HashMap::new(),
            retried_edge_video_id: None,
            last_resume_save: Instant::now(),
            media_mode: MediaMode::Audio,
            preferred_video_height: Some(720),
            ffmpeg_available,
            sponsor_segments: Vec::new(),
            skipped_segment_uuids: HashSet::new(),
            video_variants: Vec::new(),
            video_session: None,
            next_queue_id: 1,
            sleep_deadline: None,
            radio_playlist_id: None,
            radio_continuation: None,
            http,
            resolver,
            innertube,
            offline_cache,
            engine,
            db,
            radio_tx,
            enrich_tx,
            event_tx,
            waker,
        };
        Ok((
            ctrl,
            PlaybackChannels {
                engine_rx,
                radio_rx,
                enrich_rx,
            },
        ))
    }

    fn alloc_item(&mut self, item: MediaItem) -> QueueItem {
        let id = self.next_queue_id;
        self.next_queue_id += 1;
        QueueItem { queue_id: id, item }
    }

    fn emit(&self, event: AppEvent) {
        let _ = self.event_tx.send(event);
        if let Some(w) = self.waker.lock().as_ref() {
            w.wake();
        }
    }

    fn emit_queue(&self) {
        self.emit(AppEvent::QueueUpdated(self.queue.clone()));
    }

    pub fn invalidate_resolver_cache(&self) {
        self.resolver.clear_cache();
    }

    pub fn set_quality(&mut self, quality: AudioQuality) {
        self.quality = quality;
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
        self.engine.send(EngineCommand::SetVolume(self.volume));
    }

    pub fn toggle_mute(&mut self) {
        let next = !self.last_snapshot.muted;
        self.last_snapshot.muted = next;
        self.engine.send(EngineCommand::SetMuted(next));
    }

    pub fn seek_to_ms(&mut self, ms: u64) {
        self.engine.send(EngineCommand::SeekMs(ms));
        if self.media_mode == MediaMode::Video {
            self.restart_video_at(ms);
        }
    }

    pub fn current_snapshot(&self) -> &PlaybackSnapshot {
        &self.last_snapshot
    }

    pub fn resolver_diagnostics(&self) -> gt_resolver::ResolverDiagnosticsSnapshot {
        self.resolver.diagnostics_snapshot()
    }

    pub fn offline_quota_bytes(&self) -> u64 {
        self.offline_cache.quota_bytes()
    }

    pub fn current_media_item(&self) -> Option<&MediaItem> {
        self.queue.current_item().map(|q| &q.item)
    }

    pub fn set_playing(&mut self, playing: bool, session: Option<&AuthSession>) {
        match (playing, self.last_snapshot.status) {
            (true, PlaybackStatus::Paused) => {
                self.engine.send(EngineCommand::Resume);
            }
            (true, PlaybackStatus::Idle) => {
                if self.queue.current_index.is_some() {
                    self.start_current_track(session);
                }
            }
            (false, PlaybackStatus::Playing | PlaybackStatus::Buffering) => {
                self.engine.send(EngineCommand::Pause);
            }
            _ => {}
        }
    }

    pub fn stop_playback(&mut self) {
        self.engine.send(EngineCommand::Stop);
        self.video_session = None;
    }

    pub fn set_sponsorblock_enabled(&mut self, enabled: bool) {
        self.sponsorblock_enabled = enabled;
    }

    pub fn set_hybrid_flac_matching(&mut self, enabled: bool) {
        self.hybrid_flac_matching = enabled;
    }

    /// Scans local folders in a blocking worker, updates SQLite `local_tracks`, and notifies UI.
    pub fn scan_local_folders(&self, folders: Vec<String>) {
        let db = self.db.clone();
        let tx = self.event_tx.clone();
        let waker = Arc::clone(&self.waker);
        tokio::spawn(async move {
            let paths: Vec<std::path::PathBuf> =
                folders.into_iter().map(std::path::PathBuf::from).collect();
            let tracks = tokio::task::spawn_blocking(move || scan_folders(&paths))
                .await
                .unwrap_or_default();
            let count = tracks.len();
            if let Some(db) = db {
                let _ = db.replace_local_tracks(&tracks).await;
                if let Ok(pls) = db.evaluate_smart_playlists().await {
                    let _ = tx.send(AppEvent::SmartPlaylistsLoaded(pls));
                }
            }
            let _ = tx.send(AppEvent::LocalLibraryLoaded {
                tracks,
                scanning: false,
            });
            let _ = tx.send(AppEvent::Toast {
                message: format!("Indexed {count} local audio files."),
                is_error: false,
            });
            if let Some(w) = waker.lock().as_ref() {
                w.wake();
            }
        });
    }

    pub fn load_local_library(&self) {
        let Some(db) = self.db.clone() else { return };
        let tx = self.event_tx.clone();
        let waker = Arc::clone(&self.waker);
        tokio::spawn(async move {
            if let Ok(tracks) = db.list_local_tracks().await {
                let _ = tx.send(AppEvent::LocalLibraryLoaded {
                    tracks,
                    scanning: false,
                });
                if let Some(w) = waker.lock().as_ref() {
                    w.wake();
                }
            }
        });
    }

    pub fn play_dropped_local_file(&mut self, path: String, session: Option<&AuthSession>) {
        let Some(local_track) = probe_local_file(std::path::Path::new(&path)) else {
            self.emit(AppEvent::Toast {
                message: format!("Could not read audio tags from {path}"),
                is_error: true,
            });
            return;
        };
        let item = local_track.to_media_item();
        if let Some(db) = self.db.clone() {
            let track_clone = local_track.clone();
            let tx = self.event_tx.clone();
            let waker = Arc::clone(&self.waker);
            tokio::spawn(async move {
                let _ = db.upsert_local_track(&track_clone).await;
                if let Ok(tracks) = db.list_local_tracks().await {
                    let _ = tx.send(AppEvent::LocalLibraryLoaded {
                        tracks,
                        scanning: false,
                    });
                    if let Some(w) = waker.lock().as_ref() {
                        w.wake();
                    }
                }
            });
        }
        self.play_single_track(item, session);
    }

    pub fn cache_track_offline(&self, item: MediaItem, session: Option<&AuthSession>) {
        let Some(vid) = item.video_id.clone() else {
            return;
        };
        if vid.starts_with("local:") {
            return;
        }
        let Some(db) = self.db.clone() else { return };
        let resolver = Arc::clone(&self.resolver);
        let cache = Arc::clone(&self.offline_cache);
        let quality = self.quality;
        let session_owned = session.cloned();
        let tx = self.event_tx.clone();
        let waker = Arc::clone(&self.waker);

        tokio::spawn(async move {
            match resolver
                .resolve(&vid, quality, session_owned.as_ref(), false)
                .await
            {
                Ok(stream) => {
                    match cache
                        .cache_stream_with_artwork(
                            &db,
                            &stream,
                            &item.title,
                            &item.subtitle,
                            item.thumbnail_url.as_deref(),
                            true,
                        )
                        .await
                    {
                        Ok(_) => {
                            if let Ok((entries, stats)) = cache.stats(&db).await {
                                let _ = tx.send(AppEvent::OfflineCacheLoaded { entries, stats });
                            }
                            let _ = tx.send(AppEvent::Toast {
                                message: format!("Saved \"{}\" for offline playback.", item.title),
                                is_error: false,
                            });
                        }
                        Err(err) => {
                            warn!(
                                video_id = %vid,
                                title = %item.title,
                                "offline download failed: {err:#}"
                            );
                            let _ = tx.send(AppEvent::Toast {
                                message: format!("Offline download failed: {err}"),
                                is_error: true,
                            });
                        }
                    }
                }
                Err(err) => {
                    let _ = tx.send(AppEvent::Toast {
                        message: format!("Could not resolve track for offline cache: {err}"),
                        is_error: true,
                    });
                }
            }
            if let Some(w) = waker.lock().as_ref() {
                w.wake();
            }
        });
    }

    pub fn cache_playlist_offline(&self, items: Vec<MediaItem>, session: Option<&AuthSession>) {
        let playable: Vec<MediaItem> = items
            .into_iter()
            .filter(|i| {
                i.video_id
                    .as_deref()
                    .is_some_and(|v| !v.starts_with("local:"))
            })
            .take(50)
            .collect();
        if playable.is_empty() {
            return;
        }
        let Some(db) = self.db.clone() else { return };
        let resolver = Arc::clone(&self.resolver);
        let cache = Arc::clone(&self.offline_cache);
        let quality = self.quality;
        let session_owned = session.cloned();
        let tx = self.event_tx.clone();
        let waker = Arc::clone(&self.waker);

        let total = playable.len();
        self.emit(AppEvent::Toast {
            message: format!("Caching {total} tracks for offline playback…"),
            is_error: false,
        });

        tokio::spawn(async move {
            let mut ok_count = 0usize;
            for item in playable {
                let Some(vid) = item.video_id.clone() else {
                    continue;
                };
                if let Ok(stream) = resolver
                    .resolve(&vid, quality, session_owned.as_ref(), false)
                    .await
                    && cache
                        .cache_stream_with_artwork(
                            &db,
                            &stream,
                            &item.title,
                            &item.subtitle,
                            item.thumbnail_url.as_deref(),
                            true,
                        )
                        .await
                        .is_ok()
                {
                    ok_count += 1;
                }
            }
            if let Ok((entries, stats)) = cache.stats(&db).await {
                let _ = tx.send(AppEvent::OfflineCacheLoaded { entries, stats });
            }
            let _ = tx.send(AppEvent::Toast {
                message: format!("Cached {ok_count}/{total} tracks offline."),
                is_error: false,
            });
            if let Some(w) = waker.lock().as_ref() {
                w.wake();
            }
        });
    }

    pub fn load_offline_cache(&self) {
        let Some(db) = self.db.clone() else { return };
        let cache = Arc::clone(&self.offline_cache);
        let tx = self.event_tx.clone();
        let waker = Arc::clone(&self.waker);
        tokio::spawn(async move {
            if let Ok(report) = cache.audit_and_repair_cache(&db).await
                && report.total_repaired() > 0
            {
                let _ = tx.send(AppEvent::Toast {
                    message: format!(
                        "Offline cache self-healed ({} issue{} cleaned).",
                        report.total_repaired(),
                        if report.total_repaired() == 1 {
                            ""
                        } else {
                            "s"
                        }
                    ),
                    is_error: false,
                });
            }
            if let Ok((entries, stats)) = cache.stats(&db).await {
                let _ = tx.send(AppEvent::OfflineCacheLoaded { entries, stats });
                if let Some(w) = waker.lock().as_ref() {
                    w.wake();
                }
            }
        });
    }

    pub fn remove_offline_entry(&self, video_id: String) {
        let Some(db) = self.db.clone() else { return };
        let cache = Arc::clone(&self.offline_cache);
        let tx = self.event_tx.clone();
        let waker = Arc::clone(&self.waker);
        tokio::spawn(async move {
            if let Ok(Some(path)) = db.delete_offline_entry(&video_id).await {
                let _ = tokio::fs::remove_file(path).await;
            }
            if let Ok((entries, stats)) = cache.stats(&db).await {
                let _ = tx.send(AppEvent::OfflineCacheLoaded { entries, stats });
                if let Some(w) = waker.lock().as_ref() {
                    w.wake();
                }
            }
        });
    }

    pub fn clear_unpinned_offline_cache(&self) {
        let Some(db) = self.db.clone() else { return };
        let cache = Arc::clone(&self.offline_cache);
        let tx = self.event_tx.clone();
        let waker = Arc::clone(&self.waker);
        tokio::spawn(async move {
            let removed = cache.clear_unpinned(&db).await.unwrap_or(0);
            if let Ok((entries, stats)) = cache.stats(&db).await {
                let _ = tx.send(AppEvent::OfflineCacheLoaded { entries, stats });
            }
            let _ = tx.send(AppEvent::Toast {
                message: format!("Cleared {removed} unpinned cached tracks."),
                is_error: false,
            });
            if let Some(w) = waker.lock().as_ref() {
                w.wake();
            }
        });
    }

    pub fn load_smart_playlists(&self) {
        let Some(db) = self.db.clone() else { return };
        let tx = self.event_tx.clone();
        let waker = Arc::clone(&self.waker);
        tokio::spawn(async move {
            if let Ok(playlists) = db.evaluate_smart_playlists().await {
                let _ = tx.send(AppEvent::SmartPlaylistsLoaded(playlists));
                if let Some(w) = waker.lock().as_ref() {
                    w.wake();
                }
            }
        });
    }

    pub fn create_smart_playlist(&self, name: String, rules: Vec<gt_core::SmartPlaylistRule>) {
        let Some(db) = self.db.clone() else { return };
        let tx = self.event_tx.clone();
        let waker = Arc::clone(&self.waker);
        tokio::spawn(async move {
            let id = format!("custom_{}", chrono::Utc::now().timestamp_millis());
            if db.save_smart_playlist(&id, &name, &rules).await.is_ok()
                && let Ok(playlists) = db.evaluate_smart_playlists().await
            {
                let _ = tx.send(AppEvent::SmartPlaylistsLoaded(playlists));
                let _ = tx.send(AppEvent::Toast {
                    message: format!("Created Smart Playlist \"{name}\"."),
                    is_error: false,
                });
                if let Some(w) = waker.lock().as_ref() {
                    w.wake();
                }
            }
        });
    }

    pub fn delete_smart_playlist(&self, id: String) {
        let Some(db) = self.db.clone() else { return };
        let tx = self.event_tx.clone();
        let waker = Arc::clone(&self.waker);
        tokio::spawn(async move {
            let _ = db.delete_smart_playlist(&id).await;
            if let Ok(playlists) = db.evaluate_smart_playlists().await {
                let _ = tx.send(AppEvent::SmartPlaylistsLoaded(playlists));
                if let Some(w) = waker.lock().as_ref() {
                    w.wake();
                }
            }
        });
    }

    /// Restores the last saved Sound Lab state (EQ, Live FX, Smooth Crossfade) from SQLite on startup.
    pub async fn load_startup_sound_lab(&mut self) {
        if let Some(db) = &self.db
            && let Ok(Some(mut saved)) = db.load_device_sound_profile("System Default").await
        {
            saved.sanitize();
            // Respect the user's explicit config.toml bit_perfect setting if they haven't enabled EQ/FX,
            // otherwise let active EQ/FX stay audible as saved.
            if saved.has_active_dsp() {
                saved.bit_perfect = false;
            }
            self.sound_lab = saved.clone();
            self.engine
                .send(EngineCommand::UpdateSoundLab(saved.clone()));
            self.emit(AppEvent::SoundLabUpdated(saved));
        } else {
            // Emit initial default Sound Lab (with Smooth Crossfade enabled) so UI & engine stay synced.
            let initial = self.sound_lab.clone();
            self.engine
                .send(EngineCommand::UpdateSoundLab(initial.clone()));
            self.emit(AppEvent::SoundLabUpdated(initial));
        }
    }

    pub fn update_sound_lab(&mut self, mut state: SoundLabState) {
        state.sanitize();
        self.sound_lab = state.clone();
        self.engine
            .send(EngineCommand::UpdateSoundLab(state.clone()));

        if let Some(db) = self.db.clone() {
            let dev_key = self
                .active_device
                .clone()
                .unwrap_or_else(|| "System Default".to_string());
            let save_device = self.auto_switch_device_eq && dev_key != "System Default";
            tokio::spawn(async move {
                let _ = db.save_device_sound_profile("System Default", &state).await;
                if save_device {
                    let _ = db.save_device_sound_profile(&dev_key, &state).await;
                }
            });
        }
    }

    pub fn set_ab_loop(&mut self, start_ms: Option<u64>, end_ms: Option<u64>) {
        self.engine
            .send(EngineCommand::SetAbLoop { start_ms, end_ms });
    }

    /// Reorders all upcoming tracks after `current_index` into a smooth Camelot Key + BPM DJ path.
    pub fn auto_dj_sort_queue(&self) {
        let Some(db) = self.db.clone() else {
            self.emit(AppEvent::Toast {
                message: "Database unavailable for Auto-DJ analysis lookup.".into(),
                is_error: true,
            });
            return;
        };
        let cur_idx = self.queue.current_index.unwrap_or(0);
        if self.queue.items.len() <= cur_idx + 2 {
            self.emit(AppEvent::Toast {
                message: "Add at least 2 upcoming tracks to use Auto-DJ Harmonic Sort.".into(),
                is_error: false,
            });
            return;
        }
        let anchor_q = self.queue.items.get(cur_idx).cloned();
        let anchor_qid = anchor_q.as_ref().map(|q| q.queue_id);
        let anchor_vid = anchor_q.and_then(|q| q.item.video_id);
        let upcoming: Vec<(u64, Option<String>)> = self.queue.items[cur_idx + 1..]
            .iter()
            .map(|q| (q.queue_id, q.item.video_id.clone()))
            .collect();

        let enrich_tx = self.enrich_tx.clone();
        tokio::spawn(async move {
            let mut ids: Vec<String> = upcoming.iter().filter_map(|(_, v)| v.clone()).collect();
            if let Some(av) = &anchor_vid {
                ids.push(av.clone());
            }
            let analyses = db.load_track_analyses(&ids).await.unwrap_or_default();
            let anchor_analysis = anchor_vid.as_deref().and_then(|v| analyses.get(v));
            let candidates: Vec<Option<gt_core::TrackAnalysis>> = upcoming
                .iter()
                .map(|(_, vid)| vid.as_deref().and_then(|v| analyses.get(v).cloned()))
                .collect();
            let analyzed_count = candidates.iter().filter(|c| c.is_some()).count();
            let order = sort_harmonic_indices(anchor_analysis, &candidates);
            let ordered_queue_ids: Vec<u64> = order.into_iter().map(|i| upcoming[i].0).collect();
            let _ = enrich_tx.send(EnrichmentUpdate::AutoDjOrderReady {
                anchor_queue_id: anchor_qid,
                ordered_queue_ids,
                analyzed_count,
            });
        });
    }

    /// Computes a full Advanced Playlist Intelligence preview (energy curve, BPM & Camelot key
    /// compatibility, mood transitions, artist diversity, duplicate avoidance, and automatic
    /// per-track transitions), optionally applying the plan directly to the live queue.
    pub fn run_playlist_intelligence(&self, config: PlaylistIntelligenceConfig, apply: bool) {
        if self.queue.items.is_empty() {
            self.emit(AppEvent::PlaylistIntelligencePreviewReady(
                PlaylistIntelligencePreview {
                    config,
                    ..Default::default()
                },
            ));
            if apply {
                self.emit(AppEvent::Toast {
                    message: "Add tracks to the queue to run Playlist Intelligence.".into(),
                    is_error: false,
                });
            }
            return;
        }

        let has_active = self
            .queue
            .current_index
            .is_some_and(|i| i < self.queue.items.len());
        let cur_idx = self.queue.current_index.unwrap_or(0);

        let anchor_item = if has_active {
            self.queue.items.get(cur_idx).cloned()
        } else {
            None
        };
        let upcoming_items: Vec<QueueItem> = if has_active {
            self.queue.items[cur_idx + 1..].to_vec()
        } else {
            self.queue.items.clone()
        };

        let db = self.db.clone();
        let enrich_tx = self.enrich_tx.clone();
        tokio::spawn(async move {
            let mut ids: Vec<String> = upcoming_items
                .iter()
                .filter_map(|q| q.item.video_id.clone())
                .collect();
            if let Some(av) = anchor_item.as_ref().and_then(|q| q.item.video_id.clone()) {
                ids.push(av);
            }
            let analyses = match db {
                Some(db) => db.load_track_analyses(&ids).await.unwrap_or_default(),
                None => HashMap::new(),
            };

            let to_input = |q: &QueueItem| -> IntelligenceTrackInput {
                let dur = q
                    .item
                    .duration_text
                    .as_deref()
                    .and_then(parse_duration_secs);
                let analysis = q
                    .item
                    .video_id
                    .as_deref()
                    .and_then(|v| analyses.get(v).cloned());
                IntelligenceTrackInput {
                    queue_id: q.queue_id,
                    video_id: q.item.video_id.clone(),
                    title: q.item.title.clone(),
                    artist: q.item.subtitle.clone(),
                    duration_secs: dur,
                    analysis,
                }
            };

            let anchor_in = anchor_item.as_ref().map(to_input);
            let upcoming_in: Vec<IntelligenceTrackInput> =
                upcoming_items.iter().map(to_input).collect();

            let preview = plan_playlist_intelligence(anchor_in.as_ref(), &upcoming_in, config);
            let _ = enrich_tx.send(EnrichmentUpdate::PlaylistIntelligenceReady { preview, apply });
        });
    }

    pub fn import_apo_profile(&mut self, name: &str, text: &str) {
        match parse_apo_profile(name, text) {
            Ok(preset) => {
                let count = preset.bands.len();
                self.sound_lab.bit_perfect = false;
                self.sound_lab.eq_enabled = true;
                self.sound_lab.use_parametric = true;
                self.sound_lab.eq_preamp_db = preset.preamp_db;
                self.sound_lab.parametric_bands = preset.bands;
                self.sound_lab.active_eq_preset = Some(preset.name.clone());
                let updated = self.sound_lab.clone();
                self.update_sound_lab(updated.clone());
                self.emit(AppEvent::SoundLabUpdated(updated));
                self.emit(AppEvent::Toast {
                    message: format!("Imported {count} Equalizer APO filters."),
                    is_error: false,
                });
            }
            Err(err) => {
                self.emit(AppEvent::Toast {
                    message: format!("APO import failed: {err}"),
                    is_error: true,
                });
            }
        }
    }

    pub fn save_track_override(&self, ov: TrackOverride) {
        let db = self.db.clone();
        let tx = self.event_tx.clone();
        let waker = Arc::clone(&self.waker);
        let is_current = self
            .queue
            .current_item()
            .and_then(|q| q.item.video_id.as_deref())
            == Some(ov.video_id.as_str());
        if is_current {
            self.engine
                .send(EngineCommand::UpdateTrackOverride(Some(ov.clone())));
        }
        tokio::spawn(async move {
            if let Some(db) = db {
                if let Err(err) = db.save_track_override(&ov).await {
                    let _ = tx.send(AppEvent::Toast {
                        message: format!("Failed saving override: {err}"),
                        is_error: true,
                    });
                } else {
                    let _ = tx.send(AppEvent::TrackOverrideLoaded {
                        video_id: ov.video_id.clone(),
                        override_data: Some(ov),
                    });
                    let _ = tx.send(AppEvent::Toast {
                        message: "Saved per-track override locally.".into(),
                        is_error: false,
                    });
                }
                if let Some(w) = waker.lock().as_ref() {
                    w.wake();
                }
            }
        });
    }

    pub fn clear_track_override(&self, video_id: String) {
        let db = self.db.clone();
        let tx = self.event_tx.clone();
        let waker = Arc::clone(&self.waker);
        let is_current = self
            .queue
            .current_item()
            .and_then(|q| q.item.video_id.as_deref())
            == Some(video_id.as_str());
        if is_current {
            self.engine.send(EngineCommand::UpdateTrackOverride(None));
        }
        tokio::spawn(async move {
            if let Some(db) = db {
                let _ = db.delete_track_override(&video_id).await;
            }
            let _ = tx.send(AppEvent::TrackOverrideLoaded {
                video_id,
                override_data: None,
            });
            let _ = tx.send(AppEvent::Toast {
                message: "Cleared per-track override.".into(),
                is_error: false,
            });
            if let Some(w) = waker.lock().as_ref() {
                w.wake();
            }
        });
    }

    pub fn set_media_mode(&mut self, mode: MediaMode, quality_height: Option<u32>) {
        self.media_mode = mode;
        if let Some(h) = quality_height {
            self.preferred_video_height = Some(h);
        }
        match mode {
            MediaMode::Audio => {
                self.video_session = None;
            }
            MediaMode::Video => {
                self.restart_video_at(self.last_snapshot.position_ms);
            }
        }
    }

    pub fn save_custom_lyrics(&self, video_id: String, lrc_text: String) {
        let db = self.db.clone();
        let tx = self.event_tx.clone();
        let enrich_tx = self.enrich_tx.clone();
        let waker = Arc::clone(&self.waker);
        tokio::spawn(async move {
            if let Some(db) = db
                && let Err(err) = db.save_custom_lyrics(&video_id, &lrc_text).await
            {
                let _ = tx.send(AppEvent::Toast {
                    message: format!("Failed saving custom lyrics: {err}"),
                    is_error: true,
                });
                if let Some(w) = waker.lock().as_ref() {
                    w.wake();
                }
                return;
            }
            let parsed = parse_lrc(&video_id, "Custom LRC", &lrc_text);
            let doc = if parsed.synced {
                parsed
            } else {
                plain_text_to_document(&video_id, "Custom Lyrics", &lrc_text)
            };
            let _ = enrich_tx.send(EnrichmentUpdate::LyricsLoaded(doc));
            let _ = tx.send(AppEvent::Toast {
                message: "Saved custom lyrics locally.".into(),
                is_error: false,
            });
            if let Some(w) = waker.lock().as_ref() {
                w.wake();
            }
        });
    }

    pub fn load_comments(&self, video_id: String) {
        let api = Arc::clone(&self.innertube);
        let tx = self.event_tx.clone();
        let waker = Arc::clone(&self.waker);
        tokio::spawn(async move {
            let comments = api.fetch_comments(&video_id).await.unwrap_or_default();
            let _ = tx.send(AppEvent::CommentsLoaded { video_id, comments });
            if let Some(w) = waker.lock().as_ref() {
                w.wake();
            }
        });
    }

    pub fn handle_enrichment(&mut self, update: EnrichmentUpdate) {
        let current_vid = self
            .queue
            .current_item()
            .and_then(|q| q.item.video_id.as_deref());
        match update {
            EnrichmentUpdate::SponsorSegments { video_id, segments } => {
                if current_vid == Some(video_id.as_str()) {
                    self.sponsor_segments = segments.clone();
                    self.skipped_segment_uuids.clear();
                    self.emit(AppEvent::SponsorSegmentsLoaded { video_id, segments });
                }
            }
            EnrichmentUpdate::LyricsLoaded(doc) => {
                if current_vid == Some(doc.video_id.as_str()) {
                    self.current_lyrics = Some(doc.clone());
                    self.emit(AppEvent::LyricsLoaded(doc));
                }
            }
            EnrichmentUpdate::VideoVariants { video_id, variants } => {
                if current_vid == Some(video_id.as_str()) {
                    self.video_variants = variants.clone();
                    self.emit(AppEvent::VideoVariantsLoaded {
                        video_id,
                        variants,
                        ffmpeg_available: self.ffmpeg_available,
                    });
                    if self.media_mode == MediaMode::Video {
                        self.restart_video_at(self.last_snapshot.position_ms);
                    }
                }
            }
            EnrichmentUpdate::VideoFrame(frame) => {
                if self.media_mode == MediaMode::Video
                    && current_vid == Some(frame.video_id.as_str())
                {
                    self.emit(AppEvent::VideoFrameReady(frame));
                }
            }
            EnrichmentUpdate::DeviceProfileLoaded { device_name, state } => {
                let current_key = self.active_device.as_deref().unwrap_or("System Default");
                if current_key == device_name {
                    self.sound_lab = state.clone();
                    self.engine
                        .send(EngineCommand::UpdateSoundLab(state.clone()));
                    self.emit(AppEvent::SoundLabUpdated(state));
                    self.emit(AppEvent::Toast {
                        message: format!("Loaded Sound Lab profile for {device_name}."),
                        is_error: false,
                    });
                }
            }
            EnrichmentUpdate::AutoDjOrderReady {
                anchor_queue_id,
                ordered_queue_ids,
                analyzed_count,
            } => {
                let cur_idx = self.queue.current_index.unwrap_or(0);
                let current_matches =
                    self.queue.items.get(cur_idx).map(|q| q.queue_id) == anchor_queue_id;
                if current_matches && self.queue.items.len() > cur_idx + 1 {
                    let mut tail: Vec<QueueItem> = self.queue.items.drain(cur_idx + 1..).collect();
                    let mut reordered = Vec::with_capacity(tail.len());
                    for qid in ordered_queue_ids {
                        if let Some(pos) = tail.iter().position(|q| q.queue_id == qid) {
                            reordered.push(tail.remove(pos));
                        }
                    }
                    reordered.extend(tail);
                    self.queue.items.extend(reordered);
                    self.emit_queue();
                    let msg = if analyzed_count > 0 {
                        format!(
                            "Auto-DJ sorted queue harmonically ({analyzed_count} analyzed tracks)."
                        )
                    } else {
                        "Auto-DJ sorted queue (play tracks to build local BPM & Camelot Key cache)."
                            .to_string()
                    };
                    self.emit(AppEvent::Toast {
                        message: msg,
                        is_error: false,
                    });
                }
            }
            EnrichmentUpdate::PlaylistIntelligenceReady { preview, apply } => {
                if apply {
                    let cur_idx = self.queue.current_index.unwrap_or(0);
                    let has_anchor = preview.anchor_queue_id.is_some();
                    let anchor_matches = !has_anchor
                        || self.queue.items.get(cur_idx).map(|q| q.queue_id)
                            == preview.anchor_queue_id;

                    if anchor_matches && !self.queue.items.is_empty() {
                        let start_idx = if has_anchor { cur_idx + 1 } else { 0 };
                        let mut tail: Vec<QueueItem> = if start_idx <= self.queue.items.len() {
                            self.queue.items.drain(start_idx..).collect()
                        } else {
                            Vec::new()
                        };

                        let dup_set: HashSet<u64> = preview
                            .removed_duplicate_queue_ids
                            .iter()
                            .copied()
                            .collect();
                        tail.retain(|q| !dup_set.contains(&q.queue_id));

                        let mut reordered = Vec::with_capacity(tail.len());
                        for qid in &preview.ordered_upcoming_queue_ids {
                            if let Some(pos) = tail.iter().position(|q| q.queue_id == *qid) {
                                reordered.push(tail.remove(pos));
                            }
                        }
                        reordered.extend(tail);
                        self.queue.items.extend(reordered);

                        // Store automatic per-track transition plans so `preload_next_track` applies them!
                        self.planned_transitions.clear();
                        if preview.config.auto_transitions {
                            for tr in &preview.transitions {
                                self.planned_transitions.insert(
                                    (tr.from_queue_id, tr.to_queue_id),
                                    (tr.recommended_mode, tr.recommended_secs),
                                );
                            }
                            if self.sound_lab.bit_perfect {
                                self.sound_lab.bit_perfect = false;
                                let updated = self.sound_lab.clone();
                                self.update_sound_lab(updated.clone());
                                self.emit(AppEvent::SoundLabUpdated(updated));
                            }
                        }

                        self.emit_queue();
                        let dup_note = if preview.removed_duplicate_queue_ids.is_empty() {
                            String::new()
                        } else {
                            format!(
                                " · {} duplicate(s) removed",
                                preview.removed_duplicate_queue_ids.len()
                            )
                        };
                        let auto_note = if preview.config.auto_transitions {
                            " · auto transitions active"
                        } else {
                            ""
                        };
                        self.emit(AppEvent::Toast {
                            message: format!(
                                "Applied {} curve (Flow {}%{}{}).",
                                preview.config.curve.label(),
                                preview.overall_flow_score,
                                dup_note,
                                auto_note,
                            ),
                            is_error: false,
                        });
                    }
                }
                self.emit(AppEvent::PlaylistIntelligencePreviewReady(preview));
            }
        }
    }

    fn restart_video_at(&mut self, start_ms: u64) {
        self.video_session = None;
        if !self.ffmpeg_available {
            return;
        }
        let Some(vid) = self
            .queue
            .current_item()
            .and_then(|q| q.item.video_id.clone())
        else {
            return;
        };
        let target_h = self.preferred_video_height.unwrap_or(720);
        let Some(variant) = self
            .video_variants
            .iter()
            .min_by_key(|v| v.height.abs_diff(target_h))
            .cloned()
        else {
            return;
        };

        let (frame_tx, mut frame_rx) = tokio::sync::mpsc::unbounded_channel();
        let enrich_tx = self.enrich_tx.clone();
        tokio::spawn(async move {
            while let Some(frame) = frame_rx.recv().await {
                if enrich_tx.send(EnrichmentUpdate::VideoFrame(frame)).is_err() {
                    break;
                }
            }
        });

        // Cap decoded frame texture at 640x360 for smooth 24fps GPU texture uploads.
        let out_w = variant.width.min(640);
        let out_h = variant.height.min(360);
        self.video_session = Some(VideoSession::start(
            vid,
            variant.url,
            start_ms,
            out_w,
            out_h,
            frame_tx,
        ));
    }

    pub fn toggle_play_pause(&mut self, session: Option<&AuthSession>) {
        match self.last_snapshot.status {
            PlaybackStatus::Playing => self.engine.send(EngineCommand::Pause),
            PlaybackStatus::Paused => self.engine.send(EngineCommand::Resume),
            PlaybackStatus::Idle => {
                if self.queue.current_index.is_some() {
                    self.start_current_track(session);
                }
            }
            PlaybackStatus::Buffering => {}
        }
    }

    /// Records a partial listen to local SQLite Recap when switching away from a track
    /// that has already been played for at least 30 seconds.
    fn flush_partial_listen(&mut self) {
        let played_ms = self.last_snapshot.position_ms;
        if played_ms < 30_000 {
            return;
        }
        if let Some(cur) = self.queue.current_item()
            && let Some(vid) = cur.item.video_id.clone()
            && let Some(db) = self.db.clone()
        {
            let title = cur.item.title.clone();
            let artist = cur.item.subtitle.clone();
            let dur =
                (self.last_snapshot.duration_ms > 0).then_some(self.last_snapshot.duration_ms);
            self.last_snapshot.position_ms = 0;
            tokio::spawn(async move {
                let _ = db
                    .record_listen(&vid, &title, &artist, None, dur, played_ms)
                    .await;
            });
        }
    }

    /// Plays a single track immediately and seeds an Up Next radio queue in the background.
    pub fn play_single_track(&mut self, item: MediaItem, session: Option<&AuthSession>) {
        self.flush_partial_listen();
        let seed_vid = item.video_id.clone();
        let seed_pl = item.playlist_id.clone();
        let q_item = self.alloc_item(item);
        self.queue.items = vec![q_item];
        self.queue.current_index = Some(0);
        self.queue.radio_chips.clear();
        self.queue.active_radio_params = None;
        self.radio_playlist_id = seed_pl.clone();
        self.radio_continuation = None;
        self.emit_queue();

        self.start_current_track(session);

        // Fetch Up Next radio recommendations + tuning chips via `/next`.
        if let Some(vid) = seed_vid {
            self.fetch_radio_tracks(vid, seed_pl, None);
        }
    }

    /// Plays a full album/playlist starting at `start_index`, optionally shuffled.
    pub fn play_track_list(
        &mut self,
        items: Vec<MediaItem>,
        start_index: usize,
        shuffle: bool,
        session: Option<&AuthSession>,
    ) {
        self.flush_partial_listen();
        let playable: Vec<MediaItem> = items.into_iter().filter(|i| i.video_id.is_some()).collect();
        if playable.is_empty() {
            return;
        }

        let mut queued: Vec<QueueItem> = playable.into_iter().map(|i| self.alloc_item(i)).collect();
        let start = start_index.min(queued.len() - 1);

        if shuffle && queued.len() > 1 {
            let mut rng = rand::thread_rng();
            let chosen = queued.remove(start);
            queued.shuffle(&mut rng);
            queued.insert(0, chosen);
            self.queue.current_index = Some(0);
            self.queue.shuffle = true;
        } else {
            self.queue.current_index = Some(start);
            self.queue.shuffle = false;
        }

        self.queue.items = queued;
        self.queue.radio_chips.clear();
        self.queue.active_radio_params = None;
        self.emit_queue();
        self.start_current_track(session);
    }

    pub fn queue_add_next(&mut self, item: MediaItem) {
        let q_item = self.alloc_item(item);
        let insert_at = self
            .queue
            .current_index
            .map(|i| (i + 1).min(self.queue.items.len()))
            .unwrap_or(self.queue.items.len());
        self.queue.items.insert(insert_at, q_item);
        self.emit_queue();
        self.emit(AppEvent::Toast {
            message: "Added to Play Next.".into(),
            is_error: false,
        });
    }

    pub fn queue_add_last(&mut self, item: MediaItem) {
        let q_item = self.alloc_item(item);
        self.queue.items.push(q_item);
        self.emit_queue();
        self.emit(AppEvent::Toast {
            message: "Added to end of queue.".into(),
            is_error: false,
        });
    }

    pub fn queue_remove(&mut self, queue_id: u64, session: Option<&AuthSession>) {
        let Some(pos) = self.queue.items.iter().position(|q| q.queue_id == queue_id) else {
            return;
        };
        self.queue.items.remove(pos);

        if let Some(cur) = self.queue.current_index {
            if pos < cur {
                self.queue.current_index = Some(cur - 1);
            } else if pos == cur {
                if self.queue.items.is_empty() {
                    self.queue.current_index = None;
                    self.engine.send(EngineCommand::Stop);
                } else {
                    self.queue.current_index = Some(cur.min(self.queue.items.len() - 1));
                    self.start_current_track(session);
                }
            }
        }
        self.emit_queue();
    }

    pub fn queue_move(&mut self, from: usize, to: usize) {
        if from >= self.queue.items.len() || to >= self.queue.items.len() || from == to {
            return;
        }
        let item = self.queue.items.remove(from);
        self.queue.items.insert(to, item);

        if let Some(cur) = self.queue.current_index {
            let next_cur = if cur == from {
                to
            } else if from < cur && to >= cur {
                cur - 1
            } else if from > cur && to <= cur {
                cur + 1
            } else {
                cur
            };
            self.queue.current_index = Some(next_cur);
        }
        self.emit_queue();
    }

    pub fn queue_jump(&mut self, idx: usize, session: Option<&AuthSession>) {
        if idx >= self.queue.items.len() {
            return;
        }
        self.queue.current_index = Some(idx);
        self.emit_queue();
        self.start_current_track(session);
    }

    pub fn queue_clear(&mut self) {
        self.queue.items.clear();
        self.queue.current_index = None;
        self.queue.radio_chips.clear();
        self.engine.send(EngineCommand::Stop);
        self.emit_queue();
    }

    pub fn toggle_shuffle(&mut self) {
        self.queue.shuffle = !self.queue.shuffle;
        if self.queue.shuffle && self.queue.items.len() > 2 {
            let cur = self.queue.current_index.unwrap_or(0);
            if cur + 1 < self.queue.items.len() {
                let mut rng = rand::thread_rng();
                self.queue.items[cur + 1..].shuffle(&mut rng);
            }
        }
        self.emit_queue();
    }

    pub fn cycle_repeat(&mut self) {
        self.queue.repeat = self.queue.repeat.cycle();
        self.emit_queue();
    }

    pub fn toggle_autoplay(&mut self) {
        self.queue.autoplay = !self.queue.autoplay;
        self.emit_queue();
    }

    pub fn set_sleep_timer(&mut self, minutes: Option<u64>) {
        match minutes {
            Some(m) if m > 0 => {
                self.sleep_deadline = Some(Instant::now() + Duration::from_secs(m * 60));
                self.queue.sleep_timer_remaining_secs = Some(m * 60);
                self.emit(AppEvent::Toast {
                    message: format!("Sleep timer set for {m} minutes."),
                    is_error: false,
                });
            }
            _ => {
                self.sleep_deadline = None;
                self.queue.sleep_timer_remaining_secs = None;
            }
        }
        self.emit_queue();
    }

    pub fn tick_sleep_timer(&mut self) {
        let Some(deadline) = self.sleep_deadline else {
            return;
        };
        let now = Instant::now();
        if now >= deadline {
            self.sleep_deadline = None;
            self.queue.sleep_timer_remaining_secs = None;
            self.engine.send(EngineCommand::Pause);
            self.emit_queue();
            self.emit(AppEvent::Toast {
                message: "Sleep timer finished — playback paused.".into(),
                is_error: false,
            });
        } else {
            let rem = (deadline - now).as_secs();
            if self.queue.sleep_timer_remaining_secs != Some(rem) {
                self.queue.sleep_timer_remaining_secs = Some(rem);
                self.emit_queue();
            }
        }
    }

    pub fn next_track(&mut self, session: Option<&AuthSession>) {
        self.flush_partial_listen();
        if let Some(next_idx) = self.queue.next_index() {
            self.queue.current_index = Some(next_idx);
            self.emit_queue();
            self.start_current_track(session);
        } else if self.queue.autoplay
            && let Some(cur) = self.queue.current_item()
            && let Some(vid) = cur.item.video_id.clone()
        {
            self.fetch_radio_tracks(
                vid,
                self.radio_playlist_id.clone(),
                self.queue.active_radio_params.clone(),
            );
        } else {
            self.engine.send(EngineCommand::Stop);
        }
    }

    pub fn prev_track(&mut self, session: Option<&AuthSession>) {
        // Restart current track if more than 3 seconds in.
        if self.last_snapshot.position_ms > 3_000 {
            self.engine.send(EngineCommand::SeekMs(0));
            return;
        }
        let Some(cur) = self.queue.current_index else {
            return;
        };
        if cur > 0 {
            self.queue.current_index = Some(cur - 1);
            self.emit_queue();
            self.start_current_track(session);
        } else if self.queue.repeat == RepeatMode::All && !self.queue.items.is_empty() {
            self.queue.current_index = Some(self.queue.items.len() - 1);
            self.emit_queue();
            self.start_current_track(session);
        } else {
            self.engine.send(EngineCommand::SeekMs(0));
        }
    }

    pub fn select_radio_chip(&mut self, params: Option<String>) {
        self.queue.active_radio_params = params.clone();
        self.emit_queue();
        if let Some(cur) = self.queue.current_item()
            && let Some(vid) = cur.item.video_id.clone()
        {
            // Keep tracks up to and including the current track, replace upcoming with tuned radio.
            if let Some(idx) = self.queue.current_index {
                self.queue.items.truncate(idx + 1);
            }
            self.emit_queue();
            self.fetch_radio_tracks(vid, self.radio_playlist_id.clone(), params);
        }
    }

    pub fn apply_watch_playlist(&mut self, wp: gt_core::WatchPlaylist) {
        if !wp.chips.is_empty() {
            self.queue.radio_chips = wp.chips;
        }
        if wp.playlist_id.is_some() {
            self.radio_playlist_id = wp.playlist_id;
        }
        self.radio_continuation = wp.continuation;

        let current_vid = self
            .queue
            .current_item()
            .and_then(|q| q.item.video_id.clone());

        let mut added = 0usize;
        for track in wp.tracks {
            if track.video_id == current_vid {
                continue;
            }
            if self
                .queue
                .items
                .iter()
                .any(|existing| existing.item.video_id == track.video_id)
            {
                continue;
            }
            let q = self.alloc_item(track);
            self.queue.items.push(q);
            added += 1;
        }

        if added > 0 || !self.queue.radio_chips.is_empty() {
            self.emit_queue();
        }
    }

    pub fn list_devices(&self) {
        let devices = list_output_devices();
        self.emit(AppEvent::OutputDevicesLoaded {
            devices,
            active: self.active_device.clone(),
        });
    }

    pub fn select_device(&mut self, device: Option<String>) {
        self.active_device = device.clone();
        self.engine
            .send(EngineCommand::SelectDevice(device.clone()));
        self.list_devices();

        if self.auto_switch_device_eq
            && let Some(db) = self.db.clone()
        {
            let dev_key = device.unwrap_or_else(|| "System Default".to_string());
            let enrich_tx = self.enrich_tx.clone();
            tokio::spawn(async move {
                if let Ok(Some(state)) = db.load_device_sound_profile(&dev_key).await {
                    let _ = enrich_tx.send(EnrichmentUpdate::DeviceProfileLoaded {
                        device_name: dev_key,
                        state,
                    });
                }
            });
        }
    }

    /// Handles asynchronous events coming back from the real-time `gt-audio` thread.
    pub fn handle_engine_event(&mut self, event: EngineEvent, session: Option<&AuthSession>) {
        match event {
            EngineEvent::Snapshot(snap) => {
                if let Some(vs) = &self.video_session {
                    vs.sync_audio_clock(snap.position_ms, snap.status != PlaybackStatus::Playing);
                }

                // Podcast & DJ Mix Resume Memory: persist position every 5s (or on pause) for tracks >= 10 min.
                const LONG_FORM_MIN_MS: u64 = 600_000;
                if snap.duration_ms >= LONG_FORM_MIN_MS
                    && let Some(vid) = self
                        .queue
                        .current_item()
                        .and_then(|q| q.item.video_id.clone())
                    && let Some(db) = self.db.clone()
                {
                    let paused_now = snap.status == PlaybackStatus::Paused
                        && self.last_snapshot.status == PlaybackStatus::Playing;
                    if paused_now || self.last_resume_save.elapsed() >= Duration::from_secs(5) {
                        self.last_resume_save = Instant::now();
                        let pos = snap.position_ms;
                        let dur = snap.duration_ms;
                        tokio::spawn(async move {
                            if pos >= dur.saturating_mul(95) / 100 {
                                let _ = db.clear_resume_position(&vid).await;
                            } else if pos >= 10_000 {
                                let _ = db.save_resume_position(&vid, pos, dur).await;
                            }
                        });
                    }
                }

                // SponsorBlock automatic skipping when playing inside a tagged non-music/intro/outro segment.
                if self.sponsorblock_enabled
                    && snap.status == PlaybackStatus::Playing
                    && let Some(hit) =
                        active_skip_target(&self.sponsor_segments, snap.position_ms).cloned()
                    && self.skipped_segment_uuids.insert(hit.uuid.clone())
                {
                    let label = hit.category.label();
                    info!(
                        category = label,
                        end_ms = hit.end_ms,
                        "SponsorBlock auto-skipping segment"
                    );
                    self.seek_to_ms(hit.end_ms);
                    self.emit(AppEvent::Toast {
                        message: format!("Skipped {label} (SponsorBlock)"),
                        is_error: false,
                    });
                }

                self.last_snapshot = snap.clone();
                self.emit(AppEvent::PlaybackUpdated(snap));
            }
            EngineEvent::Telemetry(tel) => {
                self.last_telemetry = *tel;
                self.emit(AppEvent::AudioTelemetryUpdated(tel));
            }
            EngineEvent::AnalysisReady { video_id, analysis } => {
                if let Some(db) = self.db.clone() {
                    let vid = video_id.clone();
                    let an = analysis.clone();
                    tokio::spawn(async move {
                        let _ = db.save_track_analysis(&vid, &an).await;
                    });
                }
                self.emit(AppEvent::TrackAnalysisLoaded { video_id, analysis });
            }
            EngineEvent::ApproachingEnd { .. } => {
                self.preload_next_track(session);
            }
            EngineEvent::TrackFinished {
                video_id,
                played_ms,
                gapless_swapped_to,
            } => {
                if let Some(db) = self.db.clone() {
                    let vid = video_id.clone();
                    tokio::spawn(async move {
                        let _ = db.clear_resume_position(&vid).await;
                    });
                }
                // Record completed listen in local SQLite analytics.
                if let Some(cur) = self.queue.current_item()
                    && cur.item.video_id.as_deref() == Some(video_id.as_str())
                    && let Some(db) = self.db.clone()
                {
                    let title = cur.item.title.clone();
                    let artist = cur.item.subtitle.clone();
                    let vid = video_id.clone();
                    let dur = (self.last_snapshot.duration_ms > 0)
                        .then_some(self.last_snapshot.duration_ms);
                    tokio::spawn(async move {
                        let _ = db
                            .record_listen(&vid, &title, &artist, None, dur, played_ms)
                            .await;
                    });
                }

                if let Some(swapped_vid) = gapless_swapped_to
                    && let Some(next_idx) = self.queue.next_index()
                    && self
                        .queue
                        .items
                        .get(next_idx)
                        .and_then(|q| q.item.video_id.as_deref())
                        == Some(swapped_vid.as_str())
                {
                    info!(video_id = %swapped_vid, "gapless transition completed");
                    self.queue.current_index = Some(next_idx);
                    self.emit_queue();
                } else {
                    self.next_track(session);
                }
            }
            EngineEvent::Error(msg) => {
                // Automatic 403/410 stream-edge recovery: mark the failing InnerTube client degraded,
                // evict cached URL, and transparently retry once via the next fallback client!
                let is_edge_rejection = msg.contains("HTTP 403")
                    || msg.contains("403 Forbidden")
                    || msg.contains("HTTP 410")
                    || msg.contains("410 Gone");
                if is_edge_rejection
                    && let Some(cur_vid) = self
                        .queue
                        .current_item()
                        .and_then(|q| q.item.video_id.clone())
                    && !cur_vid.starts_with("local:")
                    && self.retried_edge_video_id.as_deref() != Some(cur_vid.as_str())
                {
                    let failed_source = self
                        .last_snapshot
                        .resolver_source
                        .as_deref()
                        .unwrap_or("InnerTube/IOS_PRODUCER");
                    warn!(
                        video_id = %cur_vid,
                        source = failed_source,
                        error = %msg,
                        "stream edge rejected playback; switching to next fallback client and retrying"
                    );
                    self.retried_edge_video_id = Some(cur_vid.clone());
                    self.resolver
                        .report_stream_failure(&cur_vid, failed_source, &msg);
                    self.start_current_track(session);
                    return;
                }

                self.last_snapshot.last_error = Some(msg.clone());
                self.emit(AppEvent::PlaybackUpdated(self.last_snapshot.clone()));
                self.emit(AppEvent::Toast {
                    message: msg,
                    is_error: true,
                });
            }
        }
    }

    fn start_current_track(&mut self, session: Option<&AuthSession>) {
        let Some(cur) = self.queue.current_item().cloned() else {
            return;
        };
        let Some(video_id) = cur.item.video_id.clone() else {
            return;
        };
        if self.retried_edge_video_id.as_deref() != Some(video_id.as_str()) {
            self.retried_edge_video_id = None;
        }

        self.video_session = None;
        self.current_lyrics = None;
        self.sponsor_segments.clear();
        self.skipped_segment_uuids.clear();
        self.video_variants.clear();

        // Spawn parallel Milestone 4 enrichment tasks: Lyrics, SponsorBlock, Chapters, RYD stats, Video variants.
        self.spawn_track_enrichment(cur.item.clone());

        // Immediately display Buffering state so UI reacts instantaneously.
        self.emit(AppEvent::PlaybackUpdated(PlaybackSnapshot {
            status: PlaybackStatus::Buffering,
            muted: self.last_snapshot.muted,
            output_device: self.active_device.clone(),
            ..Default::default()
        }));

        let resolver = Arc::clone(&self.resolver);
        let innertube = Arc::clone(&self.innertube);
        let db = self.db.clone();
        let cache = Arc::clone(&self.offline_cache);
        let hybrid_enabled = self.hybrid_flac_matching;
        let quality = self.quality;
        let session_owned = session.cloned();
        let eng_tx = self.engine_cmd_sender_shim();
        let event_tx = self.event_tx.clone();
        let waker = Arc::clone(&self.waker);
        let track_title = cur.item.title.clone();
        let track_sub = cur.item.subtitle.clone();

        tokio::spawn(async move {
            let mut override_data = if let Some(db) = &db {
                db.get_track_override(&video_id).await.ok().flatten()
            } else {
                None
            };
            let _ = event_tx.send(AppEvent::TrackOverrideLoaded {
                video_id: video_id.clone(),
                override_data: override_data.clone(),
            });

            // Auto-resume saved position for long-form podcasts & DJ mixes when no manual trim_start is set.
            if override_data
                .as_ref()
                .and_then(|o| o.trim_start_ms)
                .is_none()
                && let Some(db) = &db
                && let Ok(Some((saved_ms, saved_dur))) = db.load_resume_position(&video_id).await
                && saved_ms >= 10_000
                && saved_ms + 15_000 < saved_dur
            {
                let ov =
                    override_data.get_or_insert_with(|| TrackOverride::empty(video_id.clone()));
                ov.trim_start_ms = Some(saved_ms);
                let total_secs = saved_ms / 1000;
                let mins = total_secs / 60;
                let secs = total_secs % 60;
                let _ = event_tx.send(AppEvent::Toast {
                    message: format!("Resumed at {mins}:{secs:02}."),
                    is_error: false,
                });
                if let Some(w) = waker.lock().as_ref() {
                    w.wake();
                }
            }

            // 1. Direct local audio file (`local:<path>`)
            if let Some(path_str) = video_id.strip_prefix("local:")
                && let Some(local) = probe_local_file(std::path::Path::new(path_str))
            {
                let stream = local_track_to_resolved_stream(&video_id, &local, "Local Library");
                eng_tx(EngineCommand::Play {
                    stream,
                    override_data,
                });
                return;
            }

            // 2. Smart Hybrid Hi-Res Match (transparently upgrades YTM tracks to local lossless FLAC/ALAC!)
            if hybrid_enabled
                && let Some(db) = &db
                && let Ok(local_tracks) = db.list_local_tracks().await
                && let Some(matched) =
                    find_local_lossless_match(&track_title, &track_sub, &local_tracks)
                && std::path::Path::new(&matched.path).exists()
            {
                let stream =
                    local_track_to_resolved_stream(&video_id, matched, "Local Hi-Res Match");
                let badge = match matched.bit_depth {
                    Some(bd) => format!(
                        "Upgraded to Local {} ({bd}-bit / {:.1} kHz)",
                        matched.codec.label(),
                        matched.sample_rate_hz as f32 / 1000.0
                    ),
                    None => format!("Upgraded to Local {}", matched.codec.label()),
                };
                let _ = event_tx.send(AppEvent::Toast {
                    message: badge,
                    is_error: false,
                });
                if let Some(w) = waker.lock().as_ref() {
                    w.wake();
                }
                eng_tx(EngineCommand::Play {
                    stream,
                    override_data,
                });
                return;
            }

            // 3. Offline Cache hit (instant 0ms start & full offline resilience!)
            if let Some(db) = &db
                && let Ok(Some(entry)) = db.get_offline_entry(&video_id).await
                && std::path::Path::new(&entry.file_path).exists()
            {
                let _ = db.touch_offline_entry(&video_id).await;
                let stream = cache_entry_to_resolved_stream(&entry);
                eng_tx(EngineCommand::Play {
                    stream,
                    override_data,
                });
                return;
            }

            // 4. Live YouTube Music stream resolution
            match resolver
                .resolve(&video_id, quality, session_owned.as_ref(), false)
                .await
            {
                Ok(stream) => {
                    if let Some(ping_url) = stream.playback_tracking_url.clone() {
                        let api = Arc::clone(&innertube);
                        let cpn = random_cpn();
                        tokio::spawn(async move {
                            let _ = api.report_playback_ping(&ping_url, &cpn).await;
                        });
                    }
                    let _ = &cache;
                    eng_tx(EngineCommand::Play {
                        stream,
                        override_data,
                    });
                }
                Err(err) => {
                    warn!(video_id, error = %err, "stream resolution failed");
                    let _ = event_tx.send(AppEvent::PlaybackUpdated(PlaybackSnapshot::default()));
                    let _ = event_tx.send(AppEvent::Toast {
                        message: format!("Stream unavailable: {err}"),
                        is_error: true,
                    });
                    if let Some(w) = waker.lock().as_ref() {
                        w.wake();
                    }
                }
            }
        });
    }

    fn spawn_track_enrichment(&self, item: MediaItem) {
        let Some(video_id) = item.video_id.clone() else {
            return;
        };

        // 1. Multi-source Synced Lyrics + Romanization
        {
            let http = self.http.clone();
            let api = Arc::clone(&self.innertube);
            let db = self.db.clone();
            let vid = video_id.clone();
            let title = item.title.clone();
            let artist = item.subtitle.clone();
            let enrich_tx = self.enrich_tx.clone();
            tokio::spawn(async move {
                if let Some(doc) =
                    fetch_lyrics_for_track(&http, &api, db.as_deref(), &vid, &title, &artist, None)
                        .await
                {
                    let _ = enrich_tx.send(EnrichmentUpdate::LyricsLoaded(doc));
                }
            });
        }

        // 2. SponsorBlock segments
        {
            let http = self.http.clone();
            let vid = video_id.clone();
            let enrich_tx = self.enrich_tx.clone();
            tokio::spawn(async move {
                let segments = fetch_sponsor_segments(&http, &vid).await;
                if !segments.is_empty() {
                    let _ = enrich_tx.send(EnrichmentUpdate::SponsorSegments {
                        video_id: vid,
                        segments,
                    });
                }
            });
        }

        // 3. Description Chapters
        {
            let api = Arc::clone(&self.innertube);
            let vid = video_id.clone();
            let tx = self.event_tx.clone();
            let waker = Arc::clone(&self.waker);
            tokio::spawn(async move {
                if let Ok(Some(desc)) = api.fetch_video_description(&vid).await {
                    let chapters = parse_chapters_from_description(&desc);
                    if !chapters.is_empty() {
                        let _ = tx.send(AppEvent::ChaptersLoaded {
                            video_id: vid,
                            chapters,
                        });
                        if let Some(w) = waker.lock().as_ref() {
                            w.wake();
                        }
                    }
                }
            });
        }

        // 4. Return YouTube Dislike Stats
        {
            let http = self.http.clone();
            let vid = video_id.clone();
            let tx = self.event_tx.clone();
            let waker = Arc::clone(&self.waker);
            tokio::spawn(async move {
                if let Some(stats) = fetch_dislike_stats(&http, &vid).await {
                    let _ = tx.send(AppEvent::DislikeStatsLoaded {
                        video_id: vid,
                        stats,
                    });
                    if let Some(w) = waker.lock().as_ref() {
                        w.wake();
                    }
                }
            });
        }

        // 5. Music Video Stream Variants
        {
            let http = self.http.clone();
            let vid = video_id;
            let enrich_tx = self.enrich_tx.clone();
            tokio::spawn(async move {
                let variants = resolve_video_variants(&http, &vid).await;
                let _ = enrich_tx.send(EnrichmentUpdate::VideoVariants {
                    video_id: vid,
                    variants,
                });
            });
        }
    }

    fn preload_next_track(&self, session: Option<&AuthSession>) {
        let Some(next_idx) = self.queue.next_index() else {
            return;
        };
        let Some(next_q) = self.queue.items.get(next_idx) else {
            return;
        };
        let next_item = next_q.item.clone();
        let next_qid = next_q.queue_id;
        let Some(next_vid) = next_item.video_id.clone() else {
            return;
        };

        // Apply planned per-track automatic transition (DJ Bass Swap / adaptive Crossfade) if configured!
        let cur_qid = self.queue.current_item().map(|q| q.queue_id);
        let planned_transition =
            cur_qid.and_then(|cid| self.planned_transitions.get(&(cid, next_qid)).copied());
        self.engine
            .send(EngineCommand::SetNextTransition(planned_transition));

        let resolver = Arc::clone(&self.resolver);
        let cache = Arc::clone(&self.offline_cache);
        let db = self.db.clone();
        let precache = self.predictive_precache;
        let quality = self.quality;
        let session_owned = session.cloned();
        let eng_tx = self.engine_cmd_sender_shim();

        tokio::spawn(async move {
            if let Some(path_str) = next_vid.strip_prefix("local:") {
                if let Some(local) = probe_local_file(std::path::Path::new(path_str)) {
                    let stream = local_track_to_resolved_stream(&next_vid, &local, "Local Library");
                    eng_tx(EngineCommand::PreloadNext(stream));
                }
                return;
            }
            if let Some(db) = &db
                && let Ok(Some(entry)) = db.get_offline_entry(&next_vid).await
                && std::path::Path::new(&entry.file_path).exists()
            {
                eng_tx(EngineCommand::PreloadNext(cache_entry_to_resolved_stream(
                    &entry,
                )));
                return;
            }
            if let Ok(stream) = resolver
                .resolve(&next_vid, quality, session_owned.as_ref(), false)
                .await
            {
                if precache && let Some(db) = &db {
                    let _ = cache
                        .cache_stream_with_artwork(
                            db,
                            &stream,
                            &next_item.title,
                            &next_item.subtitle,
                            next_item.thumbnail_url.as_deref(),
                            false,
                        )
                        .await;
                }
                eng_tx(EngineCommand::PreloadNext(stream));
            }
        });
    }

    fn fetch_radio_tracks(
        &self,
        video_id: String,
        playlist_id: Option<String>,
        params: Option<String>,
    ) {
        let api = Arc::clone(&self.innertube);
        let radio_tx = self.radio_tx.clone();
        tokio::spawn(async move {
            if let Ok(wp) = api
                .get_watch_playlist(
                    Some(&video_id),
                    playlist_id.as_deref(),
                    params.as_deref(),
                    None,
                )
                .await
            {
                let _ = radio_tx.send(wp);
            }
        });
    }

    fn engine_cmd_sender_shim(&self) -> Box<dyn FnOnce(EngineCommand) + Send> {
        let tx = self.engine.cmd_sender();
        Box::new(move |cmd| {
            let _ = tx.send(cmd);
        })
    }
}

/// Parses `"3:45"` or `"1:02:15"` duration labels into total seconds.
fn parse_duration_secs(text: &str) -> Option<u64> {
    let parts: Vec<u64> = text
        .trim()
        .split(':')
        .filter_map(|p| p.trim().parse::<u64>().ok())
        .collect();
    match parts.as_slice() {
        [m, s] => Some(m * 60 + s),
        [h, m, s] => Some(h * 3600 + m * 60 + s),
        _ => None,
    }
}

/// Generates a standard 16-character alphanumeric Client Playback Nonce (`cpn`) for watchtime pings.
fn random_cpn() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut rng = rand::thread_rng();
    (0..16)
        .map(|_| ALPHABET[rng.gen_range(0..ALPHABET.len())] as char)
        .collect()
}
