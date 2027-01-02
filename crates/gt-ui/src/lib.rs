mod artwork;
mod backdrop;
mod command_palette;
mod context_menu;
mod detail;
mod discovery_engine;
mod discovery_views;
mod immersive;
mod library_views;
mod local_views;
mod media;
mod onboarding;
mod player_bar;
mod playlist_intelligence;
mod queue_drawer;
mod recap;
mod settings_view;
mod shell;
mod sound_lab;
mod visualizer_studio;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use gt_config::AppConfig;
use gt_core::{
    AccentPreset, ActiveAlarmState, AppCommand, AppEvent, AudioTelemetry, AuthStatus, CastState,
    DetailPage, DiscoveryHubData, DislikeStats, DynamicPalette, FeedPage, GenreExplorationResult,
    GlassThemePreset, GpuQualityMode, ImportPreviewState, IntegrationStatus, JamRoomState,
    LibraryTab, LikeRating, LocalTrack, LyricsDocument, MediaItem, MediaMode, NavSection,
    OfflineCacheEntry, OfflineCacheStats, PlaybackHealthReport, PlaybackSnapshot, PlaybackStatus,
    PlaylistIntelligenceConfig, PlaylistIntelligencePreview, PlaylistPrivacy, QueueState,
    RecapPeriod, RecapReport, RemoteServerStatus, SearchFilter, SearchPage, Shelf, SmartPlaylist,
    SoundLabState, SponsorSegment, ThemeMode, TrackAnalysis, TrackChapter, TrackComment,
    UpdateInfo, VideoVariant, VisualizerMode, WakeAlarm,
};
use gt_platform::{
    CUSTOM_TITLE_BAR_HEIGHT, SystemTrayHandle, TrayAction, WindowChromeHandle, WindowNavEvent,
};
use parking_lot::Mutex;
use rust_glass::Waker;
use rust_glass::prelude::*;

use crate::artwork::ArtworkRegistry;
use crate::backdrop::{apply_glass_studio_materials, paint_backdrop, rgb};
use crate::context_menu::ContextMenuState;
use crate::detail::PlaylistSort;
pub use crate::discovery_engine::DiscoveryTab;
use crate::immersive::ImmersiveTab;
pub use crate::local_views::LibrarySection;
use crate::sound_lab::EqSubTab;
use crate::visualizer_studio::VisualizerStudioState;

/// Shared slot allowing background Tokio tasks to wake the `rust-glass` UI loop on events.
pub type SharedWaker = Arc<Mutex<Option<Waker>>>;

const MAX_NAV_HISTORY: usize = 32;

#[derive(Debug, Clone)]
struct NavSnapshot {
    nav: NavSection,
    detail_stack: Vec<DetailPage>,
}

/// Root immediate-mode UI state for GlassTube.
pub struct GlassTubeApp {
    pub config: AppConfig,
    config_path: Option<PathBuf>,
    config_dirty: bool,

    pub auth_status: AuthStatus,
    pub active_nav: NavSection,

    // Milestone 3: Live Playback, Queue & Audio Device state
    pub playback: PlaybackSnapshot,
    pub queue: QueueState,
    pub seek_scrub_frac: Option<f32>,
    pub show_queue: bool,
    pub show_signal_popover: bool,
    pub output_devices: Vec<String>,
    pub selected_output_device: Option<String>,

    // Milestone 4: Immersive Lyrics, Music Video, SponsorBlock, Chapters, Comments & Visualizers
    pub show_immersive: bool,
    pub immersive_tab: ImmersiveTab,
    pub lyrics: Option<LyricsDocument>,
    pub lyrics_auto_scroll: bool,
    pub last_scrolled_lyric_idx: Option<usize>,
    pub lyrics_active_line_y: Option<f32>,
    pub show_romanization: bool,
    pub editing_lyrics: bool,
    pub lyrics_edit_buf: String,
    pub sponsor_segments: Vec<SponsorSegment>,
    pub chapters: Vec<TrackChapter>,
    pub comments: Vec<TrackComment>,
    pub comments_loading: bool,
    pub dislike_stats: Option<DislikeStats>,
    pub media_mode: MediaMode,
    pub video_variants: Vec<VideoVariant>,
    pub selected_video_height: Option<u32>,
    pub ffmpeg_available: bool,
    pub video_frame_id: Option<ImageId>,
    pub audio_telemetry: AudioTelemetry,
    pub visualizer_mode: VisualizerMode,
    pub viz_smoothed: [f32; 32],
    pub viz_peaks: [f32; 32],
    pub viz_phase: f32,

    // Milestone 5: Sound Lab DSP, AutoEq, APO Import, AutoMix & Per-Track Overrides
    pub sound_lab: SoundLabState,
    pub eq_sub_tab: EqSubTab,
    pub autoeq_search_query: String,
    pub apo_import_buf: String,
    pub track_analysis: Option<TrackAnalysis>,
    pub override_trim_start_secs: f32,
    pub override_trim_end_secs: f32,
    pub override_volume_db: f32,

    // Onboarding state
    pub show_cookie_paste: bool,
    pub cookie_paste_buf: String,

    // Milestone 2: Discovery, Search, Library, Detail & Dynamic Artwork state
    pub artwork: ArtworkRegistry,
    pub active_palette: Option<DynamicPalette>,
    pub active_track: Option<MediaItem>,

    pub home_feed: FeedPage,
    pub home_chip_params: Option<String>,
    pub home_loading: bool,

    pub explore_feed: FeedPage,
    pub explore_loading: bool,

    pub search_query: String,
    pub last_suggestion_query: String,
    pub search_filter: SearchFilter,
    pub search_results: SearchPage,
    pub search_suggestions: Vec<String>,
    pub recent_searches: Vec<String>,
    pub search_loading: bool,

    pub library_tab: LibraryTab,
    pub library_section: LibrarySection,
    pub library_feeds: HashMap<LibraryTab, FeedPage>,
    pub library_loading: bool,
    pub show_new_playlist: bool,
    pub new_playlist_title: String,
    pub new_playlist_desc: String,
    pub new_playlist_privacy: PlaylistPrivacy,

    // Milestone 6: Local Hi-Res Library, Offline Cache & Smart Playlists
    pub local_tracks: Vec<LocalTrack>,
    pub local_scanning: bool,
    pub local_filter_query: String,
    pub new_folder_buf: String,
    pub offline_entries: Vec<OfflineCacheEntry>,
    pub offline_stats: OfflineCacheStats,
    pub smart_playlists: Vec<SmartPlaylist>,
    pub show_new_smart_playlist: bool,
    pub smart_pl_name: String,
    pub smart_pl_artist: String,
    pub smart_pl_lossless_only: bool,
    pub smart_pl_recent_30d: bool,

    // Milestone 7: Command Palette, Always-On Local Recap, Integrations & Jam Rooms
    pub show_command_palette: bool,
    pub palette_query: String,
    pub palette_selected: usize,
    pub recap_period: RecapPeriod,
    pub recap_report: RecapReport,
    pub integration_status: IntegrationStatus,
    pub jam_state: JamRoomState,
    pub jam_display_name: String,
    pub jam_room_code: String,
    pub jam_server_url: String,

    // Milestone 8: Opt-in Updates & Diagnostics
    pub update_info: Option<UpdateInfo>,

    // Milestone 9: Right-Click Context Menus & Drag-and-Drop Queue Reordering
    pub context_menu: Option<ContextMenuState>,
    pub queue_drag_from: Option<usize>,
    pub queue_drag_hover: Option<usize>,
    pub frame_counter: u64,

    // Milestone 10: Full-Screen Generative Graphic Visualizer Studio (`gt-visualizer`)
    pub visualizer_studio: VisualizerStudioState,

    // Milestone 12: Playlist Importer (Spotify / Apple Music / Text) & Artist Release Radar
    pub show_playlist_importer: bool,
    pub import_input_buf: String,
    pub import_loading: bool,
    pub import_status: String,
    pub import_preview: Option<ImportPreviewState>,
    pub import_privacy: PlaylistPrivacy,
    pub release_radar_shelf: Option<Shelf>,
    pub release_radar_loading: bool,

    // Milestone 13: System Tray, Floating Mini-Player & Desktop Floating Lyrics
    pub mini_player_open: bool,
    pub desktop_lyrics_open: bool,
    pub lyrics_click_through: bool,
    tray: Option<SystemTrayHandle>,
    tray_rx: Option<Receiver<TrayAction>>,
    last_tray_tooltip: String,
    allow_close: bool,

    // Milestone 14: Phone LAN Web Remote (QR Code) & OBS Streamer Overlay
    pub remote_status: RemoteServerStatus,
    pub remote_port_buf: String,

    // Milestone 17 & 26: Playback Health Check & System Diagnostic Dashboard
    pub playback_health: Option<PlaybackHealthReport>,
    pub playback_health_loading: bool,
    pub system_diagnostics: Option<gt_core::SystemDiagnosticsSnapshot>,
    pub diagnostics_loading: bool,
    pub last_playback_error: Option<String>,
    pub playback_error_dismissed: bool,

    // Milestone 18: Wake-Up Alarm (partner to Sleep Timer)
    pub alarms: Vec<WakeAlarm>,
    pub active_alarm: Option<ActiveAlarmState>,
    pub alarm_draft: WakeAlarm,
    pub show_alarm_editor: bool,

    // Milestone 19: Cast to Speakers & TVs (Chromecast, DLNA, AirPlay)
    pub cast_state: CastState,
    pub show_cast_popover: bool,

    // Milestone 20: Advanced Playlist Intelligence
    pub pi_config: PlaylistIntelligenceConfig,
    pub pi_preview: Option<PlaylistIntelligencePreview>,
    pub pi_loading: bool,

    // Milestone 21: Local-First Music Discovery Engine
    pub discovery_tab: DiscoveryTab,
    pub discovery_hub: DiscoveryHubData,
    pub discovery_loading: bool,
    pub active_discovery_genre: String,
    pub genre_exploration: Option<GenreExplorationResult>,
    pub genre_loading: bool,

    detail_stack: Vec<DetailPage>,
    nav_back: Vec<NavSnapshot>,
    nav_forward: Vec<NavSnapshot>,
    pub detail_loading: bool,
    pub detail_filter_query: String,
    pub detail_sort: PlaylistSort,

    loaded_pages: HashSet<String>,

    pub window_chrome: WindowChromeHandle,
    #[allow(dead_code)]
    nav_tx: Sender<WindowNavEvent>,
    nav_rx: Receiver<WindowNavEvent>,

    pub(crate) cmd_tx: Sender<AppCommand>,
    event_rx: Receiver<AppEvent>,
    shared_waker: SharedWaker,
}

impl GlassTubeApp {
    pub fn new(
        config: AppConfig,
        config_path: Option<PathBuf>,
        initial_auth: AuthStatus,
        cmd_tx: Sender<AppCommand>,
        event_rx: Receiver<AppEvent>,
        shared_waker: SharedWaker,
    ) -> Self {
        let initial_bp = config.bit_perfect;
        let remote_port_buf = config.remote_port.to_string();
        let (nav_tx, nav_rx) = mpsc::channel();
        Self {
            config,
            config_path,
            config_dirty: false,
            auth_status: initial_auth,
            active_nav: NavSection::Home,
            playback: PlaybackSnapshot::default(),
            queue: QueueState {
                autoplay: true,
                ..Default::default()
            },
            seek_scrub_frac: None,
            show_queue: false,
            show_signal_popover: false,
            output_devices: Vec::new(),
            selected_output_device: None,
            show_immersive: false,
            immersive_tab: ImmersiveTab::Lyrics,
            lyrics: None,
            lyrics_auto_scroll: true,
            last_scrolled_lyric_idx: None,
            lyrics_active_line_y: None,
            show_romanization: true,
            editing_lyrics: false,
            lyrics_edit_buf: String::new(),
            sponsor_segments: Vec::new(),
            chapters: Vec::new(),
            comments: Vec::new(),
            comments_loading: false,
            dislike_stats: None,
            media_mode: MediaMode::Audio,
            video_variants: Vec::new(),
            selected_video_height: Some(720),
            ffmpeg_available: true,
            video_frame_id: None,
            audio_telemetry: AudioTelemetry::default(),
            visualizer_mode: VisualizerMode::SpectrumBars,
            viz_smoothed: [0.0; 32],
            viz_peaks: [0.0; 32],
            viz_phase: 0.0,
            sound_lab: SoundLabState {
                bit_perfect: initial_bp,
                ..Default::default()
            },
            eq_sub_tab: EqSubTab::Graphic10,
            autoeq_search_query: String::new(),
            apo_import_buf: String::new(),
            track_analysis: None,
            override_trim_start_secs: 0.0,
            override_trim_end_secs: 0.0,
            override_volume_db: 0.0,
            show_cookie_paste: false,
            cookie_paste_buf: String::new(),
            artwork: ArtworkRegistry::default(),
            active_palette: None,
            active_track: None,
            home_feed: FeedPage::default(),
            home_chip_params: None,
            home_loading: false,
            explore_feed: FeedPage::default(),
            explore_loading: false,
            search_query: String::new(),
            last_suggestion_query: String::new(),
            search_filter: SearchFilter::All,
            search_results: SearchPage::default(),
            search_suggestions: Vec::new(),
            recent_searches: Vec::new(),
            search_loading: false,
            library_tab: LibraryTab::Playlists,
            library_section: LibrarySection::CloudPlaylists,
            library_feeds: HashMap::new(),
            library_loading: false,
            show_new_playlist: false,
            new_playlist_title: String::new(),
            new_playlist_desc: String::new(),
            new_playlist_privacy: PlaylistPrivacy::Private,
            local_tracks: Vec::new(),
            local_scanning: false,
            local_filter_query: String::new(),
            new_folder_buf: String::new(),
            offline_entries: Vec::new(),
            offline_stats: OfflineCacheStats::default(),
            smart_playlists: Vec::new(),
            show_new_smart_playlist: false,
            smart_pl_name: String::new(),
            smart_pl_artist: String::new(),
            smart_pl_lossless_only: true,
            smart_pl_recent_30d: false,
            show_command_palette: false,
            palette_query: String::new(),
            palette_selected: 0,
            recap_period: RecapPeriod::Last30Days,
            recap_report: RecapReport::default(),
            integration_status: IntegrationStatus::default(),
            jam_state: JamRoomState::default(),
            jam_display_name: "GlassTube Listener".to_string(),
            jam_room_code: "GLASS-1".to_string(),
            jam_server_url: "ws://127.0.0.1:17890".to_string(),
            update_info: None,
            context_menu: None,
            queue_drag_from: None,
            queue_drag_hover: None,
            frame_counter: 0,
            visualizer_studio: VisualizerStudioState::default(),
            show_playlist_importer: false,
            import_input_buf: String::new(),
            import_loading: false,
            import_status: String::new(),
            import_preview: None,
            import_privacy: PlaylistPrivacy::Private,
            release_radar_shelf: None,
            release_radar_loading: false,
            mini_player_open: false,
            desktop_lyrics_open: false,
            lyrics_click_through: false,
            tray: None,
            tray_rx: None,
            last_tray_tooltip: String::new(),
            allow_close: false,
            remote_status: RemoteServerStatus::default(),
            remote_port_buf,
            playback_health: None,
            playback_health_loading: false,
            system_diagnostics: None,
            diagnostics_loading: false,
            last_playback_error: None,
            playback_error_dismissed: false,
            alarms: Vec::new(),
            active_alarm: None,
            alarm_draft: WakeAlarm::default(),
            show_alarm_editor: false,
            cast_state: CastState::default(),
            show_cast_popover: false,
            pi_config: PlaylistIntelligenceConfig::default(),
            pi_preview: None,
            pi_loading: false,
            discovery_tab: DiscoveryTab::Overview,
            discovery_hub: DiscoveryHubData::default(),
            discovery_loading: false,
            active_discovery_genre: String::new(),
            genre_exploration: None,
            genre_loading: false,
            detail_stack: Vec::new(),
            nav_back: Vec::new(),
            nav_forward: Vec::new(),
            detail_loading: false,
            detail_filter_query: String::new(),
            detail_sort: PlaylistSort::Default,
            loaded_pages: HashSet::new(),
            window_chrome: WindowChromeHandle::default(),
            nav_tx,
            nav_rx,
            cmd_tx,
            event_rx,
            shared_waker,
        }
    }

    /// Builds an anonymized, privacy-safe diagnostics summary (including all 6 subsystems
    /// when a `SystemDiagnosticsSnapshot` is loaded) suitable for clipboard / bug reports.
    pub(crate) fn build_anonymized_diagnostics(&self) -> String {
        if let Some(snap) = &self.system_diagnostics {
            return gt_core::format_system_diagnostics_report(
                env!("CARGO_PKG_VERSION"),
                snap,
                self.config.audio_quality.label(),
                self.config.hybrid_flac_matching,
                self.config.sponsorblock_enabled,
                self.config.remote_enabled,
                self.last_playback_error.as_deref(),
                self.playback_health.as_ref(),
            );
        }
        let auth_summary = match &self.auth_status {
            AuthStatus::SignedIn { accounts, .. } => {
                format!("Signed In ({} account(s))", accounts.len().max(1))
            }
            AuthStatus::GuestPreview => "Guest Preview".to_string(),
            AuthStatus::SigningIn { .. } => "Signing In".to_string(),
            AuthStatus::SignedOut => "Signed Out".to_string(),
        };
        gt_core::format_anonymized_diagnostics(
            env!("CARGO_PKG_VERSION"),
            &auth_summary,
            self.config.audio_quality.label(),
            self.config.bit_perfect,
            self.config.hybrid_flac_matching,
            self.config.sponsorblock_enabled,
            self.config.remote_enabled,
            &self.playback.signal_path.codec,
            self.playback.signal_path.sample_rate_hz,
            self.playback.signal_path.bitrate_kbps,
            self.last_playback_error.as_deref(),
            self.playback_health.as_ref(),
        )
    }

    /// Top inset reserved for the seamless custom Liquid Glass title bar (when active on Windows).
    pub fn title_bar_inset(&self) -> f32 {
        if self.window_chrome.is_custom_titlebar_active() {
            CUSTOM_TITLE_BAR_HEIGHT
        } else {
            0.0
        }
    }

    pub fn is_signed_in(&self) -> bool {
        matches!(self.auth_status, AuthStatus::SignedIn { .. })
    }

    pub fn send_command(&mut self, cmd: AppCommand) {
        if let Err(err) = self.cmd_tx.send(cmd) {
            tracing::error!("failed dispatching command to runtime: {err}");
        }
    }

    pub fn push_sound_lab(&mut self) {
        self.sound_lab.sanitize();
        let state = self.sound_lab.clone();
        self.send_command(AppCommand::UpdateSoundLab(state));
    }

    pub fn set_close_to_tray(&mut self, enabled: bool) {
        if self.config.close_to_tray != enabled {
            self.config.close_to_tray = enabled;
            self.config_dirty = true;
        }
    }

    fn push_back_snapshot(&mut self) {
        if self.nav_back.len() >= MAX_NAV_HISTORY {
            self.nav_back.remove(0);
        }
        self.nav_back.push(NavSnapshot {
            nav: self.active_nav,
            detail_stack: self.detail_stack.clone(),
        });
    }

    fn push_forward_snapshot(&mut self) {
        if self.nav_forward.len() >= MAX_NAV_HISTORY {
            self.nav_forward.remove(0);
        }
        self.nav_forward.push(NavSnapshot {
            nav: self.active_nav,
            detail_stack: self.detail_stack.clone(),
        });
    }

    pub fn navigate_to(&mut self, nav: NavSection) {
        if nav != self.active_nav || !self.detail_stack.is_empty() {
            self.push_back_snapshot();
            self.nav_forward.clear();
        }
        self.show_immersive = false;
        self.clear_detail_stack();
        self.active_nav = nav;
        self.ensure_page_loaded(nav);
    }

    /// Returns `true` if clicking Back (or Mouse Back button) can navigate backward.
    pub fn can_go_back(&self) -> bool {
        self.show_command_palette
            || self.show_signal_popover
            || self.show_immersive
            || self.detail_loading
            || !self.detail_stack.is_empty()
            || !self.nav_back.is_empty()
    }

    /// Returns `true` if clicking Forward (or Mouse Forward button) can navigate forward.
    pub fn can_go_forward(&self) -> bool {
        !self.nav_forward.is_empty()
    }

    /// Browser-style Back navigation: closes overlays first, then pops detail pages,
    /// then steps backward through section navigation history.
    pub fn go_back(&mut self) -> bool {
        if self.show_command_palette {
            self.show_command_palette = false;
            return true;
        }
        if self.show_signal_popover {
            self.show_signal_popover = false;
            return true;
        }
        if self.show_immersive {
            self.show_immersive = false;
            return true;
        }
        if self.detail_loading {
            self.detail_loading = false;
            return true;
        }
        if !self.detail_stack.is_empty() {
            self.push_forward_snapshot();
            self.pop_detail();
            return true;
        }
        if let Some(prev) = self.nav_back.pop() {
            self.push_forward_snapshot();
            self.active_nav = prev.nav;
            self.detail_stack = prev.detail_stack;
            self.detail_loading = false;
            self.detail_filter_query.clear();
            self.detail_sort = PlaylistSort::Default;
            self.ensure_page_loaded(prev.nav);
            self.refresh_active_palette();
            return true;
        }
        false
    }

    /// Browser-style Forward navigation restoring pages stepped back from.
    pub fn go_forward(&mut self) -> bool {
        let Some(next) = self.nav_forward.pop() else {
            return false;
        };
        // If `next` only pushes deeper into detail_stack on the same nav section,
        // `go_back()` will naturally pop detail_stack without duplicating a back snapshot.
        let is_detail_drill_down =
            next.nav == self.active_nav && next.detail_stack.len() > self.detail_stack.len();
        if !is_detail_drill_down {
            self.push_back_snapshot();
        }
        self.show_immersive = false;
        self.active_nav = next.nav;
        self.detail_stack = next.detail_stack;
        self.detail_loading = false;
        self.detail_filter_query.clear();
        self.detail_sort = PlaylistSort::Default;
        self.ensure_page_loaded(next.nav);
        self.refresh_active_palette();
        true
    }

    pub fn ensure_page_loaded(&mut self, nav: NavSection) {
        match nav {
            NavSection::Home => {
                if self.loaded_pages.insert("home".into()) {
                    self.home_loading = true;
                    self.send_command(AppCommand::LoadHome {
                        chip_params: None,
                        continuation: None,
                    });
                }
                if self.loaded_pages.insert("release_radar".into()) {
                    self.release_radar_loading = true;
                    self.send_command(AppCommand::LoadReleaseRadar {
                        force_refresh: false,
                    });
                }
            }
            NavSection::Explore => {
                if self.loaded_pages.insert("discovery_hub".into()) {
                    self.discovery_loading = true;
                    self.send_command(AppCommand::LoadDiscoveryHub {
                        force_refresh: false,
                    });
                }
                if self.loaded_pages.insert("explore".into()) {
                    self.explore_loading = true;
                    self.send_command(AppCommand::LoadExplore { continuation: None });
                }
                if self.loaded_pages.insert("release_radar".into()) {
                    self.release_radar_loading = true;
                    self.send_command(AppCommand::LoadReleaseRadar {
                        force_refresh: false,
                    });
                }
            }
            NavSection::Search => {
                if self.loaded_pages.insert("search_recents".into()) {
                    self.send_command(AppCommand::LoadRecentSearches);
                }
            }
            NavSection::Library => {
                let key = format!("lib:{:?}", self.library_tab);
                if self.is_signed_in() && self.loaded_pages.insert(key) {
                    self.library_loading = true;
                    self.send_command(AppCommand::LoadLibrary {
                        tab: self.library_tab,
                        continuation: None,
                    });
                }
            }
            NavSection::Recap => {
                self.send_command(AppCommand::LoadRecap(self.recap_period));
            }
            NavSection::SoundLab => {
                if !self.queue.items.is_empty() {
                    self.request_playlist_intelligence_preview();
                }
            }
            NavSection::Visualizer => {}
            NavSection::Settings => {
                if self.system_diagnostics.is_none() && !self.diagnostics_loading {
                    self.diagnostics_loading = true;
                    self.send_command(AppCommand::RefreshDiagnostics);
                }
            }
        }
    }

    pub fn request_playlist_intelligence_preview(&mut self) {
        self.pi_loading = true;
        self.send_command(AppCommand::PreviewPlaylistIntelligence(
            self.pi_config.clone(),
        ));
    }

    pub fn execute_search(&mut self, query: String, filter: SearchFilter) {
        let trimmed = query.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        self.search_loading = true;
        self.search_suggestions.clear();
        self.send_command(AppCommand::Search {
            query: trimmed,
            filter,
            continuation: None,
        });
    }

    pub fn open_detail(&mut self, browse_id: String, params: Option<String>) {
        self.nav_forward.clear();
        self.show_immersive = false;
        self.detail_loading = true;
        self.detail_filter_query.clear();
        self.detail_sort = PlaylistSort::Default;
        self.send_command(AppCommand::OpenDetail {
            browse_id,
            params,
            continuation: None,
        });
    }

    pub fn has_open_detail(&self) -> bool {
        !self.detail_stack.is_empty() || self.detail_loading
    }

    pub fn active_detail(&self) -> Option<&DetailPage> {
        self.detail_stack.last()
    }

    pub fn replace_active_detail_tracks(&mut self, tracks: Vec<MediaItem>) {
        if let Some(top) = self.detail_stack.last_mut() {
            top.tracks = tracks;
        }
    }

    pub fn pop_detail(&mut self) {
        self.detail_loading = false;
        self.detail_stack.pop();
        self.detail_filter_query.clear();
        self.detail_sort = PlaylistSort::Default;
        self.refresh_active_palette();
    }

    pub fn clear_detail_stack(&mut self) {
        self.detail_loading = false;
        self.detail_stack.clear();
        self.detail_filter_query.clear();
        self.detail_sort = PlaylistSort::Default;
        self.refresh_active_palette();
    }

    /// Click handler for any catalog item: playable tracks stream live via `gt-audio` + `gt-resolver`;
    /// albums, artists, playlists, podcasts, and mood tiles open a Detail Page.
    pub fn activate_item(&mut self, item: &MediaItem) {
        if item.kind.is_playable() && item.video_id.is_some() {
            self.active_track = Some(item.clone());
            self.seek_scrub_frac = None;
            if let Some(url) = item.thumbnail_url.as_deref() {
                self.artwork.ensure_requested(&self.cmd_tx, url, true);
            }
            self.refresh_active_palette();
            self.send_command(AppCommand::PlayTrack(item.clone()));
        } else if let Some(bid) = &item.browse_id {
            self.open_detail(bid.clone(), item.browse_params.clone());
        } else if let Some(pl_id) = &item.playlist_id {
            let bid = if pl_id.starts_with("VL") {
                pl_id.clone()
            } else {
                format!("VL{pl_id}")
            };
            self.open_detail(bid, None);
        }
    }

    /// Plays an entire shelf's playable tracks in order (for shelf-header "Play All").
    pub fn play_shelf_tracks(&mut self, items: Vec<MediaItem>) {
        let playable: Vec<MediaItem> = items
            .into_iter()
            .filter(|i| i.kind.is_playable() && i.video_id.is_some())
            .collect();
        if let Some(first) = playable.first().cloned() {
            self.active_track = Some(first.clone());
            self.seek_scrub_frac = None;
            if let Some(url) = first.thumbnail_url.as_deref() {
                self.artwork.ensure_requested(&self.cmd_tx, url, true);
            }
            self.refresh_active_palette();
            self.send_command(AppCommand::PlayTrackList {
                items: playable,
                start_index: 0,
                shuffle: false,
            });
        }
    }

    /// Navigates directly to an Artist detail page when a browse ID (`UC...`) is available,
    /// or smoothly opens Search filtered to that artist name as a fallback.
    pub fn open_artist_link(&mut self, artist_browse_id: Option<String>, artist_name: &str) {
        if let Some(bid) = artist_browse_id {
            self.open_detail(bid, None);
        } else {
            let trimmed = artist_name.trim();
            if !trimmed.is_empty() {
                self.navigate_to(NavSection::Search);
                self.search_query = trimmed.to_string();
                self.search_filter = SearchFilter::Artists;
                self.execute_search(trimmed.to_string(), SearchFilter::Artists);
            }
        }
    }

    fn refresh_active_palette(&mut self) {
        let candidate_url = self
            .active_detail()
            .and_then(|d| d.header.thumbnail_url.as_deref())
            .or_else(|| {
                self.active_track
                    .as_ref()
                    .and_then(|t| t.thumbnail_url.as_deref())
            });

        self.active_palette = candidate_url.and_then(|u| self.artwork.get_palette(u));
    }

    pub fn toggle_theme(&mut self) {
        let next = match self.config.theme_mode {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
        };
        self.set_theme(next);
    }

    pub fn set_theme(&mut self, mode: ThemeMode) {
        if self.config.theme_mode != mode {
            self.config.theme_mode = mode;
            self.mark_config_dirty();
        }
    }

    pub fn set_accent(&mut self, accent: AccentPreset) {
        if self.config.accent != accent {
            self.config.accent = accent;
            self.mark_config_dirty();
        }
    }

    pub fn set_glass_theme(&mut self, preset: GlassThemePreset) {
        if self.config.glass_theme != preset {
            self.config.glass_theme = preset;
            self.config.accent = preset.recommended_accent();
            self.mark_config_dirty();
        }
    }

    /// Opens the floating Liquid Glass context menu anchored at pointer `pos` for `item`.
    pub fn open_context_menu(&mut self, item: MediaItem, anchor: Vec2, queue_id: Option<u64>) {
        self.context_menu = Some(ContextMenuState {
            item,
            anchor,
            show_playlist_picker: false,
            queue_id,
            opened_frame: self.frame_counter,
        });
    }

    /// Enters or exits Full-Screen Cinema Visualizer Mode (syncing native OS borderless fullscreen).
    pub fn set_visualizer_fullscreen(&mut self, enable: bool) {
        self.visualizer_studio.cinema_fullscreen = enable;
        if enable {
            self.show_immersive = false;
            self.show_queue = false;
            self.show_signal_popover = false;
            self.context_menu = None;
            self.visualizer_studio.hud_idle_secs = 0.0;
        }
        self.window_chrome.set_fullscreen(enable);
    }

    pub fn mark_config_dirty(&mut self) {
        self.config_dirty = true;
    }

    fn flush_config_if_dirty(&mut self) {
        if !self.config_dirty {
            return;
        }
        self.config_dirty = false;
        self.config.sanitize();
        if let Some(path) = &self.config_path
            && let Err(err) = self.config.save(path)
        {
            tracing::warn!("failed saving config to {}: {err}", path.display());
        }
    }

    fn effective_palette(&self) -> Option<DynamicPalette> {
        if self.config.dynamic_artwork_colors {
            self.active_palette
        } else {
            None
        }
    }

    fn apply_theme(&self, ctx: &mut Context) {
        ctx.theme.dark = self.config.theme_mode == ThemeMode::Dark;
        let accent_rgb = self
            .effective_palette()
            .map(|p| p.primary)
            .unwrap_or_else(|| {
                if self.config.glass_theme == GlassThemePreset::FrostedObsidian {
                    self.config.accent.primary_rgb()
                } else {
                    self.config.glass_theme.palette_rgb().0
                }
            });
        ctx.theme.accent = rgb(accent_rgb, 1.0);
        apply_glass_studio_materials(
            ctx,
            self.config.glass_theme,
            self.config.rim_glow,
            ctx.theme.dark,
        );

        match self.config.gpu_quality {
            GpuQualityMode::Auto | GpuQualityMode::FullLiquidGlass => {
                ctx.theme.glass_tint = self.config.glass_tint;
                ctx.theme.reduce_transparency = self.config.reduce_transparency;
                ctx.theme.reduce_motion = self.config.reduce_motion;
            }
            GpuQualityMode::Balanced => {
                ctx.theme.glass_tint = (self.config.glass_tint * 0.65).clamp(0.0, 1.0);
                ctx.theme.reduce_transparency = self.config.reduce_transparency;
                ctx.theme.reduce_motion = self.config.reduce_motion;
            }
            GpuQualityMode::Eco => {
                ctx.theme.glass_tint = 0.0;
                ctx.theme.reduce_transparency = true;
                ctx.theme.reduce_motion = true;
            }
        }

        let scale = self
            .config
            .ui_scale
            .clamp(AppConfig::MIN_SCALE, AppConfig::MAX_SCALE);
        ctx.theme.body_size = 14.0 * scale;
        ctx.theme.caption_size = 12.0 * scale;
        ctx.theme.title_size = 24.0 * scale;
        ctx.theme.control_height = 36.0 * scale;
        ctx.theme.spacing = 10.0 * scale;
    }

    fn update_like_everywhere(&mut self, video_id: &str, rating: LikeRating) {
        let apply = |items: &mut [MediaItem]| {
            for item in items {
                if item.video_id.as_deref() == Some(video_id) {
                    item.like_rating = rating;
                }
            }
        };

        if let Some(active) = &mut self.active_track
            && active.video_id.as_deref() == Some(video_id)
        {
            active.like_rating = rating;
        }
        for shelf in &mut self.home_feed.shelves {
            apply(&mut shelf.items);
        }
        for shelf in &mut self.explore_feed.shelves {
            apply(&mut shelf.items);
        }
        for shelf in &mut self.search_results.shelves {
            apply(&mut shelf.items);
        }
        for feed in self.library_feeds.values_mut() {
            for shelf in &mut feed.shelves {
                apply(&mut shelf.items);
            }
        }
        for detail in &mut self.detail_stack {
            apply(&mut detail.tracks);
            for shelf in &mut detail.shelves {
                apply(&mut shelf.items);
            }
        }
    }

    fn drain_events(&mut self, ctx: &mut Context) {
        while let Ok(nav_ev) = self.nav_rx.try_recv() {
            let moved = match nav_ev {
                WindowNavEvent::Back => self.go_back(),
                WindowNavEvent::Forward => self.go_forward(),
                WindowNavEvent::ToggleFullscreen => {
                    let next = !self.visualizer_studio.cinema_fullscreen;
                    self.set_visualizer_fullscreen(next);
                    true
                }
            };
            if moved {
                ctx.request_relayout();
            }
        }

        // Drain native System Tray icon clicks and context menu actions.
        let mut tray_actions = Vec::new();
        if let Some(rx) = &self.tray_rx {
            while let Ok(act) = rx.try_recv() {
                tray_actions.push(act);
            }
        }
        for act in tray_actions {
            match act {
                TrayAction::ShowWindow => {
                    ctx.show_window();
                    ctx.request_relayout();
                }
                TrayAction::TogglePlayPause => self.send_command(AppCommand::TogglePlayPause),
                TrayAction::NextTrack => self.send_command(AppCommand::NextTrack),
                TrayAction::PrevTrack => self.send_command(AppCommand::PrevTrack),
                TrayAction::ToggleMute => self.send_command(AppCommand::ToggleMute),
                TrayAction::ToggleMiniPlayer => self.send_command(AppCommand::ToggleMiniPlayer),
                TrayAction::ToggleDesktopLyrics => {
                    self.send_command(AppCommand::ToggleDesktopLyrics)
                }
                TrayAction::ToggleLyricsClickThrough => {
                    self.send_command(AppCommand::ToggleLyricsClickThrough)
                }
                TrayAction::Quit => {
                    self.allow_close = true;
                    self.send_command(AppCommand::QuitApp);
                    self.window_chrome.close();
                }
            }
        }

        while let Ok(event) = self.event_rx.try_recv() {
            match event {
                AppEvent::AuthChanged(status) => {
                    let entered_shell = matches!(
                        status,
                        AuthStatus::SignedIn { .. } | AuthStatus::GuestPreview
                    );
                    if matches!(status, AuthStatus::SignedIn { .. }) {
                        self.cookie_paste_buf.clear();
                        self.show_cookie_paste = false;
                        // Clear cached feeds so personalized Home/Library reload for the new account.
                        self.loaded_pages.clear();
                        self.library_feeds.clear();
                        self.home_feed = FeedPage::default();
                        self.clear_detail_stack();
                    } else if matches!(status, AuthStatus::SignedOut) {
                        self.loaded_pages.clear();
                        self.library_feeds.clear();
                        self.clear_detail_stack();
                    }
                    self.auth_status = status;
                    if entered_shell {
                        self.ensure_page_loaded(self.active_nav);
                    }
                    ctx.request_relayout();
                }
                AppEvent::Toast { message, is_error } => {
                    let icon = if is_error {
                        Some(Icon::Warning)
                    } else {
                        Some(Icon::Check)
                    };
                    ctx.toast(icon, message);
                }
                AppEvent::AccountRefreshed(profile) => {
                    if let AuthStatus::SignedIn { active_account, .. } = &mut self.auth_status {
                        *active_account = Some(profile);
                    }
                    ctx.request_relayout();
                }
                AppEvent::HomeLoaded {
                    page,
                    append,
                    chip_params,
                } => {
                    if append {
                        // Ignore stale auto-continuation batches if the user switched mood chips.
                        if self.home_chip_params == chip_params {
                            self.home_loading = false;
                            self.home_feed.shelves.extend(page.shelves);
                            self.home_feed.continuation = page.continuation;
                            ctx.request_relayout();
                        }
                    } else {
                        self.home_loading = false;
                        self.home_chip_params = chip_params;
                        self.home_feed = page;
                        ctx.request_relayout();
                    }
                }
                AppEvent::ExploreLoaded { page, append } => {
                    self.explore_loading = false;
                    if append {
                        self.explore_feed.shelves.extend(page.shelves);
                        self.explore_feed.continuation = page.continuation;
                    } else {
                        self.explore_feed = page;
                    }
                    ctx.request_relayout();
                }
                AppEvent::SearchLoaded { page, append } => {
                    self.search_loading = false;
                    if append {
                        self.search_results.shelves.extend(page.shelves);
                        self.search_results.continuation = page.continuation;
                    } else {
                        self.search_results = page;
                    }
                    ctx.request_relayout();
                }
                AppEvent::SearchSuggestionsLoaded { query, suggestions } => {
                    if query == self.search_query.trim() {
                        self.search_suggestions = suggestions;
                        ctx.request_relayout();
                    }
                }
                AppEvent::RecentSearchesLoaded(recents) => {
                    self.recent_searches = recents;
                    ctx.request_relayout();
                }
                AppEvent::LibraryLoaded { tab, page, append } => {
                    self.library_loading = false;
                    if append {
                        let entry = self.library_feeds.entry(tab).or_default();
                        entry.shelves.extend(page.shelves);
                        entry.continuation = page.continuation;
                    } else {
                        self.library_feeds.insert(tab, page);
                    }
                    ctx.request_relayout();
                }
                AppEvent::DetailLoaded { page, append } => {
                    self.detail_loading = false;
                    if append
                        && let Some(top) = self.detail_stack.last_mut()
                        && top.browse_id == page.browse_id
                    {
                        top.tracks.extend(page.tracks);
                        top.shelves.extend(page.shelves);
                        top.continuation = page.continuation;
                    } else if let Some(top) = self.detail_stack.last_mut()
                        && top.browse_id == page.browse_id
                    {
                        *top = page;
                    } else {
                        self.detail_stack.push(page);
                    }
                    self.refresh_active_palette();
                    ctx.request_relayout();
                }
                AppEvent::ArtworkLoaded(payload) => {
                    let url = payload.url.clone();
                    let palette = self.artwork.insert(ctx, payload);
                    let matches_detail = self
                        .active_detail()
                        .and_then(|d| d.header.thumbnail_url.as_deref())
                        == Some(url.as_str());
                    let matches_track = self
                        .active_track
                        .as_ref()
                        .and_then(|t| t.thumbnail_url.as_deref())
                        == Some(url.as_str());
                    if matches_detail || matches_track {
                        self.active_palette = Some(palette);
                    }
                    ctx.request_repaint();
                }
                AppEvent::ArtworkFailed { url, high_res } => {
                    self.artwork.mark_failed(&url, high_res);
                }
                AppEvent::TrackRated { video_id, rating } => {
                    self.update_like_everywhere(&video_id, rating);
                    ctx.request_relayout();
                }
                AppEvent::SubscriptionUpdated {
                    channel_id,
                    subscribed,
                } => {
                    for detail in &mut self.detail_stack {
                        if detail.header.channel_id.as_deref() == Some(channel_id.as_str()) {
                            detail.header.is_subscribed = Some(subscribed);
                        }
                    }
                    ctx.request_relayout();
                }
                AppEvent::PlaylistCreated { title, .. } => {
                    ctx.toast(Some(Icon::Check), format!("Created playlist \"{title}\""));
                    self.library_loading = true;
                    self.send_command(AppCommand::LoadLibrary {
                        tab: LibraryTab::Playlists,
                        continuation: None,
                    });
                }
                AppEvent::PlaylistMutated { playlist_id } => {
                    // Refresh open playlist detail if it matches.
                    let open_bid = self.active_detail().map(|d| d.browse_id.clone());
                    if let Some(bid) = open_bid
                        && (bid == playlist_id || bid == format!("VL{playlist_id}"))
                    {
                        self.detail_loading = true;
                        self.send_command(AppCommand::OpenDetail {
                            browse_id: bid,
                            params: None,
                            continuation: None,
                        });
                    }
                }
                AppEvent::FeedError { context, message } => {
                    self.home_loading = false;
                    self.explore_loading = false;
                    self.search_loading = false;
                    self.library_loading = false;
                    self.detail_loading = false;
                    ctx.toast(Some(Icon::Warning), format!("{context}: {message}"));
                }
                AppEvent::PlaybackUpdated(snapshot) => {
                    if let Some(ref msg) = snapshot.last_error {
                        if self.last_playback_error.as_deref() != Some(msg.as_str()) {
                            self.last_playback_error = Some(msg.clone());
                            self.playback_error_dismissed = false;
                        }
                    } else if snapshot.status == PlaybackStatus::Playing {
                        self.playback_error_dismissed = true;
                    }
                    self.playback = snapshot;
                    ctx.request_repaint();
                }
                AppEvent::QueueUpdated(queue) => {
                    if let Some(cur) = queue.current_item() {
                        let changed = self
                            .active_track
                            .as_ref()
                            .and_then(|t| t.video_id.as_deref())
                            != cur.item.video_id.as_deref();
                        self.active_track = Some(cur.item.clone());
                        if changed {
                            self.lyrics = None;
                            self.last_scrolled_lyric_idx = None;
                            self.lyrics_active_line_y = None;
                            self.lyrics_auto_scroll = true;
                            self.track_analysis = None;
                            self.override_trim_start_secs = 0.0;
                            self.override_trim_end_secs = 0.0;
                            self.override_volume_db = 0.0;
                            self.sponsor_segments.clear();
                            self.chapters.clear();
                            self.comments.clear();
                            self.dislike_stats = None;
                            self.video_variants.clear();
                            self.editing_lyrics = false;
                            if let Some(old_id) = self.video_frame_id.take() {
                                ctx.remove_image(old_id);
                            }
                            if let Some(url) = cur.item.thumbnail_url.as_deref() {
                                self.artwork.ensure_requested(&self.cmd_tx, url, true);
                            }
                            self.refresh_active_palette();
                        }
                    }
                    let queue_changed = self.queue.items.len() != queue.items.len()
                        || self.queue.current_index != queue.current_index;
                    self.queue = queue;
                    if queue_changed {
                        self.pi_preview = None;
                        if self.active_nav == NavSection::SoundLab && !self.queue.items.is_empty() {
                            self.request_playlist_intelligence_preview();
                        }
                    }
                    ctx.request_relayout();
                }
                AppEvent::OutputDevicesLoaded { devices, active } => {
                    self.output_devices = devices;
                    self.selected_output_device = active;
                    ctx.request_relayout();
                }
                AppEvent::LyricsLoaded(doc) => {
                    self.lyrics = Some(doc);
                    ctx.request_relayout();
                }
                AppEvent::SponsorSegmentsLoaded { segments, .. } => {
                    self.sponsor_segments = segments;
                    ctx.request_repaint();
                }
                AppEvent::ChaptersLoaded { chapters, .. } => {
                    self.chapters = chapters;
                    ctx.request_relayout();
                }
                AppEvent::CommentsLoaded { comments, .. } => {
                    self.comments_loading = false;
                    self.comments = comments;
                    ctx.request_relayout();
                }
                AppEvent::DislikeStatsLoaded { stats, .. } => {
                    self.dislike_stats = Some(stats);
                    ctx.request_repaint();
                }
                AppEvent::VideoVariantsLoaded {
                    variants,
                    ffmpeg_available,
                    ..
                } => {
                    self.video_variants = variants;
                    self.ffmpeg_available = ffmpeg_available;
                    ctx.request_relayout();
                }
                AppEvent::VideoFrameReady(frame) => {
                    if let Some(old) = self.video_frame_id.take() {
                        ctx.remove_image(old);
                    }
                    let id = ctx.add_image(frame.width, frame.height, frame.rgba);
                    self.video_frame_id = Some(id);
                    ctx.request_repaint();
                }
                AppEvent::AudioTelemetryUpdated(tel) => {
                    self.audio_telemetry = *tel;
                    if self.show_immersive && self.visualizer_mode != VisualizerMode::Off {
                        ctx.request_repaint();
                    }
                }
                AppEvent::SoundLabUpdated(state) => {
                    if self.config.bit_perfect != state.bit_perfect {
                        self.config.bit_perfect = state.bit_perfect;
                        self.config_dirty = true;
                    }
                    self.sound_lab = state;
                    self.apo_import_buf.clear();
                    ctx.request_relayout();
                }
                AppEvent::TrackAnalysisLoaded { analysis, .. } => {
                    self.track_analysis = Some(analysis);
                    ctx.request_repaint();
                }
                AppEvent::TrackOverrideLoaded { override_data, .. } => {
                    if let Some(ov) = override_data {
                        self.override_trim_start_secs =
                            ov.trim_start_ms.unwrap_or(0) as f32 / 1000.0;
                        self.override_trim_end_secs = ov.trim_end_ms.unwrap_or(0) as f32 / 1000.0;
                        self.override_volume_db = ov.volume_db.unwrap_or(0.0);
                    } else {
                        self.override_trim_start_secs = 0.0;
                        self.override_trim_end_secs = 0.0;
                        self.override_volume_db = 0.0;
                    }
                    ctx.request_relayout();
                }
                AppEvent::LocalLibraryLoaded { tracks, scanning } => {
                    self.local_tracks = tracks;
                    self.local_scanning = scanning;
                    ctx.request_relayout();
                }
                AppEvent::OfflineCacheLoaded { entries, stats } => {
                    self.offline_entries = entries;
                    self.offline_stats = stats;
                    ctx.request_relayout();
                }
                AppEvent::SmartPlaylistsLoaded(playlists) => {
                    self.smart_playlists = playlists;
                    ctx.request_relayout();
                }
                AppEvent::RecapLoaded(report) => {
                    self.recap_period = report.period;
                    self.recap_report = report;
                    ctx.request_relayout();
                }
                AppEvent::IntegrationStatusUpdated(status) => {
                    self.integration_status = status;
                    ctx.request_relayout();
                }
                AppEvent::JamUpdated(state) => {
                    self.jam_state = state;
                    ctx.request_relayout();
                }
                AppEvent::NavigateSearch(query) => {
                    self.navigate_to(NavSection::Search);
                    self.search_query = query.clone();
                    self.execute_search(query, SearchFilter::All);
                    ctx.request_relayout();
                }
                AppEvent::NavigateBack => {
                    if self.go_back() {
                        ctx.request_relayout();
                    }
                }
                AppEvent::NavigateForward => {
                    if self.go_forward() {
                        ctx.request_relayout();
                    }
                }
                AppEvent::UpdateCheckFinished(info) => {
                    self.update_info = Some(info);
                    ctx.request_relayout();
                }
                AppEvent::ImportProgress { status, .. } => {
                    self.import_status = status;
                    ctx.request_relayout();
                }
                AppEvent::ImportPreviewReady(preview) => {
                    self.import_loading = false;
                    self.import_status.clear();
                    self.import_preview = if preview.rows.is_empty() {
                        None
                    } else {
                        Some(preview)
                    };
                    ctx.request_relayout();
                }
                AppEvent::ReleaseRadarLoaded(shelf) => {
                    self.release_radar_loading = false;
                    self.release_radar_shelf = shelf;
                    ctx.request_relayout();
                }
                AppEvent::ShowMainWindow => {
                    ctx.show_window();
                    ctx.request_relayout();
                }
                AppEvent::ForceQuit => {
                    self.allow_close = true;
                    std::process::exit(0);
                }
                AppEvent::CompanionStatusChanged {
                    mini_player_open,
                    desktop_lyrics_open,
                    lyrics_click_through,
                } => {
                    self.mini_player_open = mini_player_open;
                    self.desktop_lyrics_open = desktop_lyrics_open;
                    self.lyrics_click_through = lyrics_click_through;
                    ctx.request_relayout();
                }
                AppEvent::RemoteServerUpdated(status) => {
                    self.remote_status = status;
                    ctx.request_relayout();
                }
                AppEvent::PlaybackHealthUpdated(report) => {
                    self.playback_health_loading = false;
                    self.playback_health = Some(report);
                    ctx.request_relayout();
                }
                AppEvent::AlarmsLoaded(list) => {
                    self.alarms = list;
                    ctx.request_relayout();
                }
                AppEvent::ActiveAlarmUpdated(state) => {
                    self.active_alarm = state;
                    ctx.request_relayout();
                }
                AppEvent::CastStateUpdated(state) => {
                    self.cast_state = state;
                    ctx.request_relayout();
                }
                AppEvent::PlaylistIntelligencePreviewReady(preview) => {
                    self.pi_loading = false;
                    self.pi_preview = Some(preview);
                    ctx.request_relayout();
                }
                AppEvent::DiscoveryHubLoaded(hub) => {
                    if hub.online_enriched || hub.last_updated_label != "Loading…" {
                        self.discovery_loading = false;
                    }
                    self.discovery_hub = *hub;
                    ctx.request_relayout();
                }
                AppEvent::GenreExplorationLoaded(result) => {
                    self.genre_loading = false;
                    self.active_discovery_genre = result.genre.clone();
                    self.genre_exploration = Some(result);
                    ctx.request_relayout();
                }
                AppEvent::DiagnosticsSnapshot(mut snap) => {
                    self.diagnostics_loading = false;
                    if snap.gpu_quality_mode.is_empty() {
                        snap.gpu_quality_mode = self.config.gpu_quality.label().to_string();
                    }
                    if snap.visualizer_backend.is_empty() {
                        let (label, gpu) = self.visualizer_studio.backend_diagnostics();
                        snap.visualizer_backend = label;
                        snap.visualizer_gpu_accelerated = gpu;
                    }
                    if snap.artwork_texture_count == 0 {
                        snap.artwork_texture_count = self.artwork.cached_texture_count();
                        snap.artwork_texture_bytes = self.artwork.cached_texture_bytes();
                    }
                    self.system_diagnostics = Some(*snap);
                    ctx.request_relayout();
                }
            }
        }

        // Keep System Tray hover tooltip synced with currently playing track.
        if let Some(tray) = &self.tray {
            let desired = if let Some(track) = &self.active_track {
                if track.subtitle.trim().is_empty() {
                    format!("GlassTube — {}", track.title)
                } else {
                    format!("GlassTube — {} · {}", track.title, track.subtitle)
                }
            } else {
                "GlassTube — YouTube Music".to_string()
            };
            if desired != self.last_tray_tooltip {
                tray.set_tooltip(&desired);
                self.last_tray_tooltip = desired;
            }
        }
    }
}

impl App for GlassTubeApp {
    fn window_created(&mut self, window: &rust_glass::winit::window::Window) {
        #[cfg(target_os = "windows")]
        {
            use rust_glass::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(handle) = window.window_handle()
                && let RawWindowHandle::Win32(win32) = handle.as_raw()
            {
                let nav_tx = self.nav_tx.clone();
                let waker = Arc::clone(&self.shared_waker);
                self.window_chrome = gt_platform::attach_win32_window_chrome(
                    win32.hwnd.get(),
                    Box::new(move |ev| {
                        let _ = nav_tx.send(ev);
                        if let Some(w) = waker.lock().as_ref() {
                            w.wake();
                        }
                    }),
                );
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = window;
        }

        if self.tray.is_none()
            && let Some(tray) = SystemTrayHandle::try_create()
        {
            let waker = Arc::clone(&self.shared_waker);
            let rx = tray.spawn_wake_forwarder(Box::new(move || {
                if let Some(w) = waker.lock().as_ref() {
                    w.wake();
                }
            }));
            self.tray_rx = Some(rx);
            self.tray = Some(tray);
        }
    }

    fn close_requested(&mut self, ctx: &mut Context) -> bool {
        if self.config.close_to_tray && !self.allow_close && (self.tray.is_some() || cfg!(test)) {
            ctx.hide_window();
            false
        } else {
            true
        }
    }

    fn setup(&mut self, ctx: &mut Context) {
        *self.shared_waker.lock() = ctx.waker();
        self.apply_theme(ctx);
    }

    fn images_lost(&mut self, ctx: &mut Context) {
        self.artwork.reupload_all(ctx);
        self.video_frame_id = None;
        self.visualizer_studio.on_images_lost();
    }

    fn file_dropped(&mut self, ctx: &mut Context, path: &Path) {
        if gt_local::is_supported_audio_file(path) {
            let path_str = path.to_string_lossy().into_owned();
            self.send_command(AppCommand::PlayLocalFilePath(path_str));
            ctx.toast(
                Some(Icon::Music),
                format!(
                    "Loading local audio: {}",
                    path.file_name().and_then(|n| n.to_str()).unwrap_or("file")
                ),
            );
        } else {
            ctx.toast(
                Some(Icon::Warning),
                "Unsupported file type (drop FLAC, ALAC, WAV, AIFF, MP3, M4A, OGG, or Opus).",
            );
        }
    }

    fn update(&mut self, ctx: &mut Context, _info: &FrameInfo) {
        self.frame_counter = self.frame_counter.wrapping_add(1);
        if self.shared_waker.lock().is_none() {
            *self.shared_waker.lock() = ctx.waker();
        }

        self.drain_events(ctx);

        // Keep live 3-bar EQ indicators gently animated from real audio telemetry even outside
        // Immersive Now Playing (without double-stepping when Immersive is open).
        if !self.show_immersive && self.playback.status == PlaybackStatus::Playing {
            let dt = ctx.dt.clamp(0.004, 0.05);
            if !self.config.reduce_motion {
                self.viz_phase = (self.viz_phase + dt * 1.45) % 628.318;
            }
            for i in 0..32 {
                let target = self.audio_telemetry.bands[i];
                let cur = self.viz_smoothed[i];
                let alpha = if target > cur { 0.45 } else { 0.16 };
                self.viz_smoothed[i] = cur + (target - cur) * alpha;
            }
        }

        self.apply_theme(ctx);
        paint_backdrop(
            ctx,
            self.config.theme_mode,
            self.config.glass_theme,
            self.config.accent,
            self.effective_palette(),
            self.config.backdrop_intensity,
        );

        match &self.auth_status {
            AuthStatus::SignedOut | AuthStatus::SigningIn { .. } => {
                onboarding::show_onboarding(self, ctx);
            }
            AuthStatus::SignedIn { .. } | AuthStatus::GuestPreview => {
                shell::show_main_shell(self, ctx);
            }
        }

        if self.window_chrome.is_custom_titlebar_active()
            && !self.visualizer_studio.cinema_fullscreen
        {
            shell::show_glass_title_bar(self, ctx);
        }

        self.flush_config_if_dirty();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use gt_core::{AccountProfile, DetailHeader, MediaKind, Shelf, ShelfLayout};

    use super::*;

    fn test_app(status: AuthStatus) -> (GlassTubeApp, Receiver<AppCommand>, Sender<AppEvent>) {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        let waker = Arc::new(Mutex::new(None));
        let app = GlassTubeApp::new(AppConfig::default(), None, status, cmd_tx, event_rx, waker);
        (app, cmd_rx, event_tx)
    }

    #[test]
    fn onboarding_home_detail_and_narrow_layout_without_gpu() {
        let (mut app, _cmd_rx, event_tx) = test_app(AuthStatus::SignedOut);
        let mut ctx = Context::new();
        app.setup(&mut ctx);

        // Onboarding frame
        ctx.begin_frame(vec2(1280.0, 800.0), 1.0, 0.016, &[]);
        app.update(&mut ctx, &FrameInfo::default());
        ctx.end_frame();

        // Transition to signed-in + inject a Home feed and a Detail Page
        event_tx
            .send(AppEvent::AuthChanged(AuthStatus::SignedIn {
                active_account: Some(AccountProfile {
                    name: "Test Listener".into(),
                    handle: Some("@testlistener".into()),
                    email: None,
                    avatar_url: None,
                    auth_user: "0".into(),
                    page_id: None,
                    is_brand_account: false,
                    is_selected: true,
                }),
                accounts: Vec::new(),
                keyring_backend: "In-Memory Test Store".into(),
            }))
            .expect("send auth event");

        let sample_track = MediaItem {
            kind: MediaKind::Song,
            title: "Resonance".into(),
            subtitle: "HOME • Odyssey".into(),
            video_id: Some("8GW6sLrK40k".into()),
            duration_text: Some("3:32".into()),
            like_rating: LikeRating::Like,
            ..Default::default()
        };

        event_tx
            .send(AppEvent::HomeLoaded {
                page: FeedPage {
                    chips: Vec::new(),
                    shelves: vec![Shelf {
                        title: "Quick picks".into(),
                        strapline: Some("START RADIO".into()),
                        layout: ShelfLayout::List,
                        items: vec![sample_track.clone()],
                        more_browse_id: None,
                        more_browse_params: None,
                    }],
                    continuation: None,
                },
                append: false,
                chip_params: None,
            })
            .expect("send home feed");

        ctx.begin_frame(vec2(1280.0, 800.0), 1.0, 0.032, &[]);
        app.update(&mut ctx, &FrameInfo::default());
        ctx.end_frame();
        assert_eq!(app.home_feed.shelves.len(), 1);

        // Open a Detail page and render both wide and narrow layouts
        event_tx
            .send(AppEvent::DetailLoaded {
                page: DetailPage {
                    browse_id: "MPREb_odyssey".into(),
                    header: DetailHeader {
                        kind: MediaKind::Album,
                        title: "Odyssey".into(),
                        subtitle: "HOME • 2014".into(),
                        second_subtitle: Some("12 songs".into()),
                        description: None,
                        thumbnail_url: None,
                        play_playlist_id: None,
                        channel_id: None,
                        is_subscribed: None,
                        is_editable_playlist: false,
                    },
                    tracks: vec![sample_track],
                    shelves: Vec::new(),
                    continuation: None,
                },
                append: false,
            })
            .expect("send detail");

        ctx.begin_frame(vec2(1280.0, 800.0), 1.0, 0.048, &[]);
        app.update(&mut ctx, &FrameInfo::default());
        ctx.end_frame();
        assert!(app.has_open_detail());

        ctx.begin_frame(vec2(520.0, 760.0), 1.0, 0.064, &[]);
        app.update(&mut ctx, &FrameInfo::default());
        ctx.end_frame();
    }

    #[test]
    fn milestone9_context_menu_glass_themes_and_live_eq_render_cleanly() {
        use gt_core::QueueItem;
        use rust_glass::input::{Event as GlassEvent, Key};

        let (mut app, _cmd_rx, _event_tx) = test_app(AuthStatus::GuestPreview);
        let mut ctx = Context::new();
        app.setup(&mut ctx);

        let track_a = MediaItem {
            kind: MediaKind::Song,
            title: "Midnight City".into(),
            subtitle: "M83 • Hurry Up, We're Dreaming".into(),
            video_id: Some("dX3k_QDnzHE".into()),
            artist_browse_id: Some("UC_m83".into()),
            album_browse_id: Some("MPREb_huwd".into()),
            ..Default::default()
        };
        let track_b = MediaItem {
            kind: MediaKind::Song,
            title: "Resonance".into(),
            subtitle: "HOME • Odyssey".into(),
            video_id: Some("8GW6sLrK40k".into()),
            ..Default::default()
        };

        app.active_track = Some(track_a.clone());
        app.playback.status = PlaybackStatus::Playing;
        app.audio_telemetry.bands = [0.65; 32];
        app.queue.current_index = Some(0);
        app.queue.items = vec![
            QueueItem {
                queue_id: 1,
                item: track_a.clone(),
            },
            QueueItem {
                queue_id: 2,
                item: track_b,
            },
        ];
        app.show_queue = true;

        // 1. Cycle all 5 Glass Studio presets across Dark & Light and verify distinct materials
        for preset in GlassThemePreset::ALL {
            app.set_glass_theme(preset);
            ctx.begin_frame(vec2(1280.0, 800.0), 1.0, 0.016, &[]);
            app.update(&mut ctx, &FrameInfo::default());
            ctx.end_frame();
            if preset == GlassThemePreset::OledPitchBlack {
                assert!(ctx.theme.increase_contrast);
            }
            if preset == GlassThemePreset::SynthwaveNeon {
                assert!(ctx.theme.regular.dispersion > 0.25);
            }
        }
        assert!(
            app.viz_smoothed[0] > 0.0,
            "live EQ telemetry should smooth during playback"
        );
        assert!(
            app.viz_phase > 0.0,
            "live EQ animation phase should advance during playback"
        );

        // 2. Open right-click context menu near bottom-right corner and render cleanly
        app.open_context_menu(track_a, vec2(1240.0, 780.0), Some(1));
        assert!(app.context_menu.is_some());
        ctx.begin_frame(vec2(1280.0, 800.0), 1.0, 0.016, &[]);
        app.update(&mut ctx, &FrameInfo::default());
        ctx.end_frame();
        assert!(app.context_menu.is_some());

        // 3. Pressing Escape dismisses the context menu cleanly
        ctx.begin_frame(
            vec2(1280.0, 800.0),
            1.0,
            0.016,
            &[GlassEvent::Key(Key::Escape)],
        );
        app.update(&mut ctx, &FrameInfo::default());
        ctx.end_frame();
        assert!(app.context_menu.is_none());
    }

    #[test]
    fn milestone13_close_to_tray_and_companion_events_work() {
        let (mut app, _cmd_rx, event_tx) = test_app(AuthStatus::GuestPreview);
        let mut ctx = Context::new();
        app.setup(&mut ctx);

        // Default config closes normally.
        assert!(!app.config.close_to_tray);
        assert!(app.close_requested(&mut ctx));

        // Enabling close_to_tray hides window instead of closing.
        app.set_close_to_tray(true);
        assert!(!app.close_requested(&mut ctx));

        // CompanionStatusChanged syncs active companion flags cleanly.
        event_tx
            .send(AppEvent::CompanionStatusChanged {
                mini_player_open: true,
                desktop_lyrics_open: true,
                lyrics_click_through: true,
            })
            .expect("send companion status");
        ctx.begin_frame(vec2(1280.0, 800.0), 1.0, 0.016, &[]);
        app.update(&mut ctx, &FrameInfo::default());
        ctx.end_frame();
        assert!(app.mini_player_open);
        assert!(app.desktop_lyrics_open);
        assert!(app.lyrics_click_through);
    }
}
