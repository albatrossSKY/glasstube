use std::sync::mpsc::{self, Receiver};

use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{
    Icon as TrayRgbaIcon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
};

/// Semantic actions triggered by clicking the native System Tray icon or its context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ShowWindow,
    TogglePlayPause,
    NextTrack,
    PrevTrack,
    ToggleMute,
    ToggleMiniPlayer,
    ToggleDesktopLyrics,
    ToggleLyricsClickThrough,
    Quit,
}

/// Generates a crisp anti-aliased Liquid Glass crimson Play emblem (`size × size` RGBA8)
/// suitable for both the OS window/taskbar icon and native System Tray icon.
pub fn glasstube_icon_rgba(size: u32) -> (u32, u32, Vec<u8>) {
    let s = size.max(16);
    let mut rgba = vec![0u8; (s * s * 4) as usize];
    let center = (s as f32 - 1.0) * 0.5;
    let radius = s as f32 * 0.46;

    // Normalized triangle vertices inside the circle for the white Play icon
    let ax = -0.26_f32;
    let ay = -0.34_f32;
    let bx = -0.26_f32;
    let by = 0.34_f32;
    let cx = 0.38_f32;
    let cy = 0.0_f32;

    for y in 0..s {
        for x in 0..s {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let dist = (dx * dx + dy * dy).sqrt();
            let alpha_edge = (radius + 0.8 - dist).clamp(0.0, 1.0);
            if alpha_edge <= 0.0 {
                continue;
            }

            // Normalized [-1, 1] coordinates inside circle
            let nx = dx / radius;
            let ny = dy / radius;

            // Deep crimson -> magenta Liquid Glass radial sheen + bright specular rim
            let grad_t = ((ny + 1.0) * 0.5).clamp(0.0, 1.0);
            let mut r = 0.96 - grad_t * 0.24;
            let mut g = 0.20 - grad_t * 0.08;
            let mut b = 0.34 + grad_t * 0.16;

            // Top-left glass specular highlight
            let spec = (1.0 - ((nx + 0.32).hypot(ny + 0.40) * 1.45)).clamp(0.0, 1.0);
            r = (r + spec * 0.24).min(1.0);
            g = (g + spec * 0.22).min(1.0);
            b = (b + spec * 0.24).min(1.0);

            // Crisp specular outer rim
            let rim = (1.0 - ((dist - (radius - 1.3)).abs() / 1.6)).clamp(0.0, 1.0);
            r = (r + rim * 0.28).min(1.0);
            g = (g + rim * 0.28).min(1.0);
            b = (b + rim * 0.32).min(1.0);

            // Anti-aliased white play triangle via barycentric / signed edge distance
            let e1 = (bx - ax) * (ny - ay) - (by - ay) * (nx - ax);
            let e2 = (cx - bx) * (ny - by) - (cy - by) * (nx - bx);
            let e3 = (ax - cx) * (ny - cy) - (ay - cy) * (nx - cx);
            let min_e = e1.min(e2).min(e3);
            let tri_cov = ((min_e + 0.03) / 0.06).clamp(0.0, 1.0);
            if e1 > -0.03 && e2 > -0.03 && e3 > -0.03 {
                r = r + (1.0 - r) * tri_cov;
                g = g + (1.0 - g) * tri_cov;
                b = b + (1.0 - b) * tri_cov;
            }

            let idx = ((y * s + x) * 4) as usize;
            rgba[idx] = (r * 255.0).round() as u8;
            rgba[idx + 1] = (g * 255.0).round() as u8;
            rgba[idx + 2] = (b * 255.0).round() as u8;
            rgba[idx + 3] = (alpha_edge * 255.0).round() as u8;
        }
    }
    (s, s, rgba)
}

/// Active native System Tray icon handle (must stay alive on the main UI thread on Windows/macOS).
pub struct SystemTrayHandle {
    tray: TrayIcon,
    id_show: MenuId,
    id_play_pause: MenuId,
    id_next: MenuId,
    id_prev: MenuId,
    id_mute: MenuId,
    id_mini: MenuId,
    id_lyrics: MenuId,
    id_lyrics_lock: MenuId,
    id_quit: MenuId,
}

impl SystemTrayHandle {
    /// Creates the native OS System Tray icon & context menu. Must be called on the main GUI thread
    /// on Windows and macOS. Returns `None` gracefully on headless environments.
    pub fn try_create() -> Option<Self> {
        let menu = Menu::new();
        let show = MenuItem::new("Show GlassTube", true, None);
        let play_pause = MenuItem::new("Play / Pause", true, None);
        let next = MenuItem::new("Next Track", true, None);
        let prev = MenuItem::new("Previous Track", true, None);
        let mute = MenuItem::new("Mute / Unmute", true, None);
        let mini = MenuItem::new("Floating Mini-Player", true, None);
        let lyrics = MenuItem::new("Desktop Floating Lyrics", true, None);
        let lyrics_lock = MenuItem::new("Toggle Lyrics Click-Through", true, None);
        let quit = MenuItem::new("Quit GlassTube", true, None);

        let _ = menu.append(&show);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&play_pause);
        let _ = menu.append(&next);
        let _ = menu.append(&prev);
        let _ = menu.append(&mute);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&mini);
        let _ = menu.append(&lyrics);
        let _ = menu.append(&lyrics_lock);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&quit);

        let (w, h, rgba) = glasstube_icon_rgba(32);
        let icon = TrayRgbaIcon::from_rgba(rgba, w, h).ok()?;

        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("GlassTube — YouTube Music")
            .with_icon(icon)
            .build()
            .ok()?;

        Some(Self {
            tray,
            id_show: show.id().clone(),
            id_play_pause: play_pause.id().clone(),
            id_next: next.id().clone(),
            id_prev: prev.id().clone(),
            id_mute: mute.id().clone(),
            id_mini: mini.id().clone(),
            id_lyrics: lyrics.id().clone(),
            id_lyrics_lock: lyrics_lock.id().clone(),
            id_quit: quit.id().clone(),
        })
    }

    /// Updates the hover tooltip (e.g. `"GlassTube — Midnight City · M83"`).
    pub fn set_tooltip(&self, text: &str) {
        let _ = self.tray.set_tooltip(Some(text));
    }

    /// Drains any pending tray icon clicks or context menu selections without blocking.
    pub fn poll_actions(&self) -> Vec<TrayAction> {
        let mut actions = Vec::new();
        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = ev
            {
                actions.push(TrayAction::ShowWindow);
            }
        }
        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            let id = ev.id();
            if *id == self.id_show {
                actions.push(TrayAction::ShowWindow);
            } else if *id == self.id_play_pause {
                actions.push(TrayAction::TogglePlayPause);
            } else if *id == self.id_next {
                actions.push(TrayAction::NextTrack);
            } else if *id == self.id_prev {
                actions.push(TrayAction::PrevTrack);
            } else if *id == self.id_mute {
                actions.push(TrayAction::ToggleMute);
            } else if *id == self.id_mini {
                actions.push(TrayAction::ToggleMiniPlayer);
            } else if *id == self.id_lyrics {
                actions.push(TrayAction::ToggleDesktopLyrics);
            } else if *id == self.id_lyrics_lock {
                actions.push(TrayAction::ToggleLyricsClickThrough);
            } else if *id == self.id_quit {
                actions.push(TrayAction::Quit);
            }
        }
        actions
    }

    /// Spawns a lightweight notifier thread that invokes `wake` whenever any tray icon or menu
    /// event arrives, ensuring the UI loop wakes immediately even while hidden in the tray!
    pub fn spawn_wake_forwarder(&self, wake: Box<dyn Fn() + Send + Sync>) -> Receiver<TrayAction> {
        let (tx, rx) = mpsc::channel();
        let id_show = self.id_show.clone();
        let id_play_pause = self.id_play_pause.clone();
        let id_next = self.id_next.clone();
        let id_prev = self.id_prev.clone();
        let id_mute = self.id_mute.clone();
        let id_mini = self.id_mini.clone();
        let id_lyrics = self.id_lyrics.clone();
        let id_lyrics_lock = self.id_lyrics_lock.clone();
        let id_quit = self.id_quit.clone();

        let _ = std::thread::Builder::new()
            .name("gt-tray-watcher".into())
            .spawn(move || {
                loop {
                    let mut woke = false;
                    while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
                        if let TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } = ev
                        {
                            if tx.send(TrayAction::ShowWindow).is_err() {
                                return;
                            }
                            woke = true;
                        }
                    }
                    while let Ok(ev) = MenuEvent::receiver().try_recv() {
                        let id = ev.id();
                        let act = if *id == id_show {
                            Some(TrayAction::ShowWindow)
                        } else if *id == id_play_pause {
                            Some(TrayAction::TogglePlayPause)
                        } else if *id == id_next {
                            Some(TrayAction::NextTrack)
                        } else if *id == id_prev {
                            Some(TrayAction::PrevTrack)
                        } else if *id == id_mute {
                            Some(TrayAction::ToggleMute)
                        } else if *id == id_mini {
                            Some(TrayAction::ToggleMiniPlayer)
                        } else if *id == id_lyrics {
                            Some(TrayAction::ToggleDesktopLyrics)
                        } else if *id == id_lyrics_lock {
                            Some(TrayAction::ToggleLyricsClickThrough)
                        } else if *id == id_quit {
                            Some(TrayAction::Quit)
                        } else {
                            None
                        };
                        if let Some(a) = act {
                            if tx.send(a).is_err() {
                                return;
                            }
                            woke = true;
                        }
                    }
                    if woke {
                        wake();
                    }
                    std::thread::sleep(std::time::Duration::from_millis(60));
                }
            });
        rx
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_non_empty_glasstube_icon_rgba() {
        let (w, h, rgba) = glasstube_icon_rgba(32);
        assert_eq!((w, h), (32, 32));
        assert_eq!(rgba.len(), 32 * 32 * 4);
        let opaque = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] > 200)
            .count();
        assert!(opaque > 400, "expected crisp filled circular icon");
    }
}
