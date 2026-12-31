mod playback;

use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::Result;
use gt_artwork::ArtworkCache;
use gt_audio::EngineEvent;
use gt_auth::{
    AuthError, KeyringSessionStore, SessionStore, parse_cookie_input, run_auth_webview_process,
    spawn_webview_sign_in, verify_and_discover_accounts,
};
use gt_config::{AppConfig, AppPaths};
use gt_core::{
    AppCommand, AppEvent, AudioQuality, AuthSession, AuthStatus, DeepLinkAction, IntegrationConfig,
    IntegrationStatus, MediaItem, MediaKind, PlaybackStatus,
};
use gt_db::Database;
use gt_innertube::InnerTubeClient;
use gt_integrations::{
    DEFAULT_RELEASE_REPO, DiscordRpcClient, JamIncoming, JamManager, ScrobbleManager,
    ScrobbleTrack, check_github_release,
};
use gt_platform::{
    InstanceAcquisition, OsMediaController, OsMediaEvent, acquire_or_forward, parse_deep_link,
    register_url_scheme,
};
use gt_ui::{GlassTubeApp, SharedWaker};
use parking_lot::Mutex;
use playback::PlaybackController;
use rust_glass::prelude::{Options, run};
use tokio::sync::Semaphore;
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;

fn main() -> Result<()> {
    // Ephemeral native WebView subprocess mode: exits cleanly right after capturing cookies.
    if std::env::args().any(|arg| arg == "--auth-webview") {
        if let Err(err) = run_auth_webview_process() {
            eprintln!("GlassTube WebView sign-in failed: {err}");
            std::process::exit(1);
        }
        return Ok(());
    }

    init_logging();

    let paths = AppPaths::resolve()?;

    // Extract any CLI deep link argument (`glasstube://...` or `https://music.youtube.com/...`).
    let cli_deep_link = std::env::args()
        .skip(1)
        .find(|arg| parse_deep_link(arg).is_some());

    // Single-instance desktop guard: if GlassTube is already running, forward deep link and exit!
    let (_instance_guard, instance_rx) =
        match acquire_or_forward(&paths.data_dir, cli_deep_link.as_deref()) {
            Ok(InstanceAcquisition::ForwardedToPrimary) => {
                return Ok(());
            }
            Ok(InstanceAcquisition::Primary { guard, rx }) => (Some(guard), Some(rx)),
            Err(err) => {
                warn!("single-instance lock skipped: {err}");
                (None, None)
            }
        };

    let config_path = paths.config_file();
    let config = AppConfig::load(&config_path).unwrap_or_else(|err| {
        warn!("failed loading config, using defaults: {err}");
        AppConfig::default()
    });

    info!(
        config_dir = %paths.config_dir.display(),
        data_dir = %paths.data_dir.display(),
        "starting GlassTube"
    );

    let (cmd_tx, cmd_rx) = mpsc::channel::<AppCommand>();
    let (event_tx, event_rx) = mpsc::channel::<AppEvent>();
    let shared_waker: SharedWaker = Arc::new(Mutex::new(None));

    let store: Arc<dyn SessionStore> = Arc::new(KeyringSessionStore);
    let backend_name = store.backend_name().to_string();

    let stored_session = match store.load() {
        Ok(session) => session,
        Err(err) => {
            warn!("could not read OS keyring on startup: {err}");
            None
        }
    };

    let initial_auth = match &stored_session {
        Some(session) => AuthStatus::SignedIn {
            active_account: session.active_account().cloned(),
            accounts: session.accounts.clone(),
            keyring_backend: backend_name.clone(),
        },
        None => AuthStatus::SignedOut,
    };

    let runtime_paths = paths.clone();
    let runtime_waker = Arc::clone(&shared_waker);
    let runtime_store = Arc::clone(&store);
    let runtime_event_tx = event_tx.clone();
    let initial_volume = config.volume;
    let initial_quality = config.audio_quality;
    let initial_sponsorblock = config.sponsorblock_enabled;
    let initial_bit_perfect = config.bit_perfect;
    let initial_hybrid = config.hybrid_flac_matching;
    let initial_precache = config.predictive_precache;
    let initial_quota_mb = config.offline_cache_quota_mb;
    let initial_integrations = config.integrations.clone();
    let check_updates_startup = config.check_updates_on_startup;
    std::thread::Builder::new()
        .name("gt-runtime".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("failed creating Tokio runtime");
            rt.block_on(run_backend_loop(
                runtime_paths,
                runtime_store,
                stored_session,
                initial_volume,
                initial_quality,
                initial_sponsorblock,
                initial_bit_perfect,
                initial_hybrid,
                initial_precache,
                initial_quota_mb,
                initial_integrations,
                check_updates_startup,
                cli_deep_link,
                instance_rx,
                cmd_rx,
                runtime_event_tx,
                runtime_waker,
            ));
        })?;

    let app = GlassTubeApp::new(
        config,
        Some(config_path),
        initial_auth,
        cmd_tx,
        event_rx,
        shared_waker,
    );

    let options = Options {
        title: "GlassTube — YouTube Music".into(),
        size: (1220.0, 780.0),
        min_size: Some((860.0, 560.0)),
        title_bar_follows_theme: true,
        ..Default::default()
    };

    run(options, app).map_err(|err| anyhow::anyhow!("UI runtime error: {err}"))
}

fn init_logging() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,wgpu=warn,naga=warn,sqlx=warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .try_init();
}

fn emit(tx: &mpsc::Sender<AppEvent>, waker: &SharedWaker, event: AppEvent) {
    let _ = tx.send(event);
    if let Some(w) = waker.lock().as_ref() {
        w.wake();
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_backend_loop(
    paths: AppPaths,
    store: Arc<dyn SessionStore>,
    mut current_session: Option<AuthSession>,
    initial_volume: f32,
    initial_quality: AudioQuality,
    initial_sponsorblock: bool,
    initial_bit_perfect: bool,
    initial_hybrid: bool,
    initial_precache: bool,
    initial_quota_mb: u64,
    initial_integrations: IntegrationConfig,
    check_updates_startup: bool,
    startup_deep_link: Option<String>,
    instance_rx: Option<mpsc::Receiver<String>>,
    cmd_rx: mpsc::Receiver<AppCommand>,
    event_tx: mpsc::Sender<AppEvent>,
    waker: SharedWaker,
) {
    let db = match Database::open(&paths.database_file()).await {
        Ok(db) => Some(Arc::new(db)),
        Err(err) => {
            error!("failed opening SQLite database: {err}");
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

    let innertube = Arc::new(InnerTubeClient::new(http.clone(), current_session.clone()));
    let artwork_cache = Arc::new(ArtworkCache::new(art_http, paths.artwork_cache_dir()));
    let artwork_sem = Arc::new(Semaphore::new(20));
    let detail_cache: Arc<
        Mutex<std::collections::HashMap<String, (std::time::Instant, gt_core::DetailPage)>>,
    > = Arc::new(Mutex::new(std::collections::HashMap::new()));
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

    // Silently refresh stored session metadata on startup.
    if let Some(mut session) = current_session.clone() {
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
                current_session = Some(session);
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
            Err(AuthError::SessionRejected { status, detail })
                if status == 401 || status == 403 =>
            {
                warn!("stored YouTube Music session expired (HTTP {status}): {detail}");
                let _ = store.clear();
                innertube.set_session(None);
                current_session = None;
                emit(
                    &event_tx,
                    &waker,
                    AppEvent::AuthChanged(AuthStatus::SignedOut),
                );
                emit(
                    &event_tx,
                    &waker,
                    AppEvent::Toast {
                        message: "Your YouTube Music session expired — please sign in again."
                            .into(),
                        is_error: false,
                    },
                );
            }
            Err(err) => {
                warn!("background session verification failed (offline or transient): {err}");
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

    // Forward deep links from secondary instances directly into AppCommand::OpenDeepLink.
    if let Some(inst_rx) = instance_rx {
        let tx_inst = cmd_tx_internal.clone();
        let _ = std::thread::Builder::new()
            .name("gt-instance-bridge".into())
            .spawn(move || {
                while let Ok(msg) = inst_rx.recv() {
                    if msg != "FOCUS" && tx_inst.send(AppCommand::OpenDeepLink(msg)).is_err() {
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

    // Milestone 7: Native OS Media Controls, Discord RPC, Scrobbler & Jam Rooms.
    let (mut os_media, os_media_rx) = OsMediaController::start();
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

    let mut discord_rpc = DiscordRpcClient::new(
        initial_integrations.discord_rpc_enabled,
        initial_integrations.discord_client_id.clone(),
    );
    let mut scrobbler = ScrobbleManager::new(http.clone(), db.clone(), initial_integrations);
    let (mut jam_mgr, mut jam_rx) = JamManager::new();

    // Per-track scrobble tracking: (video_id, now_playing_sent, scrobbled_already, started_at_unix).
    let mut scrobble_state: Option<(String, bool, bool, i64)> = None;
    let mut last_scrobble_note: Option<String> = None;

    // Emit initial integration status and flush any leftover offline scrobbles on startup.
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

    let mut sleep_ticker = tokio::time::interval(Duration::from_secs(1));

    loop {
        tokio::select! {
            _ = sleep_ticker.tick() => {
                playback.tick_sleep_timer();
                let current_item = playback.current_media_item().cloned();
                let snap = playback.current_snapshot().clone();
                os_media.update_playback(current_item.as_ref(), &snap);
                discord_rpc.update_from_snapshot(current_item.as_ref(), &snap);
                jam_mgr.broadcast_snapshot(current_item.as_ref(), &snap);

                // Automatic Scrobble lifecycle (Now Playing + Scrobble at 50% or 4 minutes).
                if let Some(track_item) = &current_item
                    && let Some(vid) = track_item.video_id.as_ref()
                    && snap.status == PlaybackStatus::Playing
                {
                    let reset = scrobble_state
                        .as_ref()
                        .is_none_or(|(prev_vid, _, _, _)| prev_vid != vid);
                    if reset {
                        scrobble_state = Some((vid.clone(), false, false, chrono::Utc::now().timestamp()));
                    }
                    if let Some((_, np_sent, scrobbled, started_at)) = scrobble_state.as_mut() {
                        let st = ScrobbleTrack::from_media(
                            &track_item.title,
                            &track_item.subtitle,
                            snap.duration_ms,
                        );
                        if !*np_sent {
                            *np_sent = true;
                            let sc = scrobbler.clone();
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
                            let sc = scrobbler.clone();
                            let tx = event_tx.clone();
                            let wk = Arc::clone(&waker);
                            let os_backend = os_media.backend_name().to_string();
                            let disc_st = discord_rpc.status();
                            let db_ref = db.clone();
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
            Some(os_ev) = async_os_rx.recv() => {
                match os_ev {
                    OsMediaEvent::Play => playback.set_playing(true, current_session.as_ref()),
                    OsMediaEvent::Pause => playback.set_playing(false, current_session.as_ref()),
                    OsMediaEvent::Toggle => playback.toggle_play_pause(current_session.as_ref()),
                    OsMediaEvent::Next => playback.next_track(current_session.as_ref()),
                    OsMediaEvent::Previous => playback.prev_track(current_session.as_ref()),
                    OsMediaEvent::Stop => playback.stop_playback(),
                    OsMediaEvent::SeekToMs(ms) => playback.seek_to_ms(ms),
                    OsMediaEvent::Raise => {}
                }
            }
            Some(jam_ev) = jam_rx.recv() => {
                match jam_ev {
                    JamIncoming::RoomUpdated(state) => {
                        emit(&event_tx, &waker, AppEvent::JamUpdated(state));
                    }
                    JamIncoming::SyncPlayback {
                        track,
                        is_playing,
                        position_ms,
                    } => {
                        if let Some(incoming_track) = track {
                            let cur_vid = playback
                                .current_media_item()
                                .and_then(|c| c.video_id.as_deref());
                            if cur_vid != incoming_track.video_id.as_deref() {
                                playback.play_single_track(incoming_track, current_session.as_ref());
                            }
                        }
                        playback.set_playing(is_playing, current_session.as_ref());
                        let cur_pos = playback.current_snapshot().position_ms;
                        if cur_pos.abs_diff(position_ms) > 3_500 {
                            playback.seek_to_ms(position_ms);
                        }
                    }
                    JamIncoming::QueueAdd(item) => {
                        playback.queue_add_last(item);
                    }
                }
            }
            Some(eng_ev) = async_eng_rx.recv() => {
                playback.handle_engine_event(eng_ev, current_session.as_ref());
            }
            Some(wp) = radio_rx.recv() => {
                playback.apply_watch_playlist(wp);
            }
            Some(enrich) = enrich_rx.recv() => {
                playback.handle_enrichment(enrich);
            }
            maybe_cmd = async_rx.recv() => {
                let Some(cmd) = maybe_cmd else { break };
                match cmd {
            // --- Milestone 1: Auth ---
            AppCommand::StartWebViewSignIn => {
                emit(
                    &event_tx,
                    &waker,
                    AppEvent::AuthChanged(AuthStatus::SigningIn {
                        message: "Waiting for Google Sign-In window…".into(),
                    }),
                );
                match spawn_webview_sign_in().await {
                    Ok(session) => {
                        finalize_sign_in(
                            session,
                            &http,
                            &innertube,
                            &store,
                            db.as_deref(),
                            &mut current_session,
                            &event_tx,
                            &waker,
                        )
                        .await;
                    }
                    Err(AuthError::Cancelled) => {
                        emit(
                            &event_tx,
                            &waker,
                            AppEvent::AuthChanged(AuthStatus::SignedOut),
                        );
                        emit(
                            &event_tx,
                            &waker,
                            AppEvent::Toast {
                                message: "Sign-in cancelled.".into(),
                                is_error: false,
                            },
                        );
                    }
                    Err(err) => {
                        error!("webview sign-in error: {err}");
                        emit(
                            &event_tx,
                            &waker,
                            AppEvent::AuthChanged(AuthStatus::SignedOut),
                        );
                        emit(
                            &event_tx,
                            &waker,
                            AppEvent::Toast {
                                message: format!("Sign-in failed: {err}"),
                                is_error: true,
                            },
                        );
                    }
                }
            }

            AppCommand::SignInWithCookieInput(raw) => {
                emit(
                    &event_tx,
                    &waker,
                    AppEvent::AuthChanged(AuthStatus::SigningIn {
                        message: "Validating cookies with YouTube Music…".into(),
                    }),
                );
                match parse_cookie_input(&raw) {
                    Ok(session) => {
                        finalize_sign_in(
                            session,
                            &http,
                            &innertube,
                            &store,
                            db.as_deref(),
                            &mut current_session,
                            &event_tx,
                            &waker,
                        )
                        .await;
                    }
                    Err(err) => {
                        emit(
                            &event_tx,
                            &waker,
                            AppEvent::AuthChanged(AuthStatus::SignedOut),
                        );
                        emit(
                            &event_tx,
                            &waker,
                            AppEvent::Toast {
                                message: err.to_string(),
                                is_error: true,
                            },
                        );
                    }
                }
            }

            AppCommand::VerifySession => {
                let Some(mut session) = current_session.clone() else {
                    emit(
                        &event_tx,
                        &waker,
                        AppEvent::Toast {
                            message: "No active session to verify.".into(),
                            is_error: true,
                        },
                    );
                    continue;
                };
                match verify_and_discover_accounts(&http, &mut session).await {
                    Ok(accounts) => {
                        let _ = store.save(&session);
                        if let Some(db) = &db {
                            let _ = db.save_accounts(&accounts).await;
                        }
                        let active = session.active_account().cloned();
                        innertube.set_session(Some(session.clone()));
                        current_session = Some(session);
                        emit(
                            &event_tx,
                            &waker,
                            AppEvent::AuthChanged(AuthStatus::SignedIn {
                                active_account: active,
                                accounts,
                                keyring_backend: backend_name.clone(),
                            }),
                        );
                        emit(
                            &event_tx,
                            &waker,
                            AppEvent::Toast {
                                message: "Session verified with YouTube Music.".into(),
                                is_error: false,
                            },
                        );
                    }
                    Err(err) => {
                        emit(
                            &event_tx,
                            &waker,
                            AppEvent::Toast {
                                message: format!("Verification failed: {err}"),
                                is_error: true,
                            },
                        );
                    }
                }
            }

            AppCommand::SwitchAccount { auth_user, page_id } => {
                let Some(mut session) = current_session.clone() else {
                    continue;
                };
                session.auth_user = auth_user;
                session.page_id = page_id;
                match verify_and_discover_accounts(&http, &mut session).await {
                    Ok(accounts) => {
                        let _ = store.save(&session);
                        if let Some(db) = &db {
                            let _ = db.save_accounts(&accounts).await;
                        }
                        let active = session.active_account().cloned();
                        let active_name = active
                            .as_ref()
                            .map(|a| a.name.clone())
                            .unwrap_or_else(|| "Account".into());
                        innertube.set_session(Some(session.clone()));
                        current_session = Some(session);
                        emit(
                            &event_tx,
                            &waker,
                            AppEvent::AuthChanged(AuthStatus::SignedIn {
                                active_account: active,
                                accounts,
                                keyring_backend: backend_name.clone(),
                            }),
                        );
                        emit(
                            &event_tx,
                            &waker,
                            AppEvent::Toast {
                                message: format!("Switched to {active_name}"),
                                is_error: false,
                            },
                        );
                    }
                    Err(err) => {
                        emit(
                            &event_tx,
                            &waker,
                            AppEvent::Toast {
                                message: format!("Could not switch account: {err}"),
                                is_error: true,
                            },
                        );
                    }
                }
            }

            AppCommand::SignOut => {
                current_session = None;
                innertube.set_session(None);
                let _ = store.clear();
                if let Some(db) = &db {
                    let _ = db.clear_accounts().await;
                }
                emit(
                    &event_tx,
                    &waker,
                    AppEvent::AuthChanged(AuthStatus::SignedOut),
                );
                emit(
                    &event_tx,
                    &waker,
                    AppEvent::Toast {
                        message: "Signed out and cleared keyring credentials.".into(),
                        is_error: false,
                    },
                );
            }

            AppCommand::EnterGuestPreview => {
                innertube.set_session(None);
                emit(
                    &event_tx,
                    &waker,
                    AppEvent::AuthChanged(AuthStatus::GuestPreview),
                );
            }

            // --- Milestone 2: InnerTube Discovery & Detail ---
            AppCommand::LoadHome {
                chip_params,
                continuation,
            } => {
                let api = Arc::clone(&innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(&waker);
                tokio::spawn(async move {
                    let append = continuation.is_some();
                    match api
                        .browse_home(chip_params.as_deref(), continuation.as_deref())
                        .await
                    {
                        Ok(page) => {
                            let mut next_cont = page.continuation.clone();
                            emit(
                                &tx,
                                &wk,
                                AppEvent::HomeLoaded {
                                    page,
                                    append,
                                    chip_params: chip_params.clone(),
                                },
                            );

                            // On initial Home load / refresh / mood switch, automatically stream
                            // the next 3 continuation batches so all Home shelves appear by default
                            // without clicking "Load More" multiple times.
                            if !append {
                                const HOME_AUTO_CONTINUATION_PAGES: usize = 3;
                                for _ in 0..HOME_AUTO_CONTINUATION_PAGES {
                                    let Some(token) = next_cont.take() else {
                                        break;
                                    };
                                    match api
                                        .browse_home(chip_params.as_deref(), Some(&token))
                                        .await
                                    {
                                        Ok(more) => {
                                            next_cont = more.continuation.clone();
                                            let has_items = !more.shelves.is_empty();
                                            emit(
                                                &tx,
                                                &wk,
                                                AppEvent::HomeLoaded {
                                                    page: more,
                                                    append: true,
                                                    chip_params: chip_params.clone(),
                                                },
                                            );
                                            if !has_items {
                                                break;
                                            }
                                        }
                                        Err(err) => {
                                            warn!("Home auto-continuation stopped: {err}");
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::FeedError {
                                context: "Home".into(),
                                message: err.to_string(),
                            },
                        ),
                    }
                });
            }

            AppCommand::LoadExplore { continuation } => {
                let api = Arc::clone(&innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(&waker);
                tokio::spawn(async move {
                    let append = continuation.is_some();
                    match api.browse_explore(continuation.as_deref()).await {
                        Ok(page) => {
                            let next_cont = page.continuation.clone();
                            emit(&tx, &wk, AppEvent::ExploreLoaded { page, append });
                            if !append
                                && let Some(token) = next_cont
                                && let Ok(more) = api.browse_explore(Some(&token)).await
                                && !more.shelves.is_empty()
                            {
                                emit(
                                    &tx,
                                    &wk,
                                    AppEvent::ExploreLoaded {
                                        page: more,
                                        append: true,
                                    },
                                );
                            }
                        }
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::FeedError {
                                context: "Explore".into(),
                                message: err.to_string(),
                            },
                        ),
                    }
                });
            }

            AppCommand::Search {
                query,
                filter,
                continuation,
            } => {
                let api = Arc::clone(&innertube);
                let db_opt = db.clone();
                let tx = event_tx.clone();
                let wk = Arc::clone(&waker);
                tokio::spawn(async move {
                    let append = continuation.is_some();
                    if !append && let Some(db) = &db_opt {
                        let _ = db.record_search(&query).await;
                        if let Ok(recents) = db.recent_searches(12).await {
                            emit(&tx, &wk, AppEvent::RecentSearchesLoaded(recents));
                        }
                    }
                    match api.search(&query, filter, continuation.as_deref()).await {
                        Ok(page) => emit(&tx, &wk, AppEvent::SearchLoaded { page, append }),
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::FeedError {
                                context: "Search".into(),
                                message: err.to_string(),
                            },
                        ),
                    }
                });
            }

            AppCommand::FetchSearchSuggestions(query) => {
                let api = Arc::clone(&innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(&waker);
                tokio::spawn(async move {
                    if let Ok(suggestions) = api.search_suggestions(&query).await {
                        emit(
                            &tx,
                            &wk,
                            AppEvent::SearchSuggestionsLoaded { query, suggestions },
                        );
                    }
                });
            }

            AppCommand::LoadRecentSearches => {
                if let Some(db) = db.clone() {
                    let tx = event_tx.clone();
                    let wk = Arc::clone(&waker);
                    tokio::spawn(async move {
                        if let Ok(recents) = db.recent_searches(12).await {
                            emit(&tx, &wk, AppEvent::RecentSearchesLoaded(recents));
                        }
                    });
                }
            }

            AppCommand::LoadLibrary { tab, continuation } => {
                let api = Arc::clone(&innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(&waker);
                tokio::spawn(async move {
                    let append = continuation.is_some();
                    match api.browse_library(tab, continuation.as_deref()).await {
                        Ok(page) => emit(&tx, &wk, AppEvent::LibraryLoaded { tab, page, append }),
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::FeedError {
                                context: format!("Library ({})", tab.label()),
                                message: err.to_string(),
                            },
                        ),
                    }
                });
            }

            AppCommand::OpenDetail {
                browse_id,
                params,
                continuation,
            } => {
                let api = Arc::clone(&innertube);
                let cache = Arc::clone(&detail_cache);
                let art_cache = Arc::clone(&artwork_cache);
                let tx = event_tx.clone();
                let wk = Arc::clone(&waker);
                tokio::spawn(async move {
                    let append = continuation.is_some();
                    let cache_key = format!(
                        "{browse_id}|{}",
                        params.as_deref().unwrap_or("")
                    );
                    if !append
                        && let Some((ts, cached)) = cache.lock().get(&cache_key).cloned()
                        && ts.elapsed() < Duration::from_secs(300)
                    {
                        emit(
                            &tx,
                            &wk,
                            AppEvent::DetailLoaded {
                                page: cached,
                                append: false,
                            },
                        );
                        return;
                    }

                    match api
                        .browse_detail(&browse_id, params.as_deref(), continuation.as_deref())
                        .await
                    {
                        Ok(page) => {
                            if !append {
                                let mut map = cache.lock();
                                if map.len() > 64 {
                                    map.clear();
                                }
                                map.insert(cache_key, (std::time::Instant::now(), page.clone()));
                            }
                            let hero_art = page.header.thumbnail_url.clone();
                            emit(&tx, &wk, AppEvent::DetailLoaded { page, append });

                            // Eagerly fetch crisp 1024px album/artist cover art in the priority lane.
                            if let Some(url) = hero_art
                                && let Ok(payload) = art_cache.fetch(&url, 1024).await
                            {
                                emit(&tx, &wk, AppEvent::ArtworkLoaded(payload));
                            }
                        }
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::FeedError {
                                context: "Details".into(),
                                message: err.to_string(),
                            },
                        ),
                    }
                });
            }

            AppCommand::RequestArtwork { url, high_res } => {
                let cache = Arc::clone(&artwork_cache);
                let sem = Arc::clone(&artwork_sem);
                let tx = event_tx.clone();
                let wk = Arc::clone(&waker);
                tokio::spawn(async move {
                    // Priority lane: high-res Now Playing / Detail cover art bypasses the thumbnail queue!
                    let _permit = if high_res {
                        None
                    } else {
                        match sem.acquire().await {
                            Ok(p) => Some(p),
                            Err(_) => return,
                        }
                    };
                    let max_dim = if high_res { 1024 } else { 320 };
                    match cache.fetch(&url, max_dim).await {
                        Ok(payload) => emit(&tx, &wk, AppEvent::ArtworkLoaded(payload)),
                        Err(err) => {
                            warn!(url = %url, high_res, "artwork fetch failed: {err}");
                            emit(&tx, &wk, AppEvent::ArtworkFailed { url, high_res });
                        }
                    }
                });
            }

            // --- Milestone 2: Two-Way Library & Playlist Mutations ---
            AppCommand::RateTrack { video_id, rating } => {
                let api = Arc::clone(&innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(&waker);
                let sc = scrobbler.clone();
                let love_track = playback
                    .current_media_item()
                    .filter(|c| c.video_id.as_deref() == Some(video_id.as_str()))
                    .map(|c| {
                        ScrobbleTrack::from_media(
                            &c.title,
                            &c.subtitle,
                            playback.current_snapshot().duration_ms,
                        )
                    });
                tokio::spawn(async move {
                    match api.rate_track(&video_id, rating).await {
                        Ok(()) => {
                            emit(&tx, &wk, AppEvent::TrackRated { video_id, rating });
                            if let Some(track) = love_track {
                                sc.sync_love(&track, rating).await;
                            }
                        }
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::Toast {
                                message: format!("Could not update like: {err}"),
                                is_error: true,
                            },
                        ),
                    }
                });
            }

            AppCommand::CreatePlaylist {
                title,
                description,
                privacy,
            } => {
                let api = Arc::clone(&innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(&waker);
                tokio::spawn(async move {
                    match api
                        .create_playlist(&title, &description, privacy, &[])
                        .await
                    {
                        Ok(playlist_id) => {
                            emit(&tx, &wk, AppEvent::PlaylistCreated { playlist_id, title })
                        }
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::Toast {
                                message: format!("Could not create playlist: {err}"),
                                is_error: true,
                            },
                        ),
                    }
                });
            }

            AppCommand::DeletePlaylist { playlist_id } => {
                let api = Arc::clone(&innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(&waker);
                tokio::spawn(async move {
                    match api.delete_playlist(&playlist_id).await {
                        Ok(()) => emit(
                            &tx,
                            &wk,
                            AppEvent::Toast {
                                message: "Deleted playlist from YouTube Music.".into(),
                                is_error: false,
                            },
                        ),
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::Toast {
                                message: format!("Delete failed: {err}"),
                                is_error: true,
                            },
                        ),
                    }
                });
            }

            AppCommand::AddToPlaylist {
                playlist_id,
                video_id,
            } => {
                let api = Arc::clone(&innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(&waker);
                tokio::spawn(async move {
                    match api.add_to_playlist(&playlist_id, &[video_id]).await {
                        Ok(()) => {
                            emit(&tx, &wk, AppEvent::PlaylistMutated { playlist_id });
                            emit(
                                &tx,
                                &wk,
                                AppEvent::Toast {
                                    message: "Added song to playlist.".into(),
                                    is_error: false,
                                },
                            );
                        }
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::Toast {
                                message: format!("Add to playlist failed: {err}"),
                                is_error: true,
                            },
                        ),
                    }
                });
            }

            AppCommand::RemoveFromPlaylist {
                playlist_id,
                video_id,
                set_video_id,
            } => {
                let api = Arc::clone(&innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(&waker);
                tokio::spawn(async move {
                    match api
                        .remove_from_playlist(&playlist_id, &video_id, &set_video_id)
                        .await
                    {
                        Ok(()) => {
                            emit(&tx, &wk, AppEvent::PlaylistMutated { playlist_id });
                            emit(
                                &tx,
                                &wk,
                                AppEvent::Toast {
                                    message: "Removed song from playlist.".into(),
                                    is_error: false,
                                },
                            );
                        }
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::Toast {
                                message: format!("Remove failed: {err}"),
                                is_error: true,
                            },
                        ),
                    }
                });
            }

            AppCommand::MovePlaylistTrack {
                playlist_id,
                set_video_id,
                before_set_video_id,
            } => {
                let api = Arc::clone(&innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(&waker);
                tokio::spawn(async move {
                    match api
                        .move_playlist_track(
                            &playlist_id,
                            &set_video_id,
                            before_set_video_id.as_deref(),
                        )
                        .await
                    {
                        Ok(()) => emit(&tx, &wk, AppEvent::PlaylistMutated { playlist_id }),
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::Toast {
                                message: format!("Reorder failed: {err}"),
                                is_error: true,
                            },
                        ),
                    }
                });
            }

            AppCommand::ToggleLibraryFeedback {
                feedback_token,
                adding,
            } => {
                let api = Arc::clone(&innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(&waker);
                tokio::spawn(async move {
                    match api.send_feedback(&feedback_token).await {
                        Ok(()) => emit(
                            &tx,
                            &wk,
                            AppEvent::Toast {
                                message: if adding {
                                    "Saved to YouTube Music library.".into()
                                } else {
                                    "Removed from YouTube Music library.".into()
                                },
                                is_error: false,
                            },
                        ),
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::Toast {
                                message: format!("Library sync failed: {err}"),
                                is_error: true,
                            },
                        ),
                    }
                });
            }

            AppCommand::ToggleSubscription {
                channel_id,
                subscribe,
            } => {
                let api = Arc::clone(&innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(&waker);
                tokio::spawn(async move {
                    match api.subscribe_channel(&channel_id, subscribe).await {
                        Ok(()) => emit(
                            &tx,
                            &wk,
                            AppEvent::SubscriptionUpdated {
                                channel_id,
                                subscribed: subscribe,
                            },
                        ),
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::Toast {
                                message: format!("Subscription update failed: {err}"),
                                is_error: true,
                            },
                        ),
                    }
                });
            }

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
            AppCommand::RemoveOfflineEntry(video_id) => {
                playback.remove_offline_entry(video_id);
            }
            AppCommand::ClearUnpinnedOfflineCache => {
                playback.clear_unpinned_offline_cache();
            }
            AppCommand::LoadOfflineCache => {
                playback.load_offline_cache();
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
                            let api = Arc::clone(&innertube);
                            let tx = event_tx.clone();
                            let wk = Arc::clone(&waker);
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
                            emit(&event_tx, &waker, AppEvent::NavigateSearch(query));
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
                        &event_tx,
                        &waker,
                        AppEvent::Toast {
                            message: "Unrecognized YouTube or glasstube:// URL.".into(),
                            is_error: true,
                        },
                    );
                }
            }
            AppCommand::RegisterUrlScheme => match register_url_scheme() {
                Ok(msg) => emit(
                    &event_tx,
                    &waker,
                    AppEvent::Toast {
                        message: msg,
                        is_error: false,
                    },
                ),
                Err(err) => emit(
                    &event_tx,
                    &waker,
                    AppEvent::Toast {
                        message: format!("URL registration failed: {err}"),
                        is_error: true,
                    },
                ),
            },
            AppCommand::LoadRecap(period) => {
                if let Some(db_ref) = db.clone() {
                    let tx = event_tx.clone();
                    let wk = Arc::clone(&waker);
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
                let pending = match &db {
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
                        pending_scrobbles: pending,
                        last_scrobble_note: last_scrobble_note.clone(),
                    }),
                );
            }
            AppCommand::FlushScrobbleQueue => {
                let sc = scrobbler.clone();
                let tx = event_tx.clone();
                let wk = Arc::clone(&waker);
                let os_backend = os_media.backend_name().to_string();
                let disc_st = discord_rpc.status();
                let (flushed, remaining) = sc.flush_offline_queue().await;
                let note = format!("Flushed {flushed} scrobbles ({remaining} remaining).");
                last_scrobble_note = Some(note.clone());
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
                    &event_tx,
                    &waker,
                    AppEvent::Toast {
                        message: state.status_message,
                        is_error: false,
                    },
                ),
                Err(err) => emit(
                    &event_tx,
                    &waker,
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
                    &event_tx,
                    &waker,
                    AppEvent::Toast {
                        message: state.status_message,
                        is_error: false,
                    },
                ),
                Err(err) => emit(
                    &event_tx,
                    &waker,
                    AppEvent::Toast {
                        message: format!("Could not join Jam Room: {err}"),
                        is_error: true,
                    },
                ),
            },
            AppCommand::LeaveJamRoom => {
                jam_mgr.leave();
                emit(
                    &event_tx,
                    &waker,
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
                let wk = Arc::clone(&waker);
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
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn finalize_sign_in(
    mut session: AuthSession,
    http: &reqwest::Client,
    innertube: &InnerTubeClient,
    store: &Arc<dyn SessionStore>,
    db: Option<&Database>,
    current_session: &mut Option<AuthSession>,
    event_tx: &mpsc::Sender<AppEvent>,
    waker: &SharedWaker,
) {
    match verify_and_discover_accounts(http, &mut session).await {
        Ok(accounts) => {
            if let Err(err) = store.save(&session) {
                warn!("session verified but OS keyring save failed: {err}");
            }
            if let Some(db) = db {
                let _ = db.save_accounts(&accounts).await;
            }
            let active = session.active_account().cloned();
            let welcome_name = active
                .as_ref()
                .map(|a| a.name.clone())
                .unwrap_or_else(|| "YouTube Music".into());
            innertube.set_session(Some(session.clone()));
            *current_session = Some(session);

            emit(
                event_tx,
                waker,
                AppEvent::AuthChanged(AuthStatus::SignedIn {
                    active_account: active,
                    accounts,
                    keyring_backend: store.backend_name().to_string(),
                }),
            );
            emit(
                event_tx,
                waker,
                AppEvent::Toast {
                    message: format!("Signed in as {welcome_name}"),
                    is_error: false,
                },
            );
        }
        Err(err) => {
            error!("account verification failed after sign-in: {err}");
            emit(
                event_tx,
                waker,
                AppEvent::AuthChanged(AuthStatus::SignedOut),
            );
            emit(
                event_tx,
                waker,
                AppEvent::Toast {
                    message: format!("Could not verify session: {err}"),
                    is_error: true,
                },
            );
        }
    }
}
