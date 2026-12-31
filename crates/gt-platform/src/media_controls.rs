use std::sync::mpsc;
use std::time::Duration;

use gt_core::{MediaItem, PlaybackSnapshot, PlaybackStatus};
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
};
use tracing::{info, warn};

/// Normalized OS media key / lock-screen / taskbar / global hotkey event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OsMediaEvent {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    Stop,
    SeekToMs(u64),
    Raise,
}

#[derive(Debug, Clone)]
struct MediaUpdate {
    video_id: Option<String>,
    title: String,
    artist: String,
    cover_url: Option<String>,
    duration_ms: u64,
    position_ms: u64,
    status: PlaybackStatus,
}

/// Cross-platform Native OS Media Controls handle:
/// - **Windows:** SMTC (`SystemMediaTransportControls`) + global media hotkeys (`Ctrl+Alt+Space/Right/Left`)
/// - **Linux:** MPRIS2 over pure-Rust `zbus` (`org.mpris.MediaPlayer2.glasstube`)
/// - **macOS:** `MPNowPlayingInfoCenter` & `MPRemoteCommandCenter`
pub struct OsMediaController {
    tx: mpsc::Sender<MediaUpdate>,
    backend_name: String,
    last_video_id: Option<String>,
    last_status: PlaybackStatus,
    last_position_sec: u64,
}

impl OsMediaController {
    /// Starts the native OS media controls service and returns a handle plus an event receiver.
    pub fn start() -> (Self, mpsc::Receiver<OsMediaEvent>) {
        let (ev_tx, ev_rx) = mpsc::channel::<OsMediaEvent>();
        let (upd_tx, upd_rx) = mpsc::channel::<MediaUpdate>();

        let backend_name = platform_backend_label().to_string();

        #[cfg(target_os = "windows")]
        {
            let _ = std::thread::Builder::new()
                .name("gt-win-media".into())
                .spawn(move || run_windows_media_thread(ev_tx, upd_rx));
        }

        #[cfg(not(target_os = "windows"))]
        {
            let _ = std::thread::Builder::new()
                .name("gt-os-media".into())
                .spawn(move || run_unix_media_thread(ev_tx, upd_rx));
        }

        (
            Self {
                tx: upd_tx,
                backend_name,
                last_video_id: None,
                last_status: PlaybackStatus::Idle,
                last_position_sec: 0,
            },
            ev_rx,
        )
    }

    pub fn backend_name(&self) -> &str {
        &self.backend_name
    }

    /// Pushes current playback metadata & state to the OS media controls (throttled/deduplicated).
    pub fn update_playback(&mut self, current: Option<&MediaItem>, snap: &PlaybackSnapshot) {
        let vid = current.and_then(|c| c.video_id.clone());
        let pos_sec = snap.position_ms / 1000;

        // Only send when track, playback status, or whole-second cadence (every 3s while playing) changes.
        let track_changed = vid != self.last_video_id;
        let status_changed = snap.status != self.last_status;
        let seek_or_cadence = pos_sec.abs_diff(self.last_position_sec) >= 3;

        if !track_changed && !status_changed && !seek_or_cadence {
            return;
        }

        self.last_video_id = vid.clone();
        self.last_status = snap.status;
        self.last_position_sec = pos_sec;

        let (title, artist, cover_url) = if let Some(track) = current {
            (
                track.title.clone(),
                track
                    .subtitle
                    .split(['•', '·'])
                    .next()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("YouTube Music")
                    .to_string(),
                track.thumbnail_url.clone(),
            )
        } else {
            (String::new(), String::new(), None)
        };

        let _ = self.tx.send(MediaUpdate {
            video_id: vid,
            title,
            artist,
            cover_url,
            duration_ms: snap.duration_ms,
            position_ms: snap.position_ms,
            status: snap.status,
        });
    }
}

fn platform_backend_label() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "Windows SMTC + Global Hotkeys"
    }
    #[cfg(target_os = "linux")]
    {
        "Linux MPRIS2 (zbus)"
    }
    #[cfg(target_os = "macos")]
    {
        "macOS MPNowPlayingInfoCenter"
    }
}

fn map_souvlaki_event(ev: MediaControlEvent) -> Option<OsMediaEvent> {
    match ev {
        MediaControlEvent::Play => Some(OsMediaEvent::Play),
        MediaControlEvent::Pause => Some(OsMediaEvent::Pause),
        MediaControlEvent::Toggle => Some(OsMediaEvent::Toggle),
        MediaControlEvent::Next => Some(OsMediaEvent::Next),
        MediaControlEvent::Previous => Some(OsMediaEvent::Previous),
        MediaControlEvent::Stop => Some(OsMediaEvent::Stop),
        MediaControlEvent::SetPosition(MediaPosition(dur)) => {
            Some(OsMediaEvent::SeekToMs(dur.as_millis() as u64))
        }
        MediaControlEvent::Raise => Some(OsMediaEvent::Raise),
        _ => None,
    }
}

fn apply_update(
    controls: &mut MediaControls,
    upd: &MediaUpdate,
    last_sent_vid: &mut Option<String>,
) {
    if upd.video_id != *last_sent_vid {
        *last_sent_vid = upd.video_id.clone();
        if !upd.title.is_empty() {
            let duration = (upd.duration_ms > 0).then(|| Duration::from_millis(upd.duration_ms));
            let _ = controls.set_metadata(MediaMetadata {
                title: Some(&upd.title),
                artist: Some(&upd.artist),
                album: Some("GlassTube"),
                duration,
                cover_url: upd.cover_url.as_deref(),
            });
        }
    }

    let progress = Some(MediaPosition(Duration::from_millis(upd.position_ms)));
    let playback = match upd.status {
        PlaybackStatus::Playing | PlaybackStatus::Buffering => MediaPlayback::Playing { progress },
        PlaybackStatus::Paused => MediaPlayback::Paused { progress },
        PlaybackStatus::Idle => MediaPlayback::Stopped,
    };
    let _ = controls.set_playback(playback);
}

#[cfg(not(target_os = "windows"))]
fn run_unix_media_thread(ev_tx: mpsc::Sender<OsMediaEvent>, upd_rx: mpsc::Receiver<MediaUpdate>) {
    let config = PlatformConfig {
        dbus_name: "glasstube",
        display_name: "GlassTube",
        hwnd: None,
    };
    let mut controls = match MediaControls::new(config) {
        Ok(c) => c,
        Err(err) => {
            warn!("OS media controls unavailable: {err:?}");
            return;
        }
    };
    if let Err(err) = controls.attach(move |event| {
        if let Some(mapped) = map_souvlaki_event(event) {
            let _ = ev_tx.send(mapped);
        }
    }) {
        warn!("failed attaching OS media controls: {err:?}");
        return;
    }

    info!(
        "OS media controls initialized ({})",
        platform_backend_label()
    );
    let mut last_vid: Option<String> = None;
    while let Ok(upd) = upd_rx.recv() {
        apply_update(&mut controls, &upd, &mut last_vid);
    }
}

#[cfg(target_os = "windows")]
fn run_windows_media_thread(
    ev_tx: mpsc::Sender<OsMediaEvent>,
    upd_rx: mpsc::Receiver<MediaUpdate>,
) {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_CONTROL, RegisterHotKey, UnregisterHotKey, VK_LEFT, VK_RIGHT, VK_SPACE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE,
        PeekMessageW, RegisterClassW, TranslateMessage, WM_HOTKEY, WNDCLASSW, WS_OVERLAPPED,
    };

    const HK_TOGGLE: i32 = 1;
    const HK_NEXT: i32 = 2;
    const HK_PREV: i32 = 3;

    let class_name: Vec<u16> = "GlassTubeMediaHiddenWindow\0".encode_utf16().collect();
    let window_title: Vec<u16> = "GlassTube\0".encode_utf16().collect();

    // SAFETY: Standard Win32 hidden message-only window creation strictly local to this worker thread.
    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(std::ptr::null());
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(DefWindowProcW),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        RegisterClassW(&wc);
        // WinRT ISystemMediaTransportControlsInterop::GetForWindow requires a top-level HWND
        // (not HWND_MESSAGE). Leaving it unshown keeps it 100% invisible with no taskbar entry.
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            window_title.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        )
    };

    if hwnd.is_null() {
        warn!("failed creating hidden Win32 message window for SMTC");
        return;
    }

    // Register global media shortcuts (Ctrl+Alt+Space, Ctrl+Alt+Right, Ctrl+Alt+Left).
    // SAFETY: Valid HWND owned by this thread.
    unsafe {
        let mods = MOD_CONTROL | MOD_ALT;
        let _ = RegisterHotKey(hwnd, HK_TOGGLE, mods, u32::from(VK_SPACE));
        let _ = RegisterHotKey(hwnd, HK_NEXT, mods, u32::from(VK_RIGHT));
        let _ = RegisterHotKey(hwnd, HK_PREV, mods, u32::from(VK_LEFT));
    }

    let config = PlatformConfig {
        dbus_name: "glasstube",
        display_name: "GlassTube",
        hwnd: Some(hwnd),
    };

    let mut controls = match MediaControls::new(config) {
        Ok(c) => Some(c),
        Err(err) => {
            warn!("Windows SMTC unavailable: {err:?}");
            None
        }
    };

    if let Some(c) = controls.as_mut() {
        let ev_tx_cb = ev_tx.clone();
        if let Err(err) = c.attach(move |event| {
            if let Some(mapped) = map_souvlaki_event(event) {
                let _ = ev_tx_cb.send(mapped);
            }
        }) {
            warn!("failed attaching Windows SMTC callbacks: {err:?}");
            controls = None;
        } else {
            info!("Windows SMTC + Global Hotkeys initialized");
        }
    }

    let mut last_vid: Option<String> = None;
    loop {
        // Pump pending Win32 messages (including global WM_HOTKEY notifications).
        // SAFETY: Standard Win32 PeekMessageW loop on the window's owning thread.
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, hwnd, 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_HOTKEY {
                    match msg.wParam as i32 {
                        HK_TOGGLE => {
                            let _ = ev_tx.send(OsMediaEvent::Toggle);
                        }
                        HK_NEXT => {
                            let _ = ev_tx.send(OsMediaEvent::Next);
                        }
                        HK_PREV => {
                            let _ = ev_tx.send(OsMediaEvent::Previous);
                        }
                        _ => {}
                    }
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        // Apply any queued metadata/playback updates with a short timeout so hotkeys stay responsive.
        match upd_rx.recv_timeout(Duration::from_millis(50)) {
            Ok(upd) => {
                if let Some(c) = controls.as_mut() {
                    apply_update(c, &upd, &mut last_vid);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    // SAFETY: Clean up hotkeys and hidden HWND owned by this thread.
    unsafe {
        let _ = UnregisterHotKey(hwnd, HK_TOGGLE);
        let _ = UnregisterHotKey(hwnd, HK_NEXT);
        let _ = UnregisterHotKey(hwnd, HK_PREV);
        let _ = DestroyWindow(hwnd);
    }
}
