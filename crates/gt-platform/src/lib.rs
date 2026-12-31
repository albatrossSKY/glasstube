pub mod deeplink;
pub mod media_controls;
pub mod single_instance;
pub mod tray;
pub mod window_chrome;

pub use deeplink::{parse_deep_link, register_url_scheme};
pub use media_controls::{OsMediaController, OsMediaEvent};
pub use single_instance::{InstanceAcquisition, SingleInstanceGuard, acquire_or_forward};
pub use tray::{SystemTrayHandle, TrayAction, glasstube_icon_rgba};
#[cfg(target_os = "windows")]
pub use window_chrome::attach_win32_window_chrome;
pub use window_chrome::{
    CUSTOM_TITLE_BAR_HEIGHT, TITLE_BAR_LEFT_INTERACTIVE_WIDTH, TITLE_BAR_RIGHT_INTERACTIVE_WIDTH,
    WindowChromeHandle, WindowNavEvent,
};
