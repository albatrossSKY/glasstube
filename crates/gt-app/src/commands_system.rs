use std::sync::Arc;

use gt_core::{
    AppCommand, AppEvent, DeepLinkAction, IntegrationStatus, MediaItem, MediaKind,
    RemoteServerStatus, ResolverClientDiag, SystemDiagnosticsSnapshot,
};
use gt_integrations::{DEFAULT_RELEASE_REPO, RemoteServerHandle, check_github_release};
use gt_platform::{parse_deep_link, register_url_scheme};
use tracing::warn;

use crate::backend::BackendState;
use crate::companions::{build_control_bus_snapshot, child_is_alive, kill_child, spawn_companion};
use crate::emit;

impl BackendState {
    /// Handles Playback/DSP/Local delegation, Deep Links, Recap, Scrobbling, Jam, Updates,
    /// Playlist Importer, Release Radar, Desktop Companions, and Phone LAN Remote commands.
    /// Returns `true` when the application should terminate (`AppCommand::QuitApp`).
    pub(crate) async fn handle_system_or_playback(&mut self, cmd: AppCommand) -> bool {
        // --- Milestone 18: Wake-Up Alarm commands ---
        match cmd {
            AppCommand::LoadAlarms => {
                if let Some(db) = &self.db
                    && let Ok(list) = db.list_alarms().await
                {
                    self.alarm_scheduler.set_alarms(list.clone());
                    emit(&self.event_tx, &self.waker, AppEvent::AlarmsLoaded(list));
                }
                false
            }
            AppCommand::SaveAlarm(alarm) => {
                if let Some(db) = &self.db {
                    match db.upsert_alarm(&alarm).await {
                        Ok(_) => {
                            if let Ok(list) = db.list_alarms().await {
                                self.alarm_scheduler.set_alarms(list.clone());
                                emit(&self.event_tx, &self.waker, AppEvent::AlarmsLoaded(list));
                            }
                            emit(
                                &self.event_tx,
                                &self.waker,
                                AppEvent::Toast {
                                    message: format!(
                                        "Saved Wake-Up Alarm \"{}\" for {}",
                                        alarm.label,
                                        alarm.time_string()
                                    ),
                                    is_error: false,
                                },
                            );
                        }
                        Err(err) => {
                            emit(
                                &self.event_tx,
                                &self.waker,
                                AppEvent::Toast {
                                    message: format!("Could not save alarm: {err}"),
                                    is_error: true,
                                },
                            );
                        }
                    }
                }
                false
            }
            AppCommand::ToggleAlarm { id, enabled } => {
                if let Some(db) = &self.db {
                    let _ = db.set_alarm_enabled(id, enabled).await;
                    if let Ok(list) = db.list_alarms().await {
                        self.alarm_scheduler.set_alarms(list.clone());
                        emit(&self.event_tx, &self.waker, AppEvent::AlarmsLoaded(list));
                    }
                }
                false
            }
            AppCommand::DeleteAlarm(id) => {
                if let Some(db) = &self.db {
                    let _ = db.delete_alarm(id).await;
                    if let Ok(list) = db.list_alarms().await {
                        self.alarm_scheduler.set_alarms(list.clone());
                        emit(&self.event_tx, &self.waker, AppEvent::AlarmsLoaded(list));
                    }
                }
                false
            }
            AppCommand::TestAlarm(id) => {
                if let Some(alarm) = self
                    .alarm_scheduler
                    .alarms
                    .iter()
                    .find(|a| a.id == id)
                    .cloned()
                {
                    self.trigger_wake_alarm(alarm);
                }
                false
            }
            AppCommand::SnoozeAlarm { minutes } => {
                self.playback
                    .set_playing(false, self.current_session.as_ref());
                self.alarm_fade_done = false;
                let state = self.alarm_scheduler.snooze(minutes);
                emit(
                    &self.event_tx,
                    &self.waker,
                    AppEvent::ActiveAlarmUpdated(state),
                );
                emit(
                    &self.event_tx,
                    &self.waker,
                    AppEvent::Toast {
                        message: format!("Wake-Up Alarm snoozed for {minutes} min."),
                        is_error: false,
                    },
                );
                false
            }
            AppCommand::DismissAlarm { stop_playback } => {
                self.alarm_scheduler.dismiss();
                self.alarm_fade_done = false;
                if stop_playback {
                    self.playback
                        .set_playing(false, self.current_session.as_ref());
                }
                emit(
                    &self.event_tx,
                    &self.waker,
                    AppEvent::ActiveAlarmUpdated(None),
                );
                false
            }
            // --- Milestone 19: Cast to Speakers & TVs ---
            AppCommand::DiscoverCastDevices => {
                let mut scanning_state = self.cast_mgr.state();
                scanning_state.scanning = true;
                scanning_state.status_note =
                    Some("Scanning Wi-Fi for Chromecast, AirPlay & DLNA…".into());
                emit(
                    &self.event_tx,
                    &self.waker,
                    AppEvent::CastStateUpdated(scanning_state),
                );
                let state = self.cast_mgr.discover().await;
                emit(
                    &self.event_tx,
                    &self.waker,
                    AppEvent::CastStateUpdated(state),
                );
                false
            }
            AppCommand::ConnectCastDevice(device_id) => {
                match self.cast_mgr.connect(&device_id).await {
                    Ok(state) => {
                        let name = state
                            .active_device
                            .as_ref()
                            .map(|d| d.name.clone())
                            .unwrap_or_else(|| "Speaker".into());
                        self.playback
                            .set_playing(false, self.current_session.as_ref());
                        self.last_cast_video_id = None;
                        emit(
                            &self.event_tx,
                            &self.waker,
                            AppEvent::CastStateUpdated(state),
                        );
                        emit(
                            &self.event_tx,
                            &self.waker,
                            AppEvent::Toast {
                                message: format!(
                                    "Connected to {name} — GlassTube is now controlling playback."
                                ),
                                is_error: false,
                            },
                        );
                        self.cast_current_track_if_connected().await;
                    }
                    Err(err) => {
                        emit(
                            &self.event_tx,
                            &self.waker,
                            AppEvent::Toast {
                                message: format!("Could not connect to speaker/TV: {err}"),
                                is_error: true,
                            },
                        );
                    }
                }
                false
            }
            AppCommand::DisconnectCast => {
                let state = self.cast_mgr.disconnect().await;
                self.last_cast_video_id = None;
                emit(
                    &self.event_tx,
                    &self.waker,
                    AppEvent::CastStateUpdated(state),
                );
                emit(
                    &self.event_tx,
                    &self.waker,
                    AppEvent::Toast {
                        message: "Disconnected from Cast device — returned audio to desktop."
                            .into(),
                        is_error: false,
                    },
                );
                false
            }
            AppCommand::CastSetVolume(vol) => {
                if let Ok(state) = self.cast_mgr.set_volume(vol).await {
                    emit(
                        &self.event_tx,
                        &self.waker,
                        AppEvent::CastStateUpdated(state),
                    );
                }
                false
            }
            AppCommand::TogglePlayPause if self.cast_mgr.is_connected() => {
                let next = !self.cast_mgr.state().is_playing;
                if let Ok(state) = self.cast_mgr.set_playing(next).await {
                    emit(
                        &self.event_tx,
                        &self.waker,
                        AppEvent::CastStateUpdated(state),
                    );
                }
                false
            }
            AppCommand::SeekToMs(ms) if self.cast_mgr.is_connected() => {
                if let Ok(state) = self.cast_mgr.seek(ms).await {
                    emit(
                        &self.event_tx,
                        &self.waker,
                        AppEvent::CastStateUpdated(state),
                    );
                }
                false
            }
            AppCommand::SetVolume(vol) if self.cast_mgr.is_connected() => {
                if let Ok(state) = self.cast_mgr.set_volume(vol).await {
                    emit(
                        &self.event_tx,
                        &self.waker,
                        AppEvent::CastStateUpdated(state),
                    );
                }
                false
            }
            AppCommand::ToggleMute if self.cast_mgr.is_connected() => {
                let next = !self.cast_mgr.state().muted;
                if let Ok(state) = self.cast_mgr.set_muted(next).await {
                    emit(
                        &self.event_tx,
                        &self.waker,
                        AppEvent::CastStateUpdated(state),
                    );
                }
                false
            }
            AppCommand::RefreshDiagnostics => {
                let pb = self.playback.current_snapshot().clone();
                let res_diag = self.playback.resolver_diagnostics();
                let quota_bytes = self.playback.offline_quota_bytes();
                let cast_state = self.cast_mgr.state();
                let proxy_diag = self.cast_mgr.proxy_diagnostics();
                let available_devices = gt_output::list_output_devices();
                let auth_state = match &self.current_session {
                    Some(sess) => format!("Signed In ({} account(s))", sess.accounts.len().max(1)),
                    None => "Guest Preview / Signed Out".to_string(),
                };
                let keyring_backend = self.backend_name.clone();
                let db_opt = self.db.clone();
                let tx = self.event_tx.clone();
                let wk = Arc::clone(&self.waker);

                tokio::spawn(async move {
                    let (db_ok, fk_violations, cached_tracks, pinned_tracks, offline_bytes) =
                        if let Some(db) = &db_opt {
                            let health = db.verify_integrity().await.ok();
                            let entries = db.list_offline_entries().await.unwrap_or_default();
                            let pinned = entries.iter().filter(|e| e.pinned).count();
                            let used: u64 = entries.iter().map(|e| e.size_bytes).sum();
                            (
                                health.as_ref().is_some_and(|h| h.integrity_ok),
                                health.map(|h| h.foreign_key_violations).unwrap_or(0),
                                entries.len(),
                                pinned,
                                used,
                            )
                        } else {
                            (false, 0, 0, 0, 0)
                        };

                    let snap = SystemDiagnosticsSnapshot {
                        captured_at_utc: chrono::Utc::now().to_rfc3339(),
                        playback_status: format!("{:?}", pb.status),
                        source_codec: pb.signal_path.codec.clone(),
                        source_sample_rate_hz: pb.signal_path.sample_rate_hz,
                        source_bitrate_kbps: pb.signal_path.bitrate_kbps,
                        output_sample_rate_hz: pb.signal_path.output_sample_rate_hz,
                        output_sample_format: pb.signal_path.output_sample_format.clone(),
                        output_channels: pb.signal_path.output_channels,
                        resampling_active: pb.signal_path.resampling_active,
                        dsp_bypassed: pb.signal_path.dsp_bypassed,
                        bit_perfect_requested: pb.bit_perfect_status.requested,
                        bit_perfect_intact: pb.bit_perfect_status.intact,
                        bit_perfect_reason: pb.bit_perfect_status.reason.clone(),
                        active_output_device: pb
                            .output_device
                            .clone()
                            .unwrap_or_else(|| "System Default (Idle)".into()),
                        available_output_devices: available_devices,
                        active_resolver_source: pb.resolver_source.clone(),
                        resolver_cached_entries: res_diag.cached_entries,
                        resolver_cache_hits: res_diag.cache_hits,
                        resolver_cache_misses: res_diag.cache_misses,
                        resolver_visitor_data_present: res_diag.visitor_data_present,
                        resolver_clients: res_diag
                            .clients
                            .into_iter()
                            .map(|c| ResolverClientDiag {
                                client_name: c.label,
                                attempts: c.successes + c.failures,
                                successes: c.successes,
                                failures: c.failures,
                                consecutive_failures: c.consecutive_failures,
                                cooldown_remaining_secs: if c.in_cooldown { 60 } else { 0 },
                            })
                            .collect(),
                        cast_connected_device: cast_state.active_device.map(|d| d.name),
                        cast_discovered_count: cast_state.devices.len(),
                        cast_proxy_running: proxy_diag.is_some(),
                        cast_proxy_port: proxy_diag.as_ref().map(|d| d.port),
                        cast_proxy_active_connections: proxy_diag
                            .as_ref()
                            .map(|d| d.active_connections)
                            .unwrap_or(0),
                        cast_proxy_total_requests: proxy_diag
                            .as_ref()
                            .map(|d| d.total_requests)
                            .unwrap_or(0),
                        cast_proxy_rejected_over_limit: proxy_diag
                            .as_ref()
                            .map(|d| d.rejected_over_limit)
                            .unwrap_or(0),
                        cast_proxy_upstream_errors: proxy_diag
                            .as_ref()
                            .map(|d| d.upstream_errors)
                            .unwrap_or(0),
                        // UI populates live GPU/Visualizer/Artwork cache telemetry upon receipt.
                        gpu_quality_mode: String::new(),
                        visualizer_backend: String::new(),
                        visualizer_gpu_accelerated: false,
                        artwork_texture_count: 0,
                        artwork_texture_bytes: 0,
                        db_integrity_ok: db_ok,
                        db_foreign_key_violations: fk_violations,
                        offline_cached_tracks: cached_tracks,
                        offline_pinned_tracks: pinned_tracks,
                        offline_bytes_used: offline_bytes,
                        offline_quota_bytes: quota_bytes,
                        auth_state,
                        keyring_backend,
                    };
                    emit(&tx, &wk, AppEvent::DiagnosticsSnapshot(Box::new(snap)));
                });
                false
            }
            other => self.handle_system_or_playback_inner(other).await,
        }
    }

    async fn handle_system_or_playback_inner(&mut self, cmd: AppCommand) -> bool {
        let Self {
            db,
            http,
            innertube,
            offline_cache_dir,
            current_session,
            playback,
            os_media,
            discord_rpc,
            scrobbler,
            jam_mgr,
            last_scrobble_note,
            control_bus,
            mini_player_child,
            desktop_lyrics_child,
            lyrics_click_through,
            remote_server,
            cmd_tx_internal,
            event_tx,
            waker,
            ..
        } = self;
        match cmd {
            // --- Milestone 3: Playback, Streaming, Queue & Radio ---
            AppCommand::PlayTrack(item) => {
                playback.play_single_track(item, current_session.as_ref());
            }
            AppCommand::PlayTrackList {
                items,
                start_index,
                shuffle,
            } => {
                playback.play_track_list(items, start_index, shuffle, current_session.as_ref());
            }
            AppCommand::SelectRadioChip(params) => {
                playback.select_radio_chip(params);
            }
            AppCommand::TogglePlayPause => {
                playback.toggle_play_pause(current_session.as_ref());
            }
            AppCommand::NextTrack => {
                playback.next_track(current_session.as_ref());
            }
            AppCommand::PrevTrack => {
                playback.prev_track(current_session.as_ref());
            }
            AppCommand::SeekToMs(ms) => {
                playback.seek_to_ms(ms);
            }
            AppCommand::SetVolume(vol) => {
                playback.set_volume(vol);
            }
            AppCommand::ToggleMute => {
                playback.toggle_mute();
            }
            AppCommand::SetAudioQuality(q) => {
                playback.set_quality(q);
                playback.invalidate_resolver_cache();
            }
            AppCommand::ToggleShuffle => {
                playback.toggle_shuffle();
            }
            AppCommand::CycleRepeat => {
                playback.cycle_repeat();
            }
            AppCommand::ToggleAutoplay => {
                playback.toggle_autoplay();
            }
            AppCommand::QueueAddNext(item) => {
                if jam_mgr.state().connected {
                    jam_mgr.broadcast_queue_add(item.clone());
                }
                playback.queue_add_next(item);
            }
            AppCommand::QueueAddLast(item) => {
                if jam_mgr.state().connected {
                    jam_mgr.broadcast_queue_add(item.clone());
                }
                playback.queue_add_last(item);
            }
            AppCommand::QueueRemove(qid) => {
                playback.queue_remove(qid, current_session.as_ref());
            }
            AppCommand::QueueMove { from, to } => {
                playback.queue_move(from, to);
            }
            AppCommand::QueueJump(idx) => {
                playback.queue_jump(idx, current_session.as_ref());
            }
            AppCommand::QueueClear => {
                playback.queue_clear();
            }
            AppCommand::SetSleepTimer(mins) => {
                playback.set_sleep_timer(mins);
            }
            AppCommand::ListOutputDevices => {
                playback.list_devices();
            }
            AppCommand::SelectOutputDevice(dev) => {
                playback.select_device(dev);
            }

            // --- Milestone 4: Lyrics, Music Videos, SponsorBlock & Comments ---
            AppCommand::SaveCustomLyrics { video_id, lrc_text } => {
                playback.save_custom_lyrics(video_id, lrc_text);
            }
            AppCommand::SetMediaMode {
                mode,
                quality_height,
            } => {
                playback.set_media_mode(mode, quality_height);
            }
            AppCommand::SetSponsorBlockEnabled(enabled) => {
                playback.set_sponsorblock_enabled(enabled);
            }
            AppCommand::LoadComments(video_id) => {
                playback.load_comments(video_id);
            }

            // --- Milestone 5: Bit-Perfect Output, Sound Lab DSP & Track Overrides ---
            AppCommand::UpdateSoundLab(state) => {
                playback.update_sound_lab(state);
            }
            AppCommand::ImportApoProfile { name, text } => {
                playback.import_apo_profile(&name, &text);
            }
            AppCommand::SaveTrackOverride(ov) => {
                playback.save_track_override(ov);
            }
            AppCommand::ClearTrackOverride(video_id) => {
                playback.clear_track_override(video_id);
            }

            // --- Milestone 6: Local Hi-Res Library, Hybrid FLAC, Offline Cache & Smart Playlists ---
            AppCommand::ScanLocalFolders(folders) => {
                playback.scan_local_folders(folders);
            }
            AppCommand::LoadLocalLibrary => {
                playback.load_local_library();
            }
            AppCommand::PlayLocalFilePath(path) => {
                playback.play_dropped_local_file(path, current_session.as_ref());
            }
            AppCommand::SetHybridFlacMatching(enabled) => {
                playback.set_hybrid_flac_matching(enabled);
            }
            AppCommand::CacheTrackOffline(item) => {
                playback.cache_track_offline(item, current_session.as_ref());
            }
            AppCommand::CachePlaylistOffline(items) => {
                playback.cache_playlist_offline(items, current_session.as_ref());
            }
            AppCommand::TriggerCollection {
                browse_id,
                playlist_id,
                title,
                shuffle,
                cache_offline,
            } => {
                let api = Arc::clone(innertube);
                let tx_internal = cmd_tx_internal.clone();
                let ev_tx = event_tx.clone();
                let wk = Arc::clone(waker);
                tokio::spawn(async move {
                    let mut tracks: Vec<MediaItem> = Vec::new();
                    let mut album_title_for_tags: Option<String> = None;

                    if let Some(bid) = browse_id.as_deref()
                        && let Ok(detail) = api.browse_detail(bid, None, None).await
                    {
                        if detail.header.kind == MediaKind::Album
                            && !detail.header.title.trim().is_empty()
                        {
                            album_title_for_tags = Some(detail.header.title.clone());
                        }
                        tracks = detail
                            .tracks
                            .into_iter()
                            .filter(|t| t.video_id.is_some())
                            .collect();
                    }

                    if tracks.is_empty()
                        && let Some(pid) = playlist_id.as_deref()
                        && let Ok(wp) = api.get_watch_playlist(None, Some(pid), None, None).await
                    {
                        tracks = wp
                            .tracks
                            .into_iter()
                            .filter(|t| t.video_id.is_some())
                            .collect();
                    }

                    if tracks.is_empty() {
                        emit(
                            &ev_tx,
                            &wk,
                            AppEvent::Toast {
                                message: format!("Could not load tracks for \"{title}\"."),
                                is_error: true,
                            },
                        );
                        return;
                    }

                    if let Some(alb) = album_title_for_tags {
                        for t in &mut tracks {
                            if !t
                                .subtitle
                                .to_ascii_lowercase()
                                .contains(&alb.to_ascii_lowercase())
                            {
                                if t.subtitle.trim().is_empty() {
                                    t.subtitle = alb.clone();
                                } else {
                                    t.subtitle = format!("{} · {alb}", t.subtitle);
                                }
                            }
                        }
                    }

                    if cache_offline {
                        let _ = tx_internal.send(AppCommand::CachePlaylistOffline(tracks));
                    } else {
                        let _ = tx_internal.send(AppCommand::PlayTrackList {
                            items: tracks,
                            start_index: 0,
                            shuffle,
                        });
                    }
                });
            }
            AppCommand::RemoveOfflineEntry(video_id) => {
                playback.remove_offline_entry(video_id);
            }
            AppCommand::ClearUnpinnedOfflineCache => {
                playback.clear_unpinned_offline_cache();
            }
            AppCommand::LoadOfflineCache => {
                playback.load_offline_cache();
            }
            AppCommand::OpenOfflineCacheFolder => {
                if let Err(err) = gt_platform::open_folder_in_file_manager(offline_cache_dir) {
                    warn!("failed opening offline cache folder: {err}");
                    emit(
                        event_tx,
                        waker,
                        AppEvent::Toast {
                            message: format!("Could not open offline folder: {err}"),
                            is_error: true,
                        },
                    );
                }
            }
            AppCommand::RevealLocalFile(path) => {
                if let Err(err) =
                    gt_platform::reveal_file_in_file_manager(std::path::Path::new(&path))
                {
                    warn!(path = %path, "failed revealing local file: {err}");
                    emit(
                        event_tx,
                        waker,
                        AppEvent::Toast {
                            message: format!("Could not reveal local file: {err}"),
                            is_error: true,
                        },
                    );
                }
            }
            AppCommand::LoadSmartPlaylists => {
                playback.load_smart_playlists();
            }
            AppCommand::CreateSmartPlaylist { name, rules } => {
                playback.create_smart_playlist(name, rules);
            }
            AppCommand::DeleteSmartPlaylist(id) => {
                playback.delete_smart_playlist(id);
            }

            // --- Milestone 7: Native OS Integration, Command Palette & Social Ecosystem ---
            AppCommand::OpenDeepLink(raw_url) => {
                if let Some(action) = parse_deep_link(&raw_url) {
                    match action {
                        DeepLinkAction::PlayVideo {
                            video_id,
                            playlist_id,
                        } => {
                            let item = MediaItem {
                                kind: MediaKind::Song,
                                title: format!("YouTube Track ({video_id})"),
                                subtitle: "Playing from URL".into(),
                                video_id: Some(video_id.clone()),
                                playlist_id,
                                thumbnail_url: Some(format!(
                                    "https://i.ytimg.com/vi/{video_id}/hqdefault.jpg"
                                )),
                                ..Default::default()
                            };
                            playback.play_single_track(item, current_session.as_ref());
                        }
                        DeepLinkAction::OpenBrowse { browse_id } => {
                            let api = Arc::clone(innertube);
                            let tx = event_tx.clone();
                            let wk = Arc::clone(waker);
                            tokio::spawn(async move {
                                match api.browse_detail(&browse_id, None, None).await {
                                    Ok(page) => emit(
                                        &tx,
                                        &wk,
                                        AppEvent::DetailLoaded {
                                            page,
                                            append: false,
                                        },
                                    ),
                                    Err(err) => emit(
                                        &tx,
                                        &wk,
                                        AppEvent::Toast {
                                            message: format!("Could not open URL: {err}"),
                                            is_error: true,
                                        },
                                    ),
                                }
                            });
                        }
                        DeepLinkAction::Search { query } => {
                            emit(event_tx, waker, AppEvent::NavigateSearch(query));
                        }
                        DeepLinkAction::JoinJam {
                            server_url,
                            room_code,
                        } => {
                            let _ = cmd_tx_internal.send(AppCommand::JoinJamRoom {
                                server_url,
                                room_code,
                                display_name: "GlassTube Listener".into(),
                            });
                        }
                    }
                } else {
                    emit(
                        event_tx,
                        waker,
                        AppEvent::Toast {
                            message: "Unrecognized YouTube or glasstube:// URL.".into(),
                            is_error: true,
                        },
                    );
                }
            }
            AppCommand::RegisterUrlScheme => match register_url_scheme() {
                Ok(msg) => emit(
                    event_tx,
                    waker,
                    AppEvent::Toast {
                        message: msg,
                        is_error: false,
                    },
                ),
                Err(err) => emit(
                    event_tx,
                    waker,
                    AppEvent::Toast {
                        message: format!("URL registration failed: {err}"),
                        is_error: true,
                    },
                ),
            },
            AppCommand::LoadRecap(period) => {
                if let Some(db_ref) = db.clone() {
                    let tx = event_tx.clone();
                    let wk = Arc::clone(waker);
                    tokio::spawn(async move {
                        match db_ref.compute_recap(period).await {
                            Ok(report) => emit(&tx, &wk, AppEvent::RecapLoaded(report)),
                            Err(err) => emit(
                                &tx,
                                &wk,
                                AppEvent::Toast {
                                    message: format!("Failed loading Recap stats: {err}"),
                                    is_error: true,
                                },
                            ),
                        }
                    });
                }
            }
            AppCommand::UpdateIntegrations(cfg) => {
                discord_rpc.configure(cfg.discord_rpc_enabled, cfg.discord_client_id.clone());
                scrobbler.update_config(cfg);
                let pending = match db {
                    Some(d) => d.pending_scrobble_count().await.unwrap_or(0),
                    None => 0,
                };
                emit(
                    event_tx,
                    waker,
                    AppEvent::IntegrationStatusUpdated(IntegrationStatus {
                        os_media_backend: os_media.backend_name().to_string(),
                        discord_connected: discord_rpc.status().connected,
                        discord_status: discord_rpc.status().note,
                        pending_scrobbles: pending,
                        last_scrobble_note: last_scrobble_note.clone(),
                    }),
                );
            }
            AppCommand::FlushScrobbleQueue => {
                let sc = scrobbler.clone();
                let tx = event_tx.clone();
                let wk = Arc::clone(waker);
                let os_backend = os_media.backend_name().to_string();
                let disc_st = discord_rpc.status();
                let (flushed, remaining) = sc.flush_offline_queue().await;
                let note = format!("Flushed {flushed} scrobbles ({remaining} remaining).");
                *last_scrobble_note = Some(note.clone());
                emit(
                    &tx,
                    &wk,
                    AppEvent::IntegrationStatusUpdated(IntegrationStatus {
                        os_media_backend: os_backend,
                        discord_connected: disc_st.connected,
                        discord_status: disc_st.note,
                        pending_scrobbles: remaining,
                        last_scrobble_note: Some(note.clone()),
                    }),
                );
                emit(
                    &tx,
                    &wk,
                    AppEvent::Toast {
                        message: note,
                        is_error: false,
                    },
                );
            }
            AppCommand::HostJamRoom {
                room_code,
                display_name,
                port,
            } => match jam_mgr.host_room(room_code, display_name, port).await {
                Ok(state) => emit(
                    event_tx,
                    waker,
                    AppEvent::Toast {
                        message: state.status_message,
                        is_error: false,
                    },
                ),
                Err(err) => emit(
                    event_tx,
                    waker,
                    AppEvent::Toast {
                        message: format!("Could not host Jam Room: {err}"),
                        is_error: true,
                    },
                ),
            },
            AppCommand::JoinJamRoom {
                server_url,
                room_code,
                display_name,
            } => match jam_mgr.join_room(server_url, room_code, display_name).await {
                Ok(state) => emit(
                    event_tx,
                    waker,
                    AppEvent::Toast {
                        message: state.status_message,
                        is_error: false,
                    },
                ),
                Err(err) => emit(
                    event_tx,
                    waker,
                    AppEvent::Toast {
                        message: format!("Could not join Jam Room: {err}"),
                        is_error: true,
                    },
                ),
            },
            AppCommand::LeaveJamRoom => {
                jam_mgr.leave();
                emit(
                    event_tx,
                    waker,
                    AppEvent::Toast {
                        message: "Left Jam Room.".into(),
                        is_error: false,
                    },
                );
            }

            // --- Milestone 8: Opt-in Update Checker ---
            AppCommand::CheckForUpdates => {
                let client = http.clone();
                let tx = event_tx.clone();
                let wk = Arc::clone(waker);
                tokio::spawn(async move {
                    match check_github_release(
                        &client,
                        DEFAULT_RELEASE_REPO,
                        env!("CARGO_PKG_VERSION"),
                    )
                    .await
                    {
                        Ok(info) => {
                            let msg = info.summary.clone();
                            emit(&tx, &wk, AppEvent::UpdateCheckFinished(info));
                            emit(
                                &tx,
                                &wk,
                                AppEvent::Toast {
                                    message: msg,
                                    is_error: false,
                                },
                            );
                        }
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::Toast {
                                message: format!("Update check failed: {err}"),
                                is_error: true,
                            },
                        ),
                    }
                });
            }

            // --- Milestone 11: A-B Section Loop, Auto-DJ Harmonic Sort & Per-Device AutoEq ---
            AppCommand::SetAbLoop { start_ms, end_ms } => {
                playback.set_ab_loop(start_ms, end_ms);
            }
            AppCommand::AutoDjSortQueue => {
                playback.auto_dj_sort_queue();
            }
            AppCommand::SetAutoSwitchDeviceEq(enabled) => {
                playback.auto_switch_device_eq = enabled;
            }

            // --- Milestone 12: Playlist Importer & Artist Release Radar ---
            AppCommand::ImportPlaylistResolve { input } => {
                let client = http.clone();
                let api = Arc::clone(innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(waker);
                tokio::spawn(async move {
                    let tx_prog = tx.clone();
                    let wk_prog = Arc::clone(&wk);
                    let res = gt_innertube::resolve_playlist_import(
                        &client,
                        api,
                        &input,
                        move |matched, total, status| {
                            emit(
                                &tx_prog,
                                &wk_prog,
                                AppEvent::ImportProgress {
                                    matched,
                                    total,
                                    status,
                                },
                            );
                        },
                    )
                    .await;
                    match res {
                        Ok(preview) => {
                            let matched_ok =
                                preview.rows.iter().filter(|r| r.matched.is_some()).count();
                            let total = preview.rows.len();
                            emit(&tx, &wk, AppEvent::ImportPreviewReady(preview));
                            emit(
                                &tx,
                                &wk,
                                AppEvent::Toast {
                                    message: format!(
                                        "Matched {matched_ok} of {total} tracks on YouTube Music."
                                    ),
                                    is_error: false,
                                },
                            );
                        }
                        Err(err) => {
                            emit(
                                &tx,
                                &wk,
                                AppEvent::ImportPreviewReady(gt_core::ImportPreviewState::default()),
                            );
                            emit(
                                &tx,
                                &wk,
                                AppEvent::Toast {
                                    message: err,
                                    is_error: true,
                                },
                            );
                        }
                    }
                });
            }
            AppCommand::ImportPlaylistCommit {
                title,
                privacy,
                items,
                queue_only,
            } => {
                let playable: Vec<gt_core::MediaItem> =
                    items.into_iter().filter(|i| i.video_id.is_some()).collect();
                if playable.is_empty() {
                    emit(
                        event_tx,
                        waker,
                        AppEvent::Toast {
                            message: "No matched tracks selected to import.".into(),
                            is_error: true,
                        },
                    );
                } else if queue_only || current_session.is_none() {
                    let count = playable.len();
                    playback.play_track_list(playable, 0, false, current_session.as_ref());
                    emit(
                        event_tx,
                        waker,
                        AppEvent::Toast {
                            message: format!("Loaded {count} imported tracks into queue."),
                            is_error: false,
                        },
                    );
                } else {
                    let api = Arc::clone(innertube);
                    let tx = event_tx.clone();
                    let wk = Arc::clone(waker);
                    let video_ids: Vec<String> =
                        playable.iter().filter_map(|i| i.video_id.clone()).collect();
                    let pl_title = if title.trim().is_empty() {
                        "Imported Playlist".to_string()
                    } else {
                        title.trim().to_string()
                    };
                    tokio::spawn(async move {
                        let initial_batch: Vec<String> =
                            video_ids.iter().take(40).cloned().collect();
                        match api
                            .create_playlist(
                                &pl_title,
                                "Imported with GlassTube",
                                privacy,
                                &initial_batch,
                            )
                            .await
                        {
                            Ok(pl_id) => {
                                if video_ids.len() > 40 {
                                    for chunk in video_ids[40..].chunks(40) {
                                        let _ = api.add_to_playlist(&pl_id, chunk).await;
                                    }
                                }
                                if let Ok(feed) = api
                                    .browse_library(gt_core::LibraryTab::Playlists, None)
                                    .await
                                {
                                    emit(
                                        &tx,
                                        &wk,
                                        AppEvent::LibraryLoaded {
                                            tab: gt_core::LibraryTab::Playlists,
                                            page: feed,
                                            append: false,
                                        },
                                    );
                                }
                                emit(
                                    &tx,
                                    &wk,
                                    AppEvent::Toast {
                                        message: format!(
                                            "Created \"{pl_title}\" with {} tracks on YouTube Music!",
                                            video_ids.len()
                                        ),
                                        is_error: false,
                                    },
                                );
                            }
                            Err(err) => {
                                emit(
                                    &tx,
                                    &wk,
                                    AppEvent::Toast {
                                        message: format!("Playlist import failed: {err}"),
                                        is_error: true,
                                    },
                                );
                            }
                        }
                    });
                }
            }
            AppCommand::LoadReleaseRadar { force_refresh } => {
                let api = Arc::clone(innertube);
                let db_opt = db.clone();
                let signed_in = current_session.is_some();
                let tx = event_tx.clone();
                let wk = Arc::clone(waker);
                tokio::spawn(async move {
                    if !force_refresh
                        && let Some(db) = &db_opt
                        && let Ok(Some(cached)) = db.load_release_radar(21_600).await
                    {
                        emit(&tx, &wk, AppEvent::ReleaseRadarLoaded(Some(cached)));
                        return;
                    }

                    let mut subscribed: Vec<(String, Option<String>)> = Vec::new();
                    if signed_in
                        && let Ok(artists_feed) =
                            api.browse_library(gt_core::LibraryTab::Artists, None).await
                    {
                        for shelf in artists_feed.shelves {
                            for item in shelf.items {
                                let bid = item
                                    .browse_id
                                    .or(item.artist_browse_id)
                                    .filter(|b| b.starts_with("UC"));
                                subscribed.push((item.title, bid));
                            }
                        }
                    }

                    let top_names = if let Some(db) = &db_opt {
                        db.top_listened_artists(8).await.unwrap_or_default()
                    } else {
                        Vec::new()
                    };

                    let radar = gt_innertube::build_release_radar(api, subscribed, top_names).await;
                    if let (Some(shelf), Some(db)) = (&radar, &db_opt) {
                        let _ = db.save_release_radar(shelf).await;
                    }
                    emit(&tx, &wk, AppEvent::ReleaseRadarLoaded(radar));
                });
            }

            // --- Milestone 13: System Tray, Floating Mini-Player & Desktop Floating Lyrics ---
            AppCommand::ToggleMiniPlayer => {
                if child_is_alive(mini_player_child) {
                    kill_child(mini_player_child);
                } else if let Some(bus) = control_bus {
                    match spawn_companion("--mini-player", bus.port()) {
                        Ok(child) => {
                            *mini_player_child = Some(child);
                            bus.publish(build_control_bus_snapshot(
                                playback,
                                *lyrics_click_through,
                            ))
                            .await;
                        }
                        Err(err) => {
                            emit(
                                event_tx,
                                waker,
                                AppEvent::Toast {
                                    message: format!("Could not open Floating Mini-Player: {err}"),
                                    is_error: true,
                                },
                            );
                        }
                    }
                }
                emit(
                    event_tx,
                    waker,
                    AppEvent::CompanionStatusChanged {
                        mini_player_open: child_is_alive(mini_player_child),
                        desktop_lyrics_open: child_is_alive(desktop_lyrics_child),
                        lyrics_click_through: *lyrics_click_through,
                    },
                );
            }
            AppCommand::ToggleDesktopLyrics => {
                if child_is_alive(desktop_lyrics_child) {
                    kill_child(desktop_lyrics_child);
                    *lyrics_click_through = false;
                } else if let Some(bus) = control_bus {
                    match spawn_companion("--desktop-lyrics", bus.port()) {
                        Ok(child) => {
                            *desktop_lyrics_child = Some(child);
                            bus.publish(build_control_bus_snapshot(
                                playback,
                                *lyrics_click_through,
                            ))
                            .await;
                        }
                        Err(err) => {
                            emit(
                                event_tx,
                                waker,
                                AppEvent::Toast {
                                    message: format!(
                                        "Could not open Desktop Floating Lyrics: {err}"
                                    ),
                                    is_error: true,
                                },
                            );
                        }
                    }
                }
                emit(
                    event_tx,
                    waker,
                    AppEvent::CompanionStatusChanged {
                        mini_player_open: child_is_alive(mini_player_child),
                        desktop_lyrics_open: child_is_alive(desktop_lyrics_child),
                        lyrics_click_through: *lyrics_click_through,
                    },
                );
            }
            AppCommand::ToggleLyricsClickThrough => {
                *lyrics_click_through = !*lyrics_click_through;
                if let Some(bus) = control_bus {
                    bus.publish(build_control_bus_snapshot(playback, *lyrics_click_through))
                        .await;
                }
                emit(
                    event_tx,
                    waker,
                    AppEvent::CompanionStatusChanged {
                        mini_player_open: child_is_alive(mini_player_child),
                        desktop_lyrics_open: child_is_alive(desktop_lyrics_child),
                        lyrics_click_through: *lyrics_click_through,
                    },
                );
                emit(
                    event_tx,
                    waker,
                    AppEvent::Toast {
                        message: if *lyrics_click_through {
                            "Floating Lyrics locked (click-through). Unlock anytime from Tray or Settings."
                                .into()
                        } else {
                            "Floating Lyrics unlocked for dragging.".into()
                        },
                        is_error: false,
                    },
                );
            }
            AppCommand::ShowMainWindow => {
                emit(event_tx, waker, AppEvent::ShowMainWindow);
            }
            AppCommand::QuitApp => {
                if let Some(srv) = remote_server.take() {
                    srv.stop();
                }
                kill_child(mini_player_child);
                kill_child(desktop_lyrics_child);
                emit(event_tx, waker, AppEvent::ForceQuit);
                return true;
            }

            // --- Milestone 14: Phone LAN Web Remote & OBS Streamer Overlay ---
            AppCommand::SetRemoteServer { enabled, port, pin } => {
                if let Some(srv) = remote_server.take() {
                    srv.stop();
                }
                if enabled {
                    if let Some(bus) = control_bus {
                        match RemoteServerHandle::start(bus.clone(), port, pin).await {
                            Ok(handle) => {
                                let status = handle.status.clone();
                                let url = status.remote_url.clone();
                                *remote_server = Some(handle);
                                emit(event_tx, waker, AppEvent::RemoteServerUpdated(status));
                                emit(
                                    event_tx,
                                    waker,
                                    AppEvent::Toast {
                                        message: format!("LAN Remote & OBS Overlay live at {url}"),
                                        is_error: false,
                                    },
                                );
                            }
                            Err(err) => {
                                emit(
                                    event_tx,
                                    waker,
                                    AppEvent::RemoteServerUpdated(RemoteServerStatus {
                                        running: false,
                                        error: Some(err.to_string()),
                                        ..Default::default()
                                    }),
                                );
                                emit(
                                    event_tx,
                                    waker,
                                    AppEvent::Toast {
                                        message: format!("Could not start LAN Remote: {err}"),
                                        is_error: true,
                                    },
                                );
                            }
                        }
                    }
                } else {
                    emit(
                        event_tx,
                        waker,
                        AppEvent::RemoteServerUpdated(RemoteServerStatus::default()),
                    );
                }
            }

            // --- Milestone 17: Playback Health Check & Diagnostics ---
            AppCommand::RunPlaybackHealthCheck => {
                let http_c = http.clone();
                let session_c = current_session.clone();
                let tx = event_tx.clone();
                let wk = Arc::clone(waker);
                tokio::spawn(async move {
                    let resolver = gt_resolver::CompositeResolver::new(http_c.clone());
                    let report = gt_resolver::run_playback_health_check(
                        &http_c,
                        &resolver,
                        session_c.as_ref(),
                        None,
                    )
                    .await;
                    let is_err = !report.healthy;
                    let toast_msg = if report.healthy {
                        format!("Playback Health Check passed ({} ms)", report.latency_ms)
                    } else {
                        format!(
                            "Playback Health Check failed: {}",
                            report
                                .error_category
                                .as_deref()
                                .unwrap_or("Stream resolution failed")
                        )
                    };
                    emit(&tx, &wk, AppEvent::PlaybackHealthUpdated(report));
                    emit(
                        &tx,
                        &wk,
                        AppEvent::Toast {
                            message: toast_msg,
                            is_error: is_err,
                        },
                    );
                });
            }

            // --- Milestone 20: Advanced Playlist Intelligence ---
            AppCommand::PreviewPlaylistIntelligence(config) => {
                playback.run_playlist_intelligence(config, false);
            }
            AppCommand::ApplyPlaylistIntelligence(config) => {
                playback.run_playlist_intelligence(config, true);
            }

            // --- Milestone 21: Local-First Music Discovery Engine ---
            AppCommand::LoadDiscoveryHub { force_refresh } => {
                let api = Arc::clone(innertube);
                let db_opt = db.clone();
                let signed_in = current_session.is_some();
                let tx = event_tx.clone();
                let wk = Arc::clone(waker);
                tokio::spawn(async move {
                    // 1. Always compute fresh local SQLite profile immediately (0 network latency).
                    let local_profile = if let Some(db) = &db_opt {
                        db.compute_local_discovery().await.unwrap_or_default()
                    } else {
                        gt_core::LocalDiscoveryProfile::default()
                    };

                    // 2. If a fresh online cache exists and user did not force refresh, blend with
                    //    fresh local profile and return immediately!
                    if !force_refresh
                        && let Some(db) = &db_opt
                        && let Ok(Some(mut cached)) = db.load_discovery_hub_cache(14_400).await
                    {
                        cached.local_profile = local_profile.clone();
                        let mut combined = local_profile.local_playlists.clone();
                        for pl in cached.discovery_playlists {
                            if !pl.is_local_first {
                                combined.push(pl);
                            }
                        }
                        cached.discovery_playlists = combined;
                        emit(&tx, &wk, AppEvent::DiscoveryHubLoaded(Box::new(cached)));
                        return;
                    }

                    // 3. Emit instant local-first Discovery Hub right away before fetching online shelves!
                    let instant_local = gt_core::DiscoveryHubData {
                        discovery_playlists: local_profile.local_playlists.clone(),
                        local_profile: local_profile.clone(),
                        online_enriched: false,
                        last_updated_label: "Loading…".to_string(),
                        ..Default::default()
                    };
                    emit(
                        &tx,
                        &wk,
                        AppEvent::DiscoveryHubLoaded(Box::new(instant_local)),
                    );

                    // 4. Augment with Similar Artists, Recently Released Albums & History Radio!
                    let mut subscribed: Vec<(String, Option<String>)> = Vec::new();
                    if signed_in
                        && let Ok(artists_feed) =
                            api.browse_library(gt_core::LibraryTab::Artists, None).await
                    {
                        for shelf in artists_feed.shelves {
                            for item in shelf.items {
                                let bid = item
                                    .browse_id
                                    .or(item.artist_browse_id)
                                    .filter(|b| b.starts_with("UC"));
                                subscribed.push((item.title, bid));
                            }
                        }
                    }

                    let recent_ids = if let Some(db) = &db_opt {
                        db.recent_played_video_ids(40).await.unwrap_or_default()
                    } else {
                        std::collections::HashSet::new()
                    };

                    let mut hub = gt_innertube::build_discovery_hub(
                        api,
                        local_profile,
                        subscribed,
                        recent_ids,
                    )
                    .await;
                    hub.last_updated_label = chrono::Local::now().format("%H:%M").to_string();
                    if let Some(db) = &db_opt {
                        let _ = db.save_discovery_hub_cache(&hub).await;
                    }
                    emit(&tx, &wk, AppEvent::DiscoveryHubLoaded(Box::new(hub)));
                });
            }
            AppCommand::ExploreGenre { genre } => {
                let api = Arc::clone(innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(waker);
                tokio::spawn(async move {
                    let result = gt_innertube::explore_genre_catalog(api, &genre).await;
                    emit(&tx, &wk, AppEvent::GenreExplorationLoaded(result));
                });
            }
            _ => {}
        }
        false
    }
}
