mod alarms;
mod backend;
mod commands_browse;
mod commands_system;
mod companions;
mod desktop_lyrics;
mod mini_player;
mod playback;

use std::sync::Arc;
use std::sync::mpsc;

use anyhow::Result;
use gt_auth::{KeyringSessionStore, SessionStore, run_auth_webview_process};
use gt_config::{AppConfig, AppPaths};
use gt_core::{AppCommand, AppEvent, AuthStatus};
use gt_platform::{InstanceAcquisition, acquire_or_forward, glasstube_icon_rgba, parse_deep_link};
use gt_ui::{GlassTubeApp, SharedWaker};
use parking_lot::Mutex;
use rust_glass::prelude::{Options, run};
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

use crate::backend::{BackendStartConfig, run_backend_loop};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();

    // Native WebView sign-in subprocess mode: uses a persistent app-scoped profile directory
    // so Google issues standard long-lived desktop cookies, then exits right after capturing them.
    if args.iter().any(|arg| arg == "--auth-webview") {
        let profile_dir = args
            .iter()
            .position(|arg| arg == "--profile-dir")
            .and_then(|pos| args.get(pos + 1))
            .map(std::path::PathBuf::from);
        if let Err(err) = run_auth_webview_process(profile_dir) {
            eprintln!("GlassTube WebView sign-in failed: {err}");
            std::process::exit(1);
        }
        return Ok(());
    }

    // Companion subprocess modes: always-on-top Floating Mini-Player & Desktop Floating Lyrics.
    if let Some(pos) = args.iter().position(|arg| arg == "--mini-player")
        && let Some(port) = args.get(pos + 1).and_then(|s| s.parse::<u16>().ok())
    {
        if let Err(err) = mini_player::run_mini_player_process(port) {
            eprintln!("GlassTube Mini-Player exited with error: {err}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if let Some(pos) = args.iter().position(|arg| arg == "--desktop-lyrics")
        && let Some(port) = args.get(pos + 1).and_then(|s| s.parse::<u16>().ok())
    {
        if let Err(err) = desktop_lyrics::run_desktop_lyrics_process(port) {
            eprintln!("GlassTube Floating Lyrics exited with error: {err}");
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

    let start_cfg = BackendStartConfig {
        paths: paths.clone(),
        store: Arc::clone(&store),
        initial_session: stored_session,
        initial_volume: config.volume,
        initial_quality: config.audio_quality,
        initial_sponsorblock: config.sponsorblock_enabled,
        initial_bit_perfect: config.bit_perfect,
        initial_hybrid: config.hybrid_flac_matching,
        initial_precache: config.predictive_precache,
        initial_quota_mb: config.offline_cache_quota_mb,
        initial_integrations: config.integrations.clone(),
        initial_remote: (
            config.remote_enabled,
            config.remote_port,
            config.remote_pin.clone(),
        ),
        check_updates_startup: config.check_updates_on_startup,
        startup_deep_link: cli_deep_link,
        instance_rx,
        cmd_rx,
        event_tx: event_tx.clone(),
        waker: Arc::clone(&shared_waker),
    };

    std::thread::Builder::new()
        .name("gt-runtime".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("failed creating Tokio runtime");
            rt.block_on(run_backend_loop(start_cfg));
        })?;

    let app = GlassTubeApp::new(
        config,
        Some(config_path),
        initial_auth,
        cmd_tx,
        event_rx,
        shared_waker,
    );

    let (iw, ih, irgba) = glasstube_icon_rgba(64);
    let options = Options {
        title: "GlassTube — YouTube Music".into(),
        size: (1220.0, 780.0),
        min_size: Some((860.0, 560.0)),
        title_bar_follows_theme: true,
        icon: Some(rust_glass::WindowIcon {
            width: iw,
            height: ih,
            rgba: irgba,
        }),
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

pub(crate) fn emit(tx: &mpsc::Sender<AppEvent>, waker: &SharedWaker, event: AppEvent) {
    let _ = tx.send(event);
    if let Some(w) = waker.lock().as_ref() {
        w.wake();
    }
}
