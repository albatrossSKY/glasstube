use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures_util::{SinkExt, StreamExt};
use gt_integrations::{ControlBusCommand, ControlBusSnapshot};
use parking_lot::Mutex;
use rust_glass::Waker;
use rust_glass::context::Order;
use rust_glass::prelude::*;
use tokio::sync::mpsc;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

struct SharedLyricsState {
    snapshot: Mutex<ControlBusSnapshot>,
    disconnected: AtomicBool,
    waker: Mutex<Option<Waker>>,
}

struct DesktopLyricsApp {
    shared: Arc<SharedLyricsState>,
    cmd_tx: mpsc::UnboundedSender<ControlBusCommand>,
    applied_click_through: bool,
    #[cfg(target_os = "windows")]
    hwnd: isize,
}

impl DesktopLyricsApp {
    fn send(&self, cmd: ControlBusCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    fn begin_native_drag(&self) {
        #[cfg(target_os = "windows")]
        if self.hwnd != 0 {
            unsafe {
                windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
                windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                    self.hwnd as windows_sys::Win32::Foundation::HWND,
                    windows_sys::Win32::UI::WindowsAndMessaging::WM_NCLBUTTONDOWN,
                    windows_sys::Win32::UI::WindowsAndMessaging::HTCAPTION as usize,
                    0,
                );
            }
        }
    }

    fn apply_click_through(&mut self, locked: bool) {
        if self.applied_click_through == locked {
            return;
        }
        self.applied_click_through = locked;
        #[cfg(target_os = "windows")]
        if self.hwnd != 0 {
            use windows_sys::Win32::Foundation::HWND;
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                GWL_EXSTYLE, GetWindowLongW, LWA_ALPHA, SetLayeredWindowAttributes, SetWindowLongW,
                WS_EX_LAYERED, WS_EX_TRANSPARENT,
            };
            let hwnd = self.hwnd as HWND;
            unsafe {
                let mut ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
                ex |= WS_EX_LAYERED;
                if locked {
                    ex |= WS_EX_TRANSPARENT;
                } else {
                    ex &= !WS_EX_TRANSPARENT;
                }
                SetWindowLongW(hwnd, GWL_EXSTYLE, ex as i32);
                // Slightly translucent when locked so games/apps remain clearly visible underneath!
                let alpha = if locked { 215 } else { 242 };
                SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA);
            }
        }
    }
}

impl App for DesktopLyricsApp {
    fn window_created(&mut self, window: &rust_glass::winit::window::Window) {
        use rust_glass::winit::window::WindowLevel;
        window.set_window_level(WindowLevel::AlwaysOnTop);
        window.set_decorations(false);
        window.set_resizable(false);

        #[cfg(target_os = "windows")]
        {
            use rust_glass::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(handle) = window.window_handle()
                && let RawWindowHandle::Win32(w32) = handle.as_raw()
            {
                self.hwnd = w32.hwnd.get();
                let pref = windows_sys::Win32::Graphics::Dwm::DWMWCP_ROUND as u32;
                unsafe {
                    let _ = windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(
                        self.hwnd as windows_sys::Win32::Foundation::HWND,
                        windows_sys::Win32::Graphics::Dwm::DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                        (&raw const pref).cast(),
                        std::mem::size_of::<u32>() as u32,
                    );
                }
            }
        }
    }

    fn setup(&mut self, ctx: &mut Context) {
        *self.shared.waker.lock() = ctx.waker();
    }

    fn update(&mut self, ctx: &mut Context, _info: &FrameInfo) {
        if self.shared.disconnected.load(Ordering::Relaxed) {
            std::process::exit(0);
        }
        if self.shared.waker.lock().is_none() {
            *self.shared.waker.lock() = ctx.waker();
        }

        let snap = self.shared.snapshot.lock().clone();
        self.apply_click_through(snap.lyrics_click_through);

        ctx.theme.dark = true;
        ctx.theme.accent = Color::rgba(
            snap.accent_rgb[0],
            snap.accent_rgb[1],
            snap.accent_rgb[2],
            1.0,
        );
        ctx.theme.glass_tint = 0.24;

        let screen = ctx.screen;
        {
            let mut bg = ctx.background();
            bg.gradient(
                screen,
                0.0,
                Color::rgba(
                    0.04 + snap.accent_rgb[0] * 0.14,
                    0.04 + snap.accent_rgb[1] * 0.10,
                    0.07 + snap.accent_rgb[2] * 0.15,
                    1.0,
                ),
                Color::rgba(0.02, 0.02, 0.04, 1.0),
                vec2(0.5, 1.0),
            );
        }

        Panel::new("desktop_lyrics_bar", screen.shrink(4.0))
            .order(Order::Window)
            .corner(Corner::Radius(20.0))
            .padding(10.0)
            .show(ctx, |ui| {
                // Top compact control strip (hidden when click-through locked for pure karaoke focus!)
                if !snap.lyrics_click_through {
                    ui.horizontal(|ui| {
                        let drag_w = (ui.available_width() - 170.0).max(120.0);
                        let drag_r = ui.allocate_response(vec2(drag_w, 22.0), Sense::Drag);
                        if drag_r.pressed {
                            self.begin_native_drag();
                        }
                        let track_meta = format!("♪ {} — {}  (drag here)", snap.title, snap.artist);
                        let ms = TextStyle::new(11.5).truncate(drag_w);
                        let ml = ui.layout_text(&track_meta, &ms);
                        ui.painter()
                            .text(drag_r.rect.min, &ml, Color::WHITE.alpha(0.62));

                        ui.spacer();
                        if ui
                            .add(Button::new("Lock Click-Through").small().clear())
                            .clicked()
                        {
                            self.send(ControlBusCommand::SetLyricsClickThrough { locked: true });
                        }
                        if ui
                            .add(Button::icon_only(Icon::Close).small().clear())
                            .clicked()
                        {
                            std::process::exit(0);
                        }
                    });
                    ui.space(4.0);
                }

                // Centered 2-line synced karaoke lyrics display
                let avail_w = ui.available_width().max(200.0);
                let main_text = snap
                    .lyric_current
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("♪ Listening — waiting for synced lyrics…");

                let main_style = TextStyle::new(20.0)
                    .weight(Weight::Bold)
                    .truncate(avail_w - 16.0);
                let main_layout = ui.layout_text(main_text, &main_style);
                let main_r = ui.allocate(vec2(avail_w, main_layout.size.y.max(28.0)));
                let mx = main_r.center().x - main_layout.size.x * 0.5;
                let my = main_r.center().y - main_layout.size.y * 0.5;
                {
                    let accent = ui.ctx.theme.accent;
                    let mut p = ui.painter();
                    // Soft luminous accent glow behind active lyric line
                    p.fill(
                        Rect::from_center_size(
                            main_r.center(),
                            vec2((main_layout.size.x + 36.0).min(avail_w), 26.0),
                        ),
                        Corner::Capsule,
                        accent.alpha(0.16),
                    );
                    p.text(vec2(mx, my), &main_layout, Color::WHITE);
                }

                if let Some(next_line) = snap.lyric_next.as_deref().filter(|s| !s.trim().is_empty())
                {
                    let next_style = TextStyle::new(13.0).truncate(avail_w - 24.0);
                    let next_layout = ui.layout_text(next_line, &next_style);
                    let next_r = ui.allocate(vec2(avail_w, next_layout.size.y.max(18.0)));
                    let nx = next_r.center().x - next_layout.size.x * 0.5;
                    let ny = next_r.center().y - next_layout.size.y * 0.5;
                    ui.painter()
                        .text(vec2(nx, ny), &next_layout, Color::WHITE.alpha(0.58));
                }
            });
    }
}

/// Entry point when `glasstube --desktop-lyrics <ws_port>` is spawned.
pub fn run_desktop_lyrics_process(ws_port: u16) -> anyhow::Result<()> {
    let shared = Arc::new(SharedLyricsState {
        snapshot: Mutex::new(ControlBusSnapshot::default()),
        disconnected: AtomicBool::new(false),
        waker: Mutex::new(None),
    });
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<ControlBusCommand>();

    let shared_bg = Arc::clone(&shared);
    std::thread::Builder::new()
        .name("gt-lyrics-ws".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("lyrics runtime");
            rt.block_on(async move {
                let url = format!("ws://127.0.0.1:{ws_port}");
                let Ok((ws, _)) = connect_async(&url).await else {
                    shared_bg.disconnected.store(true, Ordering::Relaxed);
                    return;
                };
                let (mut sink, mut reader) = ws.split();

                let writer = tokio::spawn(async move {
                    while let Some(cmd) = cmd_rx.recv().await {
                        if let Ok(json) = serde_json::to_string(&cmd)
                            && sink.send(Message::Text(json.into())).await.is_err()
                        {
                            break;
                        }
                    }
                });

                while let Some(Ok(msg)) = reader.next().await {
                    if let Message::Text(txt) = msg
                        && let Ok(snap) = serde_json::from_str::<ControlBusSnapshot>(&txt)
                    {
                        *shared_bg.snapshot.lock() = snap;
                        if let Some(wk) = shared_bg.waker.lock().as_ref() {
                            wk.wake();
                        }
                    }
                }
                writer.abort();
                shared_bg.disconnected.store(true, Ordering::Relaxed);
                if let Some(wk) = shared_bg.waker.lock().as_ref() {
                    wk.wake();
                }
            });
        })?;

    let (iw, ih, irgba) = gt_platform::glasstube_icon_rgba(32);
    let opts = Options {
        title: "GlassTube Floating Lyrics".into(),
        size: (740.0, 108.0),
        min_size: Some((520.0, 96.0)),
        vsync: true,
        low_power: true,
        visible: true,
        icon: Some(rust_glass::WindowIcon {
            width: iw,
            height: ih,
            rgba: irgba,
        }),
        ..Options::default()
    };

    rust_glass::run(
        opts,
        DesktopLyricsApp {
            shared,
            cmd_tx,
            applied_click_through: false,
            #[cfg(target_os = "windows")]
            hwnd: 0,
        },
    )
    .map_err(|e| anyhow::anyhow!("desktop-lyrics error: {e}"))
}
