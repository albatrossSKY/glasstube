use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use directories::ProjectDirs;
use gt_core::{
    AccentPreset, AudioQuality, GlassThemePreset, GpuQualityMode, IntegrationConfig, Language,
    ListDensity, SavedVisualizerPreset, ThemeMode,
};
use rand::Rng;
use serde::{Deserialize, Serialize};

/// Generates a cryptographically random 6-digit numeric pairing PIN for the Phone LAN Web Remote.
pub fn generate_remote_pin() -> String {
    let mut rng = rand::rngs::OsRng;
    let code: u32 = rng.gen_range(0..1_000_000);
    format!("{code:06}")
}

/// Cross-platform directories for GlassTube configuration, database, and caches.
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
}

impl AppPaths {
    /// Resolves OS-native paths (`AppData` on Windows, XDG on Linux, `Application Support` on macOS).
    pub fn resolve() -> Result<Self> {
        let dirs = ProjectDirs::from("io", "glasstube", "GlassTube")
            .context("unable to determine platform application directories")?;
        let paths = Self {
            config_dir: dirs.config_dir().to_path_buf(),
            data_dir: dirs.data_local_dir().to_path_buf(),
            cache_dir: dirs.cache_dir().to_path_buf(),
        };
        paths.ensure_dirs()?;
        Ok(paths)
    }

    /// Creates a custom isolated root (useful for tests or portable mode).
    pub fn from_root(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref();
        let paths = Self {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            cache_dir: root.join("cache"),
        };
        paths.ensure_dirs()?;
        Ok(paths)
    }

    pub fn ensure_dirs(&self) -> Result<()> {
        fs::create_dir_all(&self.config_dir)
            .with_context(|| format!("failed creating {}", self.config_dir.display()))?;
        fs::create_dir_all(&self.data_dir)
            .with_context(|| format!("failed creating {}", self.data_dir.display()))?;
        fs::create_dir_all(&self.cache_dir)
            .with_context(|| format!("failed creating {}", self.cache_dir.display()))?;
        Ok(())
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.toml")
    }

    pub fn database_file(&self) -> PathBuf {
        self.data_dir.join("glasstube.db")
    }

    pub fn artwork_cache_dir(&self) -> PathBuf {
        self.cache_dir.join("artwork")
    }

    pub fn offline_cache_dir(&self) -> PathBuf {
        self.cache_dir.join("offline")
    }

    /// Best-effort default OS Music directory for one-click local Hi-Res scanning.
    pub fn default_music_dir() -> Option<PathBuf> {
        directories::UserDirs::new().and_then(|u| u.audio_dir().map(Path::to_path_buf))
    }
}

/// User-configurable GlassTube settings persisted as TOML.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub theme_mode: ThemeMode,
    /// One-click Glass Studio visual theme preset.
    pub glass_theme: GlassThemePreset,
    pub accent: AccentPreset,
    /// UI scale factor clamped between `0.80` (80%) and `2.25` (225%).
    pub ui_scale: f32,
    /// Liquid-glass tint strength (`0.0` crystal clear to `1.0` dense frosted).
    pub glass_tint: f32,
    /// Ambient backdrop orb & gradient intensity (`0.0` calm to `1.5` vivid).
    pub backdrop_intensity: f32,
    /// Specular glass rim highlight & inner glow strength (`0.0` matte to `1.8` luminous).
    pub rim_glow: f32,
    pub reduce_transparency: bool,
    pub reduce_motion: bool,
    /// Dynamically tint liquid glass using the active album/track artwork palette.
    pub dynamic_artwork_colors: bool,
    pub audio_quality: AudioQuality,
    pub bit_perfect: bool,
    pub sponsorblock_enabled: bool,
    pub volume: f32,
    /// Watched local Hi-Res / FLAC audio folders.
    pub local_folders: Vec<String>,
    /// Automatically stream matching local lossless FLAC/ALAC files when playing YTM tracks.
    pub hybrid_flac_matching: bool,
    /// Disk quota (MB) for predictive & offline cached streams.
    pub offline_cache_quota_mb: u64,
    /// Pre-cache the next 2 queue tracks for zero-latency skips.
    pub predictive_precache: bool,
    /// Discord Rich Presence and Last.fm / ListenBrainz / Maloja scrobbling settings.
    pub integrations: IntegrationConfig,
    /// Display language for UI navigation, controls, and accessibility labels.
    pub language: Language,
    /// Spacing & typography density for track grids and lists (Comfortable / Compact).
    pub list_density: ListDensity,
    /// Adaptive GPU rendering profile (Auto / Full Liquid Glass / Balanced / Eco).
    pub gpu_quality: GpuQualityMode,
    /// Opt-in startup update check (disabled by default for privacy).
    pub check_updates_on_startup: bool,
    /// Last active Visualizer Studio preset ID.
    pub last_visualizer_preset: String,
    /// User-saved custom Visualizer Studio presets.
    pub saved_visualizer_presets: Vec<SavedVisualizerPreset>,
    /// Automatically load & save per-device Sound Lab / AutoEq profiles when switching audio outputs.
    pub auto_switch_device_eq: bool,
    /// Hide GlassTube to the native System Tray when closing the main window instead of quitting.
    pub close_to_tray: bool,
    /// Enable the local LAN Phone Web Remote (`/`) and OBS/Twitch Streamer Overlay (`/overlay`).
    pub remote_enabled: bool,
    /// TCP port for the LAN Phone Web Remote & OBS Streamer Overlay server (default `17990`).
    pub remote_port: u16,
    /// Required 4–12 character pairing PIN for Phone Remote WebSocket/command control.
    /// Automatically generated as a 6-digit random PIN when unset or too short.
    pub remote_pin: String,
    pub last_auth_user: String,
    pub last_page_id: Option<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            theme_mode: ThemeMode::Dark,
            glass_theme: GlassThemePreset::FrostedObsidian,
            accent: AccentPreset::TubeCrimson,
            ui_scale: 1.0,
            glass_tint: 0.30,
            backdrop_intensity: 1.0,
            rim_glow: 1.0,
            reduce_transparency: false,
            reduce_motion: false,
            dynamic_artwork_colors: true,
            audio_quality: AudioQuality::High,
            bit_perfect: false,
            sponsorblock_enabled: true,
            volume: 0.85,
            local_folders: Vec::new(),
            hybrid_flac_matching: true,
            offline_cache_quota_mb: 2048,
            predictive_precache: true,
            integrations: IntegrationConfig::default(),
            language: Language::En,
            list_density: ListDensity::Comfortable,
            gpu_quality: GpuQualityMode::Auto,
            check_updates_on_startup: false,
            last_visualizer_preset: "feedback_dream".to_string(),
            saved_visualizer_presets: Vec::new(),
            auto_switch_device_eq: true,
            close_to_tray: false,
            remote_enabled: false,
            remote_port: 17990,
            remote_pin: generate_remote_pin(),
            last_auth_user: "0".to_string(),
            last_page_id: None,
        }
    }
}

impl AppConfig {
    pub const MIN_SCALE: f32 = 0.80;
    pub const MAX_SCALE: f32 = 2.25;

    /// Clamps numeric settings to safe operating ranges.
    pub fn sanitize(&mut self) {
        if !self.ui_scale.is_finite() {
            self.ui_scale = 1.0;
        }
        self.ui_scale = self.ui_scale.clamp(Self::MIN_SCALE, Self::MAX_SCALE);

        if !self.glass_tint.is_finite() {
            self.glass_tint = 0.30;
        }
        self.glass_tint = self.glass_tint.clamp(0.0, 1.0);

        if !self.backdrop_intensity.is_finite() {
            self.backdrop_intensity = 1.0;
        }
        self.backdrop_intensity = self.backdrop_intensity.clamp(0.0, 1.5);

        if !self.rim_glow.is_finite() {
            self.rim_glow = 1.0;
        }
        self.rim_glow = self.rim_glow.clamp(0.0, 1.8);

        if !self.volume.is_finite() {
            self.volume = 0.85;
        }
        self.volume = self.volume.clamp(0.0, 1.0);

        if self.remote_port < 1024 {
            self.remote_port = 17990;
        }
        self.remote_pin = self.remote_pin.trim().chars().take(12).collect();
        if self.remote_pin.len() < 4 {
            self.remote_pin = generate_remote_pin();
        }

        if self.last_auth_user.trim().is_empty() {
            self.last_auth_user = "0".to_string();
        }
    }

    /// Loads config from disk, returning defaults if the file doesn't exist yet.
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed reading config file {}", path.display()))?;
        let mut cfg: Self = toml::from_str(&raw)
            .with_context(|| format!("failed parsing config TOML at {}", path.display()))?;
        cfg.sanitize();
        Ok(cfg)
    }

    /// Saves config atomically by writing a sibling temp file and renaming into place.
    pub fn save(&self, path: &Path) -> Result<()> {
        let mut clean = self.clone();
        clean.sanitize();

        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed creating parent dir {}", parent.display()))?;
        }
        let body = toml::to_string_pretty(&clean).context("failed serializing config TOML")?;
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, body)
            .with_context(|| format!("failed writing temp config {}", tmp.display()))?;
        if let Err(rename_err) = fs::rename(&tmp, path) {
            // On Windows, `rename` fails if destination already exists on older filesystems; fall back safely.
            let _ = fs::remove_file(path);
            fs::rename(&tmp, path).with_context(|| {
                format!(
                    "failed moving {} into {} (initial error: {rename_err})",
                    tmp.display(),
                    path.display()
                )
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip_and_sanitization() {
        let dir =
            std::env::temp_dir().join(format!("glasstube-config-test-{}", std::process::id()));
        let paths = AppPaths::from_root(&dir).expect("temp paths");

        let cfg = AppConfig {
            theme_mode: ThemeMode::Light,
            glass_theme: GlassThemePreset::SynthwaveNeon,
            accent: AccentPreset::VacuumAmber,
            ui_scale: 9.0, // out of bounds -> clamped
            glass_tint: -2.0,
            backdrop_intensity: 5.0,
            rim_glow: -1.0,
            volume: 1.5,
            reduce_motion: true,
            ..Default::default()
        };
        cfg.save(&paths.config_file()).expect("save config");

        let loaded = AppConfig::load(&paths.config_file()).expect("load config");
        assert_eq!(loaded.theme_mode, ThemeMode::Light);
        assert_eq!(loaded.glass_theme, GlassThemePreset::SynthwaveNeon);
        assert_eq!(loaded.accent, AccentPreset::VacuumAmber);
        assert_eq!(loaded.ui_scale, AppConfig::MAX_SCALE);
        assert_eq!(loaded.glass_tint, 0.0);
        assert_eq!(loaded.backdrop_intensity, 1.5);
        assert_eq!(loaded.rim_glow, 0.0);
        assert_eq!(loaded.volume, 1.0);
        assert!(loaded.reduce_motion);
        assert_eq!(loaded.remote_pin.len(), 6);
        assert!(loaded.remote_pin.chars().all(|c| c.is_ascii_digit()));

        // Blank or too-short remote PIN must always be replaced with a fresh 6-digit PIN.
        let mut blank_pin = loaded.clone();
        blank_pin.remote_pin = "   ".to_string();
        blank_pin.sanitize();
        assert_eq!(blank_pin.remote_pin.len(), 6);
        assert!(blank_pin.remote_pin.chars().all(|c| c.is_ascii_digit()));

        let _ = fs::remove_dir_all(&dir);
    }
}
