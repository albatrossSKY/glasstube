//! Native window chrome integration:
//! - On Windows: removes the opaque Win32 title bar cleanly via `WM_NCCALCSIZE` while preserving
//!   native Windows 11 rounded corners, drop shadows, Aero Snap, and edge resizing via DWM +
//!   `WM_NCHITTEST`, enabling a seamless optical Liquid Glass title bar rendered by `rust-glass`.
//!   Simultaneously captures native mouse side buttons (`WM_XBUTTONDOWN` / `WM_APPCOMMAND`) for
//!   browser-style Back / Forward in-app navigation.
//! - On macOS / Linux: compiles cleanly as a zero-overhead no-op keeping standard OS window chrome.

/// Logical height (in points) of the custom Liquid Glass top title bar when active.
pub const CUSTOM_TITLE_BAR_HEIGHT: f32 = 46.0;

/// Left logical width reserved for interactive controls (Back / Forward buttons) in the title bar.
pub const TITLE_BAR_LEFT_INTERACTIVE_WIDTH: f32 = 104.0;

/// Right logical width reserved for interactive window controls (Minimize / Maximize / Close).
pub const TITLE_BAR_RIGHT_INTERACTIVE_WIDTH: f32 = 148.0;

/// Navigation events emitted by native OS mouse Back/Forward buttons or multimedia/fullscreen keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowNavEvent {
    Back,
    Forward,
    ToggleFullscreen,
}

#[cfg(target_os = "windows")]
type SavedRestoreSlot = std::sync::Arc<std::sync::Mutex<Option<([i32; 4], bool)>>>;

/// Cross-platform handle to control the host native window (minimize, maximize/restore, fullscreen, close).
#[derive(Debug, Clone, Default)]
pub struct WindowChromeHandle {
    #[cfg(target_os = "windows")]
    hwnd: isize,
    custom_titlebar_active: bool,
    fullscreen: std::sync::Arc<std::sync::atomic::AtomicBool>,
    #[cfg(target_os = "windows")]
    saved_restore: SavedRestoreSlot,
}

impl WindowChromeHandle {
    /// Returns `true` when the custom Liquid Glass title bar is active (seamless frameless glass).
    pub fn is_custom_titlebar_active(&self) -> bool {
        self.custom_titlebar_active
    }

    /// Returns `true` when true OS borderless fullscreen mode is currently active.
    pub fn is_fullscreen(&self) -> bool {
        self.fullscreen.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Enters or exits native borderless monitor fullscreen cleanly, restoring exact prior
    /// window geometry and maximized state on exit.
    pub fn set_fullscreen(&self, enable: bool) {
        let prev = self
            .fullscreen
            .swap(enable, std::sync::atomic::Ordering::Relaxed);
        #[cfg(not(target_os = "windows"))]
        let _ = prev;
        #[cfg(target_os = "windows")]
        if prev != enable && self.hwnd != 0 {
            use std::mem::size_of;
            use windows_sys::Win32::Foundation::{HWND, RECT};
            use windows_sys::Win32::Graphics::Gdi::{
                GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
            };
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                GetWindowRect, IsZoomed, SW_MAXIMIZE, SW_RESTORE, SWP_FRAMECHANGED,
                SWP_NOOWNERZORDER, SetWindowPos, ShowWindow,
            };

            let hwnd = self.hwnd as HWND;
            unsafe {
                if enable {
                    let was_max = IsZoomed(hwnd) != 0;
                    let mut wr = RECT {
                        left: 0,
                        top: 0,
                        right: 0,
                        bottom: 0,
                    };
                    let _ = GetWindowRect(hwnd, &mut wr);
                    if let Ok(mut guard) = self.saved_restore.lock() {
                        *guard = Some(([wr.left, wr.top, wr.right, wr.bottom], was_max));
                    }
                    if was_max {
                        ShowWindow(hwnd, SW_RESTORE);
                    }
                    let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                    let mut mi = MONITORINFO {
                        cbSize: size_of::<MONITORINFO>() as u32,
                        rcMonitor: RECT {
                            left: 0,
                            top: 0,
                            right: 0,
                            bottom: 0,
                        },
                        rcWork: RECT {
                            left: 0,
                            top: 0,
                            right: 0,
                            bottom: 0,
                        },
                        dwFlags: 0,
                    };
                    if GetMonitorInfoW(monitor, &mut mi) != 0 {
                        let r = mi.rcMonitor;
                        SetWindowPos(
                            hwnd,
                            std::ptr::null_mut(),
                            r.left,
                            r.top,
                            r.right - r.left,
                            r.bottom - r.top,
                            SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
                        );
                    }
                } else {
                    let restore = self.saved_restore.lock().ok().and_then(|mut g| g.take());
                    if let Some(([l, t, r, b], was_max)) = restore {
                        if was_max {
                            ShowWindow(hwnd, SW_MAXIMIZE);
                        } else {
                            SetWindowPos(
                                hwnd,
                                std::ptr::null_mut(),
                                l,
                                t,
                                (r - l).max(860),
                                (b - t).max(560),
                                SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
                            );
                        }
                    } else {
                        ShowWindow(hwnd, SW_RESTORE);
                    }
                }
            }
        }
    }

    /// Creates a handle with custom title bar enabled for headless UI layout testing.
    #[doc(hidden)]
    pub fn headless_custom_titlebar() -> Self {
        Self {
            #[cfg(target_os = "windows")]
            hwnd: 0,
            custom_titlebar_active: true,
            fullscreen: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            #[cfg(target_os = "windows")]
            saved_restore: std::sync::Arc::new(std::sync::Mutex::new(None)),
        }
    }

    /// Minimizes the host window.
    pub fn minimize(&self) {
        #[cfg(target_os = "windows")]
        if self.hwnd != 0 {
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::ShowWindow(
                    self.hwnd as windows_sys::Win32::Foundation::HWND,
                    windows_sys::Win32::UI::WindowsAndMessaging::SW_MINIMIZE,
                );
            }
        }
    }

    /// Toggles maximized / restored state on the host window.
    pub fn toggle_maximize(&self) {
        #[cfg(target_os = "windows")]
        if self.hwnd != 0 {
            unsafe {
                let hwnd = self.hwnd as windows_sys::Win32::Foundation::HWND;
                let cmd = if windows_sys::Win32::UI::WindowsAndMessaging::IsZoomed(hwnd) != 0 {
                    windows_sys::Win32::UI::WindowsAndMessaging::SW_RESTORE
                } else {
                    windows_sys::Win32::UI::WindowsAndMessaging::SW_MAXIMIZE
                };
                windows_sys::Win32::UI::WindowsAndMessaging::ShowWindow(hwnd, cmd);
            }
        }
    }

    /// Returns whether the host window is currently maximized.
    pub fn is_maximized(&self) -> bool {
        #[cfg(target_os = "windows")]
        if self.hwnd != 0 {
            return unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::IsZoomed(
                    self.hwnd as windows_sys::Win32::Foundation::HWND,
                ) != 0
            };
        }
        false
    }

    /// Sends a standard close request to the host window.
    pub fn close(&self) {
        #[cfg(target_os = "windows")]
        if self.hwnd != 0 {
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                    self.hwnd as windows_sys::Win32::Foundation::HWND,
                    windows_sys::Win32::UI::WindowsAndMessaging::WM_CLOSE,
                    0,
                    0,
                );
            }
        }
    }
}

/// Attaches native glass window chrome and mouse Back/Forward interception to a Win32 `HWND`.
#[cfg(target_os = "windows")]
pub fn attach_win32_window_chrome(
    hwnd_raw: isize,
    on_nav: Box<dyn Fn(WindowNavEvent) + Send + Sync>,
) -> WindowChromeHandle {
    use std::mem::size_of;
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmExtendFrameIntoClientArea,
        DwmSetWindowAttribute,
    };
    use windows_sys::Win32::UI::Controls::MARGINS;
    use windows_sys::Win32::UI::Shell::SetWindowSubclass;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
    };

    if hwnd_raw == 0 {
        return WindowChromeHandle::default();
    }

    let hwnd = hwnd_raw as HWND;
    let state = Box::new(win32_impl::SubclassState { on_nav });
    let state_ptr = Box::into_raw(state) as usize;

    let ok = unsafe {
        SetWindowSubclass(
            hwnd,
            Some(win32_impl::glass_subclass_proc),
            win32_impl::SUBCLASS_ID,
            state_ptr,
        )
    };
    if ok == 0 {
        // Subclass failed: reclaim leaked Box and fall back to standard window chrome.
        unsafe {
            let _ = Box::from_raw(state_ptr as *mut win32_impl::SubclassState);
        }
        tracing::warn!("SetWindowSubclass failed; falling back to default system title bar");
        return WindowChromeHandle::default();
    }

    unsafe {
        // Preserve Windows 11 native rounded corners (gracefully ignored on Windows 10).
        let round_pref = DWMWCP_ROUND as u32;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            (&raw const round_pref).cast(),
            size_of::<u32>() as u32,
        );

        // Extend 1px DWM frame into client area so the native drop shadow stays intact.
        let margins = MARGINS {
            cxLeftWidth: 0,
            cxRightWidth: 0,
            cyTopHeight: 1,
            cyBottomHeight: 0,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);

        // Trigger immediate WM_NCCALCSIZE before the window becomes visible.
        SetWindowPos(
            hwnd,
            null_mut(),
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }

    WindowChromeHandle {
        hwnd: hwnd_raw,
        custom_titlebar_active: true,
        fullscreen: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        saved_restore: std::sync::Arc::new(std::sync::Mutex::new(None)),
    }
}

#[cfg(target_os = "windows")]
mod win32_impl {
    use std::mem::{size_of, zeroed};

    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT,
        HTTOP, HTTOPLEFT, HTTOPRIGHT, IsZoomed, MINMAXINFO, NCCALCSIZE_PARAMS, WM_APPCOMMAND,
        WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN, WM_NCCALCSIZE, WM_NCDESTROY, WM_NCHITTEST,
        WM_XBUTTONDOWN, WM_XBUTTONUP, XBUTTON1, XBUTTON2,
    };

    const APPCOMMAND_BROWSER_BACKWARD: u32 = 1;
    const APPCOMMAND_BROWSER_FORWARD: u32 = 2;
    const VK_F11_CODE: usize = 0x7A;
    const MIN_WINDOW_LOGICAL_W: f32 = 860.0;
    const MIN_WINDOW_LOGICAL_H: f32 = 560.0;

    use super::{
        CUSTOM_TITLE_BAR_HEIGHT, TITLE_BAR_LEFT_INTERACTIVE_WIDTH,
        TITLE_BAR_RIGHT_INTERACTIVE_WIDTH, WindowNavEvent,
    };

    pub const SUBCLASS_ID: usize = 0x4754_4348; // "GTCH"

    pub struct SubclassState {
        pub on_nav: Box<dyn Fn(WindowNavEvent) + Send + Sync>,
    }

    pub unsafe extern "system" fn glass_subclass_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        uid_subclass: usize,
        dw_ref_data: usize,
    ) -> LRESULT {
        match msg {
            WM_NCCALCSIZE if wparam != 0 => {
                // Remove the opaque standard title bar while clamping maximized windows cleanly
                // to the monitor's exact work area so content never clips off-screen.
                if unsafe { IsZoomed(hwnd) } != 0 {
                    let params = unsafe { &mut *(lparam as *mut NCCALCSIZE_PARAMS) };
                    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
                    if !monitor.is_null() {
                        let mut info: MONITORINFO = unsafe { zeroed() };
                        info.cbSize = size_of::<MONITORINFO>() as u32;
                        if unsafe { GetMonitorInfoW(monitor, &mut info) } != 0 {
                            params.rgrc[0] = info.rcWork;
                        }
                    }
                }
                return 0;
            }

            WM_KEYDOWN if wparam == VK_F11_CODE && (lparam & (1 << 30)) == 0 => {
                if dw_ref_data != 0 {
                    let state = unsafe { &*(dw_ref_data as *const SubclassState) };
                    (state.on_nav)(WindowNavEvent::ToggleFullscreen);
                    return 0;
                }
            }

            WM_ERASEBKGND => {
                // Prevent opaque white flashes during window resize.
                return 1;
            }

            WM_GETMINMAXINFO => {
                let res = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
                if lparam != 0 {
                    let dpi = unsafe { GetDpiForWindow(hwnd) };
                    let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
                    let mmi = unsafe { &mut *(lparam as *mut MINMAXINFO) };
                    mmi.ptMinTrackSize.x = (MIN_WINDOW_LOGICAL_W * scale).round() as i32;
                    mmi.ptMinTrackSize.y = (MIN_WINDOW_LOGICAL_H * scale).round() as i32;
                }
                return res;
            }

            WM_NCHITTEST => {
                let mut wr: RECT = unsafe { zeroed() };
                if unsafe { GetWindowRect(hwnd, &mut wr) } != 0 {
                    // Signed 16-bit extraction properly supports negative multi-monitor coords.
                    let x = (lparam & 0xFFFF) as i16 as i32;
                    let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                    let rel_x = x - wr.left;
                    let rel_y = y - wr.top;
                    let width = wr.right - wr.left;
                    let height = wr.bottom - wr.top;

                    let dpi = unsafe { GetDpiForWindow(hwnd) };
                    let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
                    let border = (6.0 * scale).round() as i32;
                    let title_h = (CUSTOM_TITLE_BAR_HEIGHT * scale).round() as i32;
                    let left_zone = (TITLE_BAR_LEFT_INTERACTIVE_WIDTH * scale).round() as i32;
                    let right_zone = (TITLE_BAR_RIGHT_INTERACTIVE_WIDTH * scale).round() as i32;

                    let maximized = unsafe { IsZoomed(hwnd) } != 0;
                    if !maximized {
                        let on_left = rel_x < border;
                        let on_right = rel_x >= width - border;
                        let on_top = rel_y < border;
                        let on_bottom = rel_y >= height - border;

                        if on_top && on_left {
                            return HTTOPLEFT as LRESULT;
                        }
                        if on_top && on_right {
                            return HTTOPRIGHT as LRESULT;
                        }
                        if on_bottom && on_left {
                            return HTBOTTOMLEFT as LRESULT;
                        }
                        if on_bottom && on_right {
                            return HTBOTTOMRIGHT as LRESULT;
                        }
                        if on_top {
                            return HTTOP as LRESULT;
                        }
                        if on_bottom {
                            return HTBOTTOM as LRESULT;
                        }
                        if on_left {
                            return HTLEFT as LRESULT;
                        }
                        if on_right {
                            return HTRIGHT as LRESULT;
                        }
                    }

                    // Draggable Glass title bar region (excludes left Back/Forward & right window controls).
                    if rel_y >= 0 && rel_y < title_h {
                        if rel_x >= left_zone && rel_x < (width - right_zone) {
                            return HTCAPTION as LRESULT;
                        }
                        return HTCLIENT as LRESULT;
                    }
                    return HTCLIENT as LRESULT;
                }
            }

            WM_XBUTTONDOWN => {
                let button = ((wparam >> 16) & 0xFFFF) as u16;
                if dw_ref_data != 0 {
                    let state = unsafe { &*(dw_ref_data as *const SubclassState) };
                    if button == XBUTTON1 {
                        (state.on_nav)(WindowNavEvent::Back);
                        return 1;
                    } else if button == XBUTTON2 {
                        (state.on_nav)(WindowNavEvent::Forward);
                        return 1;
                    }
                }
            }

            WM_XBUTTONUP => {
                // Consume XBUTTON release so DefWindowProc does not synthesize a duplicate WM_APPCOMMAND.
                let button = ((wparam >> 16) & 0xFFFF) as u16;
                if button == XBUTTON1 || button == XBUTTON2 {
                    return 1;
                }
            }

            WM_APPCOMMAND => {
                // Handles dedicated keyboard Browser Back / Forward multimedia keys.
                let cmd = ((lparam >> 16) & 0x0FFF) as u32;
                if dw_ref_data != 0 {
                    let state = unsafe { &*(dw_ref_data as *const SubclassState) };
                    if cmd == APPCOMMAND_BROWSER_BACKWARD {
                        (state.on_nav)(WindowNavEvent::Back);
                        return 1;
                    } else if cmd == APPCOMMAND_BROWSER_FORWARD {
                        (state.on_nav)(WindowNavEvent::Forward);
                        return 1;
                    }
                }
            }

            WM_NCDESTROY => {
                let res = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
                unsafe {
                    RemoveWindowSubclass(hwnd, Some(glass_subclass_proc), uid_subclass);
                }
                if dw_ref_data != 0 {
                    unsafe {
                        let _ = Box::from_raw(dw_ref_data as *mut SubclassState);
                    }
                }
                return res;
            }

            _ => {}
        }

        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }
}
