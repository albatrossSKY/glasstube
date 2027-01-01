use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Child;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gt_artwork::ArtworkCache;
use gt_audio::EngineEvent;
use gt_auth::{SessionStore, verify_and_discover_accounts};
use gt_config::AppPaths;
use gt_core::{
    AlarmSourceKind, AppCommand, AppEvent, AudioQuality, AuthSession, AuthStatus, DetailPage,
    IntegrationConfig, IntegrationStatus, PlaybackStatus, RemoteServerStatus, SearchFilter,
    WakeAlarm,
};
use gt_db::Database;
use gt_innertube::InnerTubeClient;
use gt_integrations::{
    ControlBus, ControlBusCommand, DiscordRpcClient, JamIncoming, JamManager, RemoteServerHandle,
    ScrobbleManager, ScrobbleTrack,
};
use gt_platform::{OsMediaController, OsMediaEvent};
use gt_ui::SharedWaker;
use parking_lot::Mutex;
use tokio::sync::Semaphore;
use tracing::{error, info, warn};

use crate::alarms::AlarmScheduler;
use crate::companions::{build_control_bus_snapshot, child_is_alive, kill_child};
use crate::emit;
use crate::playback::PlaybackController;

/// Startup configuration passed from `main()` into the Tokio backend runtime thread.
pub(crate) struct BackendStartConfig {
    pub paths: AppPaths,
    pub store: Arc<dyn SessionStore>,
    pub initial_session: Option<AuthSession>,
    pub initial_volume: f32,
    pub initial_quality: AudioQuality,
    pub initial_sponsorblock: bool,
    pub initial_bit_perfect: bool,
    pub initial_hybrid: bool,
    pub initial_precache: bool,
    pub initial_quota_mb: u64,
    pub initial_integrations: IntegrationConfig,
    pub initial_remote: (bool, u16, String),
    pub check_updates_startup: bool,
    pub startup_deep_link: Option<String>,
    pub instance_rx: Option<mpsc::Receiver<String>>,
    pub cmd_rx: mpsc::Receiver<AppCommand>,
    pub event_tx: mpsc::Sender<AppEvent>,
    pub waker: SharedWaker,
}

/// Shared backend runtime state owned by the Tokio event loop and manipulated by command modules.
pub(crate) struct BackendState {
    pub(crate) db: Option<Arc<Database>>,
    pub(crate) http: reqwest::Client,
    pub(crate) innertube: Arc<InnerTubeClient>,
    pub(crate) artwork_cache: Arc<ArtworkCache>,
    pub(crate) artwork_sem: Arc<Semaphore>,
    pub(crate) detail_cache: Arc<Mutex<HashMap<String, (Instant, DetailPage)>>>,
    pub(crate) store: Arc<dyn SessionStore>,
    pub(crate) auth_profile_dir: PathBuf,
    pub(crate) offline_cache_dir: PathBuf,
    pub(crate) backend_name: String,
    pub(crate) current_session: Option<AuthSession>,
    pub(crate) cookie_sync_ticks: u32,
    pub(crate) playback: PlaybackController,
    pub(crate) os_media: OsMediaController,
    pub(crate) discord_rpc: DiscordRpcClient,
    pub(crate) scrobbler: ScrobbleManager,
    pub(crate) jam_mgr: JamManager,
    pub(crate) scrobble_state: Option<(String, bool, bool, i64)>,
    pub(crate) last_scrobble_note: Option<String>,
    pub(crate) control_bus: Option<ControlBus>,
    pub(crate) mini_player_child: Option<Child>,
    pub(crate) desktop_lyrics_child: Option<Child>,
    pub(crate) lyrics_click_through: bool,
    pub(crate) remote_server: Option<RemoteServerHandle>,
    pub(crate) alarm_scheduler: AlarmScheduler,
    pub(crate) alarm_fade_done: bool,
    pub(crate) cast_mgr: gt_cast::CastManager,
    pub(crate) last_cast_video_id: Option<String>,
    pub(crate) cmd_tx_internal: tokio::sync::mpsc::UnboundedSender<AppCommand>,
    pub(crate) event_tx: mpsc::Sender<AppEvent>,
    pub(crate) waker: SharedWaker,
}

pub(crate) async fn run_backend_loop(cfg: BackendStartConfig) {
    let BackendStartConfig {
        paths,
        store,
        mut initial_session,
        initial_volume,
        initial_quality,
        initial_sponsorblock,
        initial_bit_perfect,
        initial_hybrid,
        initial_precache,
        initial_quota_mb,
        initial_integrations,
        initial_remote,
        check_updates_startup,
        startup_deep_link,
        instance_rx,
        cmd_rx,
        event_tx,
        waker,
    } = cfg;

    let db = match Database::open_with_recovery(&paths.database_file()).await {
        Ok((db, recovered)) => {
            if recovered {
                warn!("SQLite database was automatically recovered from corruption on startup");
                emit(
                    &event_tx,
                    &waker,
                    AppEvent::Toast {
                        message: "Database integrity issue repaired automatically on startup."
                            .into(),
                        is_error: false,
                    },
                );
            }
            Some(Arc::new(db))
        }
        Err(err) => {
            error!("failed opening SQLite database: {err:#}");
            None
        }
    };

    let http = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(18))
        .pool_max_idle_per_host(16)
        .tcp_nodelay(true)
        .build()
        .expect("failed building reqwest API HTTP client");

    let art_http = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(12))
        .pool_max_idle_per_host(24)
        .tcp_nodelay(true)
        .build()
        .expect("failed building reqwest artwork HTTP client");

    let innertube = Arc::new(InnerTubeClient::new(http.clone(), initial_session.clone()));
    let artwork_cache = Arc::new(ArtworkCache::new(art_http, paths.artwork_cache_dir()));
    let artwork_sem = Arc::new(Semaphore::new(20));
    let detail_cache: Arc<Mutex<HashMap<String, (Instant, DetailPage)>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let backend_name = store.backend_name().to_string();

    let (mut playback, channels) = PlaybackController::new(
        http.clone(),
        tokio::runtime::Handle::current(),
        Arc::clone(&innertube),
        db.clone(),
        paths.offline_cache_dir(),
        initial_quota_mb,
        initial_hybrid,
        initial_precache,
        initial_volume,
        initial_quality,
        initial_sponsorblock,
        initial_bit_perfect,
        event_tx.clone(),
        Arc::clone(&waker),
    )
    .expect("failed starting GlassTube playback controller");
    playback.load_startup_sound_lab().await;
    playback.load_offline_cache();
    let eng_rx = channels.engine_rx;
    let mut radio_rx = channels.radio_rx;
    let mut enrich_rx = channels.enrich_rx;

    let (async_eng_tx, mut async_eng_rx) = tokio::sync::mpsc::unbounded_channel::<EngineEvent>();
    std::thread::Builder::new()
        .name("gt-engine-bridge".into())
        .spawn(move || {
            while let Ok(ev) = eng_rx.recv() {
                if async_eng_tx.send(ev).is_err() {
                    break;
                }
            }
        })
        .expect("failed spawning engine event bridge thread");

    let auth_profile_dir = paths.data_dir.join("auth_profile");
    let offline_cache_dir = paths.offline_cache_dir();

    // Hydrate cached accounts from SQLite merged with keyring accounts immediately so the
    // signed-in header shows all personal & Brand Accounts right away (even offline or during rotation).
    if let Some(session) = initial_session.as_mut() {
        let cached_accounts = match &db {
            Some(db) => db.list_accounts().await.unwrap_or_default(),
            None => Vec::new(),
        };
        let merged = gt_auth::merge_discovered_accounts(
            &session.accounts,
            &cached_accounts,
            &session.auth_user,
            session.page_id.as_deref(),
        );
        if !merged.is_empty() {
            session.accounts = merged.clone();
            let active = session.active_account().cloned();
            emit(
                &event_tx,
                &waker,
                AppEvent::AuthChanged(AuthStatus::SignedIn {
                    active_account: active,
                    accounts: merged,
                    keyring_backend: backend_name.clone(),
                }),
            );
        }
    }

    // Silently refresh stored session metadata and rotated cookies on startup.
    // IMPORTANT: Never automatically clear stored credentials or force Sign Out on startup
    // failure — Google frequently rotates short-lived cookies between app updates/restarts
    // while the underlying SAPISID/SID session remains usable. Credentials are cleared ONLY
    // when the user explicitly clicks Sign Out.
    if let Some(mut session) = initial_session.clone() {
        match verify_and_discover_accounts(&http, &mut session).await {
            Ok(accounts) => {
                info!(
                    count = accounts.len(),
                    "verified stored YouTube Music session"
                );
                let _ = store.save(&session);
                if let Some(db) = &db {
                    let _ = db.save_accounts(&accounts).await;
                }
                let active = session.active_account().cloned();
                innertube.set_session(Some(session.clone()));
                initial_session = Some(session);
                emit(
                    &event_tx,
                    &waker,
                    AppEvent::AuthChanged(AuthStatus::SignedIn {
                        active_account: active,
                        accounts,
                        keyring_backend: backend_name.clone(),
                    }),
                );
            }
            Err(err) => {
                warn!(
                    "startup session verification could not refresh account header (keeping stored session): {err}"
                );
                // Persist any rotated Set-Cookie values we may have received during the refresh attempt.
                let _ = store.save(&session);
                innertube.set_session(Some(session.clone()));
                initial_session = Some(session);
            }
        }
    }

    let (async_tx, mut async_rx) = tokio::sync::mpsc::unbounded_channel::<AppCommand>();
    let cmd_tx_internal = async_tx.clone();
    std::thread::Builder::new()
        .name("gt-cmd-bridge".into())
        .spawn(move || {
            while let Ok(cmd) = cmd_rx.recv() {
                if async_tx.send(cmd).is_err() {
                    break;
                }
            }
        })
        .expect("failed spawning command bridge thread");

    // Forward deep links and focus requests from secondary instances into the running app.
    if let Some(inst_rx) = instance_rx {
        let tx_inst = cmd_tx_internal.clone();
        let _ = std::thread::Builder::new()
            .name("gt-instance-bridge".into())
            .spawn(move || {
                while let Ok(msg) = inst_rx.recv() {
                    let cmd = if msg == "FOCUS" {
                        AppCommand::ShowMainWindow
                    } else {
                        AppCommand::OpenDeepLink(msg)
                    };
                    if tx_inst.send(cmd).is_err() {
                        break;
                    }
                }
            });
    }
    if let Some(link) = startup_deep_link {
        let _ = cmd_tx_internal.send(AppCommand::OpenDeepLink(link));
    }
    if check_updates_startup {
        let _ = cmd_tx_internal.send(AppCommand::CheckForUpdates);
    }
    let _ = cmd_tx_internal.send(AppCommand::LoadOfflineCache);

    // Native OS Media Controls, Discord RPC, Scrobbler & Jam Rooms.
    let (os_media, os_media_rx) = OsMediaController::start();
    let (async_os_tx, mut async_os_rx) = tokio::sync::mpsc::unbounded_channel::<OsMediaEvent>();
    let _ = std::thread::Builder::new()
        .name("gt-os-media-bridge".into())
        .spawn(move || {
            while let Ok(ev) = os_media_rx.recv() {
                if async_os_tx.send(ev).is_err() {
                    break;
                }
            }
        });

    let discord_rpc = DiscordRpcClient::new(
        initial_integrations.discord_rpc_enabled,
        initial_integrations.discord_client_id.clone(),
    );
    let scrobbler = ScrobbleManager::new(http.clone(), db.clone(), initial_integrations);
    let (jam_mgr, mut jam_rx) = JamManager::new();

    let init_pending = match &db {
        Some(d) => d.pending_scrobble_count().await.unwrap_or(0),
        None => 0,
    };
    emit(
        &event_tx,
        &waker,
        AppEvent::IntegrationStatusUpdated(IntegrationStatus {
            os_media_backend: os_media.backend_name().to_string(),
            discord_connected: discord_rpc.status().connected,
            discord_status: discord_rpc.status().note,
            pending_scrobbles: init_pending,
            last_scrobble_note: None,
        }),
    );

    // Local Companion Control Bus (Floating Mini-Player, Desktop Lyrics & Phone LAN Web Remote).
    let (control_bus, mut bus_cmd_rx) = match ControlBus::start().await {
        Ok((bus, rx)) => {
            info!(
                port = bus.port(),
                "started Companion ControlBus WebSocket hub"
            );
            (Some(bus), Some(rx))
        }
        Err(err) => {
            warn!("could not start Companion ControlBus: {err}");
            (None, None)
        }
    };

    let mut remote_server: Option<RemoteServerHandle> = None;
    if initial_remote.0
        && let Some(bus) = &control_bus
    {
        match RemoteServerHandle::start(bus.clone(), initial_remote.1, initial_remote.2).await {
            Ok(handle) => {
                emit(
                    &event_tx,
                    &waker,
                    AppEvent::RemoteServerUpdated(handle.status.clone()),
                );
                remote_server = Some(handle);
            }
            Err(err) => {
                warn!("failed starting LAN Remote server on startup: {err}");
                emit(
                    &event_tx,
                    &waker,
                    AppEvent::RemoteServerUpdated(RemoteServerStatus {
                        running: false,
                        error: Some(err.to_string()),
                        ..Default::default()
                    }),
                );
            }
        }
    }

    let mut alarm_scheduler = AlarmScheduler::default();
    if let Some(d) = &db
        && let Ok(saved_alarms) = d.list_alarms().await
    {
        alarm_scheduler.set_alarms(saved_alarms.clone());
        emit(&event_tx, &waker, AppEvent::AlarmsLoaded(saved_alarms));
    }

    let cast_mgr = gt_cast::CastManager::new(http.clone()).await;

    let mut state = BackendState {
        db,
        http,
        innertube,
        artwork_cache,
        artwork_sem,
        detail_cache,
        store,
        auth_profile_dir,
        offline_cache_dir,
        backend_name,
        current_session: initial_session,
        cookie_sync_ticks: 0,
        playback,
        os_media,
        discord_rpc,
        scrobbler,
        jam_mgr,
        scrobble_state: None,
        last_scrobble_note: None,
        control_bus,
        mini_player_child: None,
        desktop_lyrics_child: None,
        lyrics_click_through: false,
        remote_server,
        alarm_scheduler,
        alarm_fade_done: false,
        cast_mgr,
        last_cast_video_id: None,
        cmd_tx_internal,
        event_tx,
        waker,
    };

    let mut sleep_ticker = tokio::time::interval(Duration::from_secs(1));
    let mut bus_ticker = tokio::time::interval(Duration::from_millis(80));

    loop {
        tokio::select! {
            _ = bus_ticker.tick(), if state.control_bus.is_some() || (state.alarm_scheduler.is_fading() && !state.alarm_fade_done) => {
                if state.alarm_scheduler.is_fading()
                    && !state.alarm_fade_done
                    && let Some((vol, _st, done)) = state.alarm_scheduler.tick_fade()
                {
                    state.playback.set_volume(vol);
                    if done {
                        state.alarm_fade_done = true;
                    }
                }
                if let Some(bus) = &state.control_bus {
                    let snap = build_control_bus_snapshot(&state.playback, state.lyrics_click_through);
                    bus.publish(snap).await;
                }
            }
            Some(bus_cmd) = async {
                match bus_cmd_rx.as_mut() {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                state.handle_control_bus_command(bus_cmd).await;
            }
            _ = sleep_ticker.tick() => {
                state.tick_periodic().await;
            }
            Some(os_ev) = async_os_rx.recv() => {
                state.handle_os_media_event(os_ev);
            }
            Some(jam_ev) = jam_rx.recv() => {
                state.handle_jam_event(jam_ev);
            }
            Some(eng_ev) = async_eng_rx.recv() => {
                state.playback.handle_engine_event(eng_ev, state.current_session.as_ref());
            }
            Some(wp) = radio_rx.recv() => {
                state.playback.apply_watch_playlist(wp);
            }
            Some(enrich) = enrich_rx.recv() => {
                state.playback.handle_enrichment(enrich);
            }
            maybe_cmd = async_rx.recv() => {
                let Some(cmd) = maybe_cmd else { break };
                if let Some(remaining) = state.handle_browse_or_auth(cmd).await
                    && state.handle_system_or_playback(remaining).await
                {
                    break;
                }
            }
        }
    }

    // Flush any rotated Google cookies captured during this session to the OS keyring before exit.
    if let Some(updated) = state.innertube.take_session_if_dirty() {
        let _ = state.store.save(&updated);
    }

    state.cast_mgr.disconnect().await;
    if let Some(srv) = state.remote_server.take() {
        srv.stop();
    }
    kill_child(&mut state.mini_player_child);
    kill_child(&mut state.desktop_lyrics_child);
}

impl BackendState {
    async fn handle_control_bus_command(&mut self, bus_cmd: ControlBusCommand) {
        match bus_cmd {
            ControlBusCommand::TogglePlayPause => {
                self.playback
                    .toggle_play_pause(self.current_session.as_ref());
            }
            ControlBusCommand::NextTrack => {
                self.playback.next_track(self.current_session.as_ref());
            }
            ControlBusCommand::PrevTrack => {
                self.playback.prev_track(self.current_session.as_ref());
            }
            ControlBusCommand::SeekToMs { position_ms } => {
                self.playback.seek_to_ms(position_ms);
            }
            ControlBusCommand::SetVolume { volume } => {
                self.playback.set_volume(volume.clamp(0.0, 1.0));
            }
            ControlBusCommand::ToggleMute => {
                self.playback.toggle_mute();
            }
            ControlBusCommand::QueueJump { index } => {
                self.playback
                    .queue_jump(index, self.current_session.as_ref());
            }
            ControlBusCommand::FocusMainWindow => {
                emit(&self.event_tx, &self.waker, AppEvent::ShowMainWindow);
            }
            ControlBusCommand::SetLyricsClickThrough { locked } => {
                self.lyrics_click_through = locked;
                if let Some(bus) = &self.control_bus {
                    bus.publish(build_control_bus_snapshot(
                        &self.playback,
                        self.lyrics_click_through,
                    ))
                    .await;
                }
                emit(
                    &self.event_tx,
                    &self.waker,
                    AppEvent::CompanionStatusChanged {
                        mini_player_open: child_is_alive(&mut self.mini_player_child),
                        desktop_lyrics_open: child_is_alive(&mut self.desktop_lyrics_child),
                        lyrics_click_through: self.lyrics_click_through,
                    },
                );
            }
            ControlBusCommand::SearchAndPlay { query } => {
                let api = Arc::clone(&self.innertube);
                let tx_internal = self.cmd_tx_internal.clone();
                tokio::spawn(async move {
                    if let Ok(page) = api.search(&query, SearchFilter::Songs, None).await
                        && let Some(item) = page
                            .shelves
                            .into_iter()
                            .flat_map(|s| s.items)
                            .find(|i| i.video_id.is_some())
                    {
                        let _ = tx_internal.send(AppCommand::PlayTrack(item));
                    }
                });
            }
            ControlBusCommand::SearchQuery { query } => {
                let _ = self.cmd_tx_internal.send(AppCommand::Search {
                    query,
                    filter: SearchFilter::All,
                    continuation: None,
                });
            }
        }
    }

    async fn tick_periodic(&mut self) {
        // Reap companion child windows if closed directly by the user and sync UI pills.
        let mini_was = self.mini_player_child.is_some();
        let lyrics_was = self.desktop_lyrics_child.is_some();
        let mini_alive = child_is_alive(&mut self.mini_player_child);
        let lyrics_alive = child_is_alive(&mut self.desktop_lyrics_child);
        if mini_was != mini_alive || lyrics_was != lyrics_alive {
            if !lyrics_alive {
                self.lyrics_click_through = false;
            }
            emit(
                &self.event_tx,
                &self.waker,
                AppEvent::CompanionStatusChanged {
                    mini_player_open: mini_alive,
                    desktop_lyrics_open: lyrics_alive,
                    lyrics_click_through: self.lyrics_click_through,
                },
            );
        }

        self.playback.tick_sleep_timer();

        // Periodically flush rotated Google session cookies (Set-Cookie updates from InnerTube)
        // back to the OS keyring so long-running sessions stay fresh across restarts & updates.
        self.cookie_sync_ticks = self.cookie_sync_ticks.wrapping_add(1);
        if self.cookie_sync_ticks.is_multiple_of(30)
            && let Some(updated) = self.innertube.take_session_if_dirty()
        {
            self.current_session = Some(updated.clone());
            let _ = self.store.save(&updated);
        }

        // Milestone 18: Poll Wake-Up Alarms (works even while minimized to System Tray).
        let (due_alarms, disabled_oneshots) = self.alarm_scheduler.poll_due(chrono::Local::now());
        if !disabled_oneshots.is_empty() {
            if let Some(db) = &self.db {
                for id in disabled_oneshots {
                    let _ = db.set_alarm_enabled(id, false).await;
                }
            }
            emit(
                &self.event_tx,
                &self.waker,
                AppEvent::AlarmsLoaded(self.alarm_scheduler.alarms.clone()),
            );
        }
        for alarm in due_alarms {
            self.trigger_wake_alarm(alarm);
        }
        if self.alarm_scheduler.is_fading()
            && let Some((_vol, ui_state, _done)) = self.alarm_scheduler.tick_fade()
        {
            emit(
                &self.event_tx,
                &self.waker,
                AppEvent::ActiveAlarmUpdated(Some(ui_state)),
            );
        }

        // Milestone 19: Keep active Cast speaker/TV synced with the current track & poll live position.
        if self.cast_mgr.is_connected() {
            let cur_vid = self
                .playback
                .current_media_item()
                .and_then(|it| it.video_id.clone());
            if cur_vid.is_some() && cur_vid != self.last_cast_video_id {
                self.cast_current_track_if_connected().await;
            }
            if let Some(st) = self.cast_mgr.poll_status().await {
                emit(&self.event_tx, &self.waker, AppEvent::CastStateUpdated(st));
            }
        }
        let current_item = self.playback.current_media_item().cloned();
        let snap = self.playback.current_snapshot().clone();
        self.os_media.update_playback(current_item.as_ref(), &snap);
        self.discord_rpc
            .update_from_snapshot(current_item.as_ref(), &snap);
        self.jam_mgr
            .broadcast_snapshot(current_item.as_ref(), &snap);

        // Automatic Scrobble lifecycle (Now Playing + Scrobble at 50% or 4 minutes).
        if let Some(track_item) = &current_item
            && let Some(vid) = track_item.video_id.as_ref()
            && snap.status == PlaybackStatus::Playing
        {
            let reset = self
                .scrobble_state
                .as_ref()
                .is_none_or(|(prev_vid, _, _, _)| prev_vid != vid);
            if reset {
                self.scrobble_state =
                    Some((vid.clone(), false, false, chrono::Utc::now().timestamp()));
            }
            if let Some((_, np_sent, scrobbled, started_at)) = self.scrobble_state.as_mut() {
                let st = ScrobbleTrack::from_media(
                    &track_item.title,
                    &track_item.subtitle,
                    snap.duration_ms,
                );
                if !*np_sent {
                    *np_sent = true;
                    let sc = self.scrobbler.clone();
                    let st_np = st.clone();
                    tokio::spawn(async move {
                        sc.update_now_playing(&st_np).await;
                    });
                }
                let threshold_ms = if snap.duration_ms >= 30_000 {
                    (snap.duration_ms / 2).clamp(30_000, 240_000)
                } else {
                    30_000
                };
                if !*scrobbled && snap.position_ms >= threshold_ms {
                    *scrobbled = true;
                    let ts = *started_at;
                    let sc = self.scrobbler.clone();
                    let tx = self.event_tx.clone();
                    let wk = Arc::clone(&self.waker);
                    let os_backend = self.os_media.backend_name().to_string();
                    let disc_st = self.discord_rpc.status();
                    let db_ref = self.db.clone();
                    tokio::spawn(async move {
                        let note = sc.scrobble(&st, ts).await;
                        let (_, pending) = sc.flush_offline_queue().await;
                        let pending = if db_ref.is_some() { pending } else { 0 };
                        emit(
                            &tx,
                            &wk,
                            AppEvent::IntegrationStatusUpdated(IntegrationStatus {
                                os_media_backend: os_backend,
                                discord_connected: disc_st.connected,
                                discord_status: disc_st.note,
                                pending_scrobbles: pending,
                                last_scrobble_note: note,
                            }),
                        );
                    });
                }
            }
        }
    }

    fn handle_os_media_event(&mut self, os_ev: OsMediaEvent) {
        match os_ev {
            OsMediaEvent::Play => self
                .playback
                .set_playing(true, self.current_session.as_ref()),
            OsMediaEvent::Pause => self
                .playback
                .set_playing(false, self.current_session.as_ref()),
            OsMediaEvent::Toggle => self
                .playback
                .toggle_play_pause(self.current_session.as_ref()),
            OsMediaEvent::Next => self.playback.next_track(self.current_session.as_ref()),
            OsMediaEvent::Previous => self.playback.prev_track(self.current_session.as_ref()),
            OsMediaEvent::Stop => self.playback.stop_playback(),
            OsMediaEvent::SeekToMs(ms) => self.playback.seek_to_ms(ms),
            OsMediaEvent::Raise => emit(&self.event_tx, &self.waker, AppEvent::ShowMainWindow),
        }
    }

    pub(crate) async fn cast_current_track_if_connected(&mut self) {
        if !self.cast_mgr.is_connected() {
            return;
        }
        let Some(item) = self.playback.current_media_item().cloned() else {
            return;
        };
        let Some(vid) = item.video_id.clone() else {
            return;
        };
        self.last_cast_video_id = Some(vid.clone());
        // Pause local desktop speaker output so the desktop app acts as the Cast controller.
        self.playback
            .set_playing(false, self.current_session.as_ref());

        let resolved = if let Some(local_path) = vid.strip_prefix("local:") {
            let path = std::path::Path::new(local_path);
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("flac")
                .to_ascii_lowercase();
            let (codec, mime) = match ext.as_str() {
                "mp3" => (gt_core::AudioCodec::Mp3, "audio/mpeg"),
                "m4a" | "aac" => (gt_core::AudioCodec::Aac, "audio/mp4"),
                "ogg" | "opus" => (gt_core::AudioCodec::Opus, "audio/ogg"),
                "wav" => (gt_core::AudioCodec::Pcm, "audio/wav"),
                _ => (gt_core::AudioCodec::Flac, "audio/flac"),
            };
            Ok(gt_core::ResolvedStream {
                video_id: vid.clone(),
                url: String::new(),
                mime_type: mime.to_string(),
                codec,
                itag: 0,
                bitrate_bps: 1_411_000,
                sample_rate_hz: 44_100,
                bit_depth: Some(16),
                channels: 2,
                content_length: std::fs::metadata(path).ok().map(|m| m.len()),
                duration_ms: None,
                local_file_path: Some(local_path.to_string()),
                loudness_db: None,
                expires_at_epoch: None,
                playback_tracking_url: None,
                watchtime_tracking_url: None,
                resolver_source: "LocalFile".into(),
            })
        } else {
            let resolver = gt_resolver::CompositeResolver::new(self.http.clone());
            resolver
                .resolve(
                    &vid,
                    self.playback.quality,
                    self.current_session.as_ref(),
                    false,
                )
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))
        };

        match resolved {
            Ok(stream) => match self.cast_mgr.play_stream(&item, &stream).await {
                Ok(state) => {
                    emit(
                        &self.event_tx,
                        &self.waker,
                        AppEvent::CastStateUpdated(state),
                    );
                }
                Err(err) => {
                    warn!("Cast play_stream failed: {err}");
                    emit(
                        &self.event_tx,
                        &self.waker,
                        AppEvent::Toast {
                            message: format!("Cast playback error: {err}"),
                            is_error: true,
                        },
                    );
                }
            },
            Err(err) => {
                warn!("Cast stream resolve failed: {err}");
                emit(
                    &self.event_tx,
                    &self.waker,
                    AppEvent::Toast {
                        message: format!("Could not resolve stream for Cast: {err}"),
                        is_error: true,
                    },
                );
            }
        }
    }

    pub(crate) fn trigger_wake_alarm(&mut self, alarm: WakeAlarm) {
        if self.playback.current_snapshot().muted {
            self.playback.toggle_mute();
        }
        self.playback.set_volume(0.04);
        self.alarm_fade_done = false;
        let ui_state = self.alarm_scheduler.start_fade(alarm.clone());
        emit(
            &self.event_tx,
            &self.waker,
            AppEvent::ActiveAlarmUpdated(Some(ui_state)),
        );
        emit(
            &self.event_tx,
            &self.waker,
            AppEvent::Toast {
                message: format!(
                    "Wake-Up Alarm: {} — fading in over {}s",
                    alarm.label, alarm.fade_in_secs
                ),
                is_error: false,
            },
        );

        match alarm.source_kind {
            AlarmSourceKind::CurrentQueue => {
                self.playback
                    .set_playing(true, self.current_session.as_ref());
            }
            AlarmSourceKind::Playlist if !alarm.source_id.trim().is_empty() => {
                let api = Arc::clone(&self.innertube);
                let tx_internal = self.cmd_tx_internal.clone();
                let browse_id = alarm.source_id.clone();
                let shuffle = alarm.shuffle;
                tokio::spawn(async move {
                    if let Ok(detail) = api.browse_detail(&browse_id, None, None).await {
                        let items: Vec<_> = detail
                            .tracks
                            .into_iter()
                            .filter(|t| t.video_id.is_some())
                            .collect();
                        if !items.is_empty() {
                            let _ = tx_internal.send(AppCommand::PlayTrackList {
                                items,
                                start_index: 0,
                                shuffle,
                            });
                            return;
                        }
                    }
                    let _ = tx_internal.send(AppCommand::TogglePlayPause);
                });
            }
            _ => {
                let query = if alarm.source_id.trim().is_empty() {
                    "Morning Chill Acoustic".to_string()
                } else {
                    alarm.source_id.clone()
                };
                let api = Arc::clone(&self.innertube);
                let tx_internal = self.cmd_tx_internal.clone();
                tokio::spawn(async move {
                    if let Ok(page) = api.search(&query, SearchFilter::Songs, None).await
                        && let Some(item) = page
                            .shelves
                            .into_iter()
                            .flat_map(|s| s.items)
                            .find(|i| i.video_id.is_some())
                    {
                        let _ = tx_internal.send(AppCommand::PlayTrack(item));
                    }
                });
            }
        }
    }

    fn handle_jam_event(&mut self, jam_ev: JamIncoming) {
        match jam_ev {
            JamIncoming::RoomUpdated(state) => {
                emit(&self.event_tx, &self.waker, AppEvent::JamUpdated(state));
            }
            JamIncoming::SyncPlayback {
                track,
                is_playing,
                position_ms,
            } => {
                if let Some(incoming_track) = track {
                    let cur_vid = self
                        .playback
                        .current_media_item()
                        .and_then(|c| c.video_id.as_deref());
                    if cur_vid != incoming_track.video_id.as_deref() {
                        self.playback
                            .play_single_track(incoming_track, self.current_session.as_ref());
                    }
                }
                self.playback
                    .set_playing(is_playing, self.current_session.as_ref());
                let cur_pos = self.playback.current_snapshot().position_ms;
                if cur_pos.abs_diff(position_ms) > 3_500 {
                    self.playback.seek_to_ms(position_ms);
                }
            }
            JamIncoming::QueueAdd(item) => {
                self.playback.queue_add_last(item);
            }
        }
    }
}
