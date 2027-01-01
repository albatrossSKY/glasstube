pub mod deeplink;
pub mod media_controls;
pub mod single_instance;
pub mod tray;
pub mod window_chrome;

use std::path::Path;
use std::process::Command;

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

/// Opens a directory in the host OS file manager (Explorer, Finder, or xdg-open).
pub fn open_folder_in_file_manager(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(target_os = "windows")]
    {
        Command::new("explorer.exe").arg(dir).spawn()?;
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg(dir).spawn()?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open").arg(dir).spawn()?;
    }
    Ok(())
}

/// Reveals and selects a local file in the host OS file manager (or opens its parent folder if missing).
pub fn reveal_file_in_file_manager(path: &Path) -> std::io::Result<()> {
    if path.is_dir() {
        return open_folder_in_file_manager(path);
    }
    if !path.exists() {
        if let Some(parent) = path.parent()
            && parent.exists()
        {
            return open_folder_in_file_manager(parent);
        }
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("file does not exist: {}", path.display()),
        ));
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let sanitized = path.to_string_lossy().replace('"', "");
        Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{sanitized}\""))
            .spawn()?;
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg("-R").arg(path).spawn()?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let target = path.parent().unwrap_or(path);
        Command::new("xdg-open").arg(target).spawn()?;
    }
    Ok(())
}
