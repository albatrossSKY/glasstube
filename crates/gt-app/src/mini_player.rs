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

type PendingArtFrame = (String, u32, u32, Vec<u8>);

struct SharedCompanionState {
    snapshot: Mutex<ControlBusSnapshot>,
    pending_art: Mutex<Option<PendingArtFrame>>,
    disconnected: AtomicBool,
    waker: Mutex<Option<Waker>>,
}

struct MiniPlayerApp {
    shared: Arc<SharedCompanionState>,
    cmd_tx: mpsc::UnboundedSender<ControlBusCommand>,
    art_url: Option<String>,
    art_id: Option<ImageId>,
    #[cfg(target_os = "windows")]
    hwnd: isize,
}

impl MiniPlayerApp {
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
}

impl App for MiniPlayerApp {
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
                // Apply crisp Windows 11 rounded corners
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

    fn images_lost(&mut self, _ctx: &mut Context) {
        self.art_id = None;
        self.art_url = None;
    }

    fn update(&mut self, ctx: &mut Context, _info: &FrameInfo) {
        if self.shared.disconnected.load(Ordering::Relaxed) {
            std::process::exit(0);
        }
        if self.shared.waker.lock().is_none() {
            *self.shared.waker.lock() = ctx.waker();
        }

        if let Some((url, w, h, rgba)) = self.shared.pending_art.lock().take() {
            if let Some(old) = self.art_id.take() {
                ctx.remove_image(old);
            }
            self.art_id = Some(ctx.add_image(w, h, rgba));
            self.art_url = Some(url);
        }

        let snap = self.shared.snapshot.lock().clone();
        ctx.theme.dark = true;
        ctx.theme.accent = Color::rgba(
            snap.accent_rgb[0],
            snap.accent_rgb[1],
            snap.accent_rgb[2],
            1.0,
        );
        ctx.theme.glass_tint = 0.32;

        // Ambient liquid-glass backdrop synced to active track colors
        let screen = ctx.screen;
        {
            let mut bg = ctx.background();
            let top = Color::rgba(
                0.05 + snap.accent_rgb[0] * 0.22,
                0.05 + snap.accent_rgb[1] * 0.16,
                0.08 + snap.accent_rgb[2] * 0.22,
                1.0,
            );
            let bot = Color::rgba(
                0.03 + snap.secondary_rgb[0] * 0.16,
                0.03 + snap.secondary_rgb[1] * 0.14,
                0.06 + snap.secondary_rgb[2] * 0.18,
                1.0,
            );
            bg.gradient(screen, 0.0, top, bot, vec2(0.4, 1.0));
        }

        Panel::new("mini_player_pill", screen.shrink(4.0))
            .order(Order::Window)
            .corner(Corner::Radius(20.0))
            .padding(10.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    // Album art square (dragging art also moves the mini-player pill!)
                    let art_r = ui.allocate_response(vec2(84.0, 84.0), Sense::Drag);
                    if art_r.pressed {
                        self.begin_native_drag();
                    }
                    {
                        let mut p = ui.painter();
                        if let Some(id) = self.art_id {
                            p.image(
                                art_r.rect,
                                Corner::Radius(12.0),
                                id,
                                rect(0.0, 0.0, 1.0, 1.0),
                                Color::WHITE,
                            );
                        } else {
                            p.fill(
                                art_r.rect,
                                Corner::Radius(12.0),
                                Color::rgba(1.0, 1.0, 1.0, 0.08),
                            );
                            p.icon(
                                art_r.rect.center(),
                                26.0,
                                Icon::Music,
                                Color::WHITE.alpha(0.65),
                            );
                        }
                    }

                    ui.space(10.0);

                    Fill::new().min(180.0).show(ui, |ui| {
                        // Top header row: Track title (drag handle) + Expand + Close
                        ui.horizontal(|ui| {
                            Fill::new().min(120.0).show(ui, |ui| {
                                let title = truncate_chars(&snap.title, 22);
                                let drag_r = ui.allocate_response(
                                    vec2(ui.available_width().max(80.0), 22.0),
                                    Sense::Drag,
                                );
                                if drag_r.pressed {
                                    self.begin_native_drag();
                                }
                                let ts = TextStyle::new(14.5)
                                    .weight(Weight::Semibold)
                                    .truncate(drag_r.rect.width());
                                let tl = ui.layout_text(&title, &ts);
                                ui.painter().text(drag_r.rect.min, &tl, Color::WHITE);
                            });

                            if ui
                                .add(Button::icon_only(Icon::Window).small().clear())
                                .clicked()
                            {
                                self.send(ControlBusCommand::FocusMainWindow);
                            }
                            if ui
                                .add(Button::icon_only(Icon::Close).small().clear())
                                .clicked()
                            {
                                std::process::exit(0);
                            }
                        });

                        ui.caption(&truncate_chars(&snap.artist, 30));
                        ui.space(4.0);

                        // Transport + live interactive seek bar
                        ui.horizontal(|ui| {
                            if ui
                                .add(Button::icon_only(Icon::Backward).small().clear())
                                .clicked()
                            {
                                self.send(ControlBusCommand::PrevTrack);
                            }
                            let play_ic = if snap.is_playing {
                                Icon::Pause
                            } else {
                                Icon::Play
                            };
                            if ui
                                .add(Button::icon_only(play_ic).small().prominent())
                                .clicked()
                            {
                                self.send(ControlBusCommand::TogglePlayPause);
                            }
                            if ui
                                .add(Button::icon_only(Icon::Forward).small().clear())
                                .clicked()
                            {
                                self.send(ControlBusCommand::NextTrack);
                            }
                            ui.space(6.0);
                            let mut frac = if snap.duration_ms > 0 {
                                (snap.position_ms as f32 / snap.duration_ms as f32).clamp(0.0, 1.0)
                            } else {
                                0.0
                            };
                            let sw = ui.available_width().max(60.0);
                            if ui.add(Slider::new(&mut frac, 0.0..=1.0).width(sw)).changed
                                && snap.duration_ms > 0
                            {
                                let pos = (frac * snap.duration_ms as f32).round() as u64;
                                self.send(ControlBusCommand::SeekToMs { position_ms: pos });
                            }
                        });

                        // Subtle 16-bar live spectrum strip along bottom edge
                        ui.space(4.0);
                        let spec_w = ui.available_width().max(80.0);
                        let spec_r = ui.allocate(vec2(spec_w, 12.0));
                        let accent = ui.ctx.theme.accent;
                        let gap = 2.0;
                        let bw = ((spec_w - gap * 15.0) / 16.0).max(2.0);
                        let mut p = ui.painter();
                        for i in 0..16 {
                            let lvl = snap.bands[i * 2].clamp(0.08, 1.0);
                            let bh = (spec_r.height() * lvl).max(2.0);
                            let x = spec_r.min.x + i as f32 * (bw + gap);
                            p.fill(
                                rect(x, spec_r.max.y - bh, bw, bh),
                                Corner::Capsule,
                                accent.alpha(0.35 + 0.55 * lvl),
                            );
                        }
                    });
                });
            });
    }
}

/// Entry point when `glasstube --mini-player <ws_port>` is spawned.
pub fn run_mini_player_process(ws_port: u16) -> anyhow::Result<()> {
    let shared = Arc::new(SharedCompanionState {
        snapshot: Mutex::new(ControlBusSnapshot::default()),
        pending_art: Mutex::new(None),
        disconnected: AtomicBool::new(false),
        waker: Mutex::new(None),
    });
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<ControlBusCommand>();

    let shared_bg = Arc::clone(&shared);
    std::thread::Builder::new()
        .name("gt-mini-ws".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("mini runtime");
            rt.block_on(async move {
                let url = format!("ws://127.0.0.1:{ws_port}");
                let Ok((ws, _)) = connect_async(&url).await else {
                    shared_bg.disconnected.store(true, Ordering::Relaxed);
                    return;
                };
                let (mut sink, mut reader) = ws.split();
                let http = reqwest::Client::new();
                let mut fetched_url: Option<String> = None;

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
                        if snap.thumbnail_url != fetched_url
                            && let Some(art_url) = snap.thumbnail_url.clone()
                        {
                            fetched_url = Some(art_url.clone());
                            let http_c = http.clone();
                            let sh = Arc::clone(&shared_bg);
                            tokio::spawn(async move {
                                if let Ok(resp) = http_c.get(&art_url).send().await
                                    && let Ok(bytes) = resp.bytes().await
                                    && let Ok(img) = image::load_from_memory(&bytes)
                                {
                                    let rgba_img = img
                                        .resize_to_fill(
                                            168,
                                            168,
                                            image::imageops::FilterType::Triangle,
                                        )
                                        .to_rgba8();
                                    let (w, h) = rgba_img.dimensions();
                                    *sh.pending_art.lock() =
                                        Some((art_url, w, h, rgba_img.into_raw()));
                                    if let Some(wk) = sh.waker.lock().as_ref() {
                                        wk.wake();
                                    }
                                }
                            });
                        }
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
        title: "GlassTube Mini-Player".into(),
        size: (418.0, 128.0),
        min_size: Some((380.0, 118.0)),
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
        MiniPlayerApp {
            shared,
            cmd_tx,
            art_url: None,
            art_id: None,
            #[cfg(target_os = "windows")]
            hwnd: 0,
        },
    )
    .map_err(|e| anyhow::anyhow!("mini-player error: {e}"))
}

fn truncate_chars(s: &str, max: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}
