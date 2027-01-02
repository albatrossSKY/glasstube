use crate::{
    AccountProfile, ActiveAlarmState, ArtworkPayload, AudioQuality, AudioTelemetry, AuthStatus,
    CastState, DetailPage, DiscoveryHubData, DislikeStats, FeedPage, GenreExplorationResult,
    ImportPreviewState, IntegrationConfig, IntegrationStatus, JamRoomState, LibraryTab, LikeRating,
    LocalTrack, LyricsDocument, MediaItem, MediaMode, OfflineCacheEntry, OfflineCacheStats,
    PlaybackSnapshot, PlaylistIntelligenceConfig, PlaylistIntelligencePreview, PlaylistPrivacy,
    QueueState, RecapPeriod, RecapReport, SearchFilter, SearchPage, Shelf, SmartPlaylist,
    SmartPlaylistRule, SoundLabState, SponsorSegment, SystemDiagnosticsSnapshot, TrackAnalysis,
    TrackChapter, TrackComment, TrackOverride, UpdateInfo, VideoFramePayload, VideoVariant,
    WakeAlarm,
};

/// Commands sent from the `rust-glass` UI thread to the background Tokio runtime.
#[derive(Debug, Clone)]
pub enum AppCommand {
    // --- Milestone 1: Authentication ---
    StartWebViewSignIn,
    SignInWithCookieInput(String),
    VerifySession,
    SwitchAccount {
        auth_user: String,
        page_id: Option<String>,
    },
    SignOut,
    EnterGuestPreview,

    // --- Milestone 2: InnerTube Discovery, Detail, Library & Artwork ---
    LoadHome {
        chip_params: Option<String>,
        continuation: Option<String>,
    },
    LoadExplore {
        continuation: Option<String>,
    },
    Search {
        query: String,
        filter: SearchFilter,
        continuation: Option<String>,
    },
    FetchSearchSuggestions(String),
    LoadRecentSearches,
    LoadLibrary {
        tab: LibraryTab,
        continuation: Option<String>,
    },
    OpenDetail {
        browse_id: String,
        params: Option<String>,
        continuation: Option<String>,
    },
    RequestArtwork {
        url: String,
        high_res: bool,
    },

    // --- Milestone 2: Two-Way Library & Playlist Mutations ---
    RateTrack {
        video_id: String,
        rating: LikeRating,
    },
    CreatePlaylist {
        title: String,
        description: String,
        privacy: PlaylistPrivacy,
    },
    DeletePlaylist {
        playlist_id: String,
    },
    AddToPlaylist {
        playlist_id: String,
        video_id: String,
    },
    RemoveFromPlaylist {
        playlist_id: String,
        video_id: String,
        set_video_id: String,
    },
    MovePlaylistTrack {
        playlist_id: String,
        set_video_id: String,
        before_set_video_id: Option<String>,
    },
    ToggleLibraryFeedback {
        feedback_token: String,
        adding: bool,
    },
    ToggleSubscription {
        channel_id: String,
        subscribe: bool,
    },

    // --- Milestone 3: Playback, Streaming, Queue & Radio ---
    /// Plays a single track and seeds an Up Next radio queue from it.
    PlayTrack(MediaItem),
    /// Plays a list of tracks (e.g. album or playlist) starting at `start_index`.
    PlayTrackList {
        items: Vec<MediaItem>,
        start_index: usize,
        shuffle: bool,
    },
    /// Starts or re-tunes a YouTube Music radio queue via `/next`.
    SelectRadioChip(Option<String>),
    TogglePlayPause,
    NextTrack,
    PrevTrack,
    SeekToMs(u64),
    SetVolume(f32),
    ToggleMute,
    SetAudioQuality(AudioQuality),
    ToggleShuffle,
    CycleRepeat,
    ToggleAutoplay,
    QueueAddNext(MediaItem),
    QueueAddLast(MediaItem),
    QueueRemove(u64),
    QueueMove {
        from: usize,
        to: usize,
    },
    QueueJump(usize),
    QueueClear,
    /// Sleep timer duration in minutes (`None` disables timer).
    SetSleepTimer(Option<u64>),
    /// Requests the list of available OS audio output devices.
    ListOutputDevices,
    /// Switches active audio output device (`None` = System Default).
    SelectOutputDevice(Option<String>),

    // --- Milestone 4: Lyrics, Music Videos, SponsorBlock, Chapters & Comments ---
    /// Saves user-edited synced LRC lyrics for a track into local SQLite.
    SaveCustomLyrics {
        video_id: String,
        lrc_text: String,
    },
    /// Switches between Audio artwork mode and synced Music Video playback.
    SetMediaMode {
        mode: MediaMode,
        quality_height: Option<u32>,
    },
    /// Toggles automatic skipping of SponsorBlock non-music/intro/outro segments.
    SetSponsorBlockEnabled(bool),
    /// Fetches YouTube comments for the active track/video on demand.
    LoadComments(String),

    // --- Milestone 5: Bit-Perfect Output, Sound Lab DSP, AutoMix & Per-Track Overrides ---
    /// Applies updated real-time Sound Lab DSP & AutoMix settings immediately.
    UpdateSoundLab(SoundLabState),
    /// Imports an Equalizer APO / Peace / AutoEq text profile into the 24-band Parametric EQ.
    ImportApoProfile {
        name: String,
        text: String,
    },
    /// Saves per-track trim, volume, speed, reverb, and EQ overrides to SQLite.
    SaveTrackOverride(TrackOverride),
    /// Clears saved per-track overrides for a video ID.
    ClearTrackOverride(String),

    // --- Milestone 6: Local Hi-Res Library, Hybrid FLAC Match, Offline Cache & Smart Playlists ---
    /// Scans configured local audio folders (or OS Music directory) with `lofty`.
    ScanLocalFolders(Vec<String>),
    /// Loads indexed local tracks from SQLite.
    LoadLocalLibrary,
    /// Plays an audio file dropped directly onto the GlassTube window.
    PlayLocalFilePath(String),
    /// Toggles automatic Smart Hybrid Hi-Res FLAC matching for YTM tracks.
    SetHybridFlacMatching(bool),
    /// Pins (downloads) a YTM track into the local offline cache.
    CacheTrackOffline(MediaItem),
    /// Pins (downloads) an entire track list (playlist/album) into offline cache.
    CachePlaylistOffline(Vec<MediaItem>),
    /// Resolves an Album or Playlist card by `browse_id` / `playlist_id` and either plays,
    /// shuffles, or downloads all of its tracks offline directly from a context menu.
    TriggerCollection {
        browse_id: Option<String>,
        playlist_id: Option<String>,
        title: String,
        shuffle: bool,
        cache_offline: bool,
    },
    /// Removes an entry from the offline cache.
    RemoveOfflineEntry(String),
    /// Clears all non-pinned predictive cache files.
    ClearUnpinnedOfflineCache,
    /// Refreshes offline cache entries & disk quota stats.
    LoadOfflineCache,
    /// Opens the local offline downloads folder in the OS file manager (Explorer/Finder/xdg-open).
    OpenOfflineCacheFolder,
    /// Reveals and selects a specific local audio file in the OS file manager.
    RevealLocalFile(String),
    /// Refreshes and evaluates all Smart Playlists against SQLite.
    LoadSmartPlaylists,
    /// Creates a new custom Smart Playlist.
    CreateSmartPlaylist {
        name: String,
        rules: Vec<SmartPlaylistRule>,
    },
    /// Deletes a custom Smart Playlist.
    DeleteSmartPlaylist(String),

    // --- Milestone 7: Native OS Integration, Command Palette & Social Ecosystem ---
    /// Opens a `glasstube://`, `ytmusic://`, or YouTube / YouTube Music URL immediately.
    OpenDeepLink(String),
    /// Registers the `glasstube://` custom URL scheme with the host OS.
    RegisterUrlScheme,
    /// Computes Always-On Local Recap listening stats for the given time range.
    LoadRecap(RecapPeriod),
    /// Updates Discord Rich Presence & Last.fm / ListenBrainz / Maloja scrobbling settings.
    UpdateIntegrations(IntegrationConfig),
    /// Retries any queued offline scrobbles immediately.
    FlushScrobbleQueue,
    /// Hosts a Listen Together (Jam Room) WebSocket relay locally/LAN.
    HostJamRoom {
        room_code: String,
        display_name: String,
        port: u16,
    },
    /// Joins an existing Listen Together (Jam Room) WebSocket server.
    JoinJamRoom {
        server_url: String,
        room_code: String,
        display_name: String,
    },
    /// Leaves or closes the active Jam Room session.
    LeaveJamRoom,

    // --- Milestone 8: Updates & Diagnostics ---
    /// Performs an opt-in check against GitHub Releases for a newer GlassTube build.
    CheckForUpdates,

    // --- Milestone 11: A-B Loop, Auto-DJ Harmonic Sort & Per-Device AutoEq ---
    /// Sets or clears A–B section loop markers (in ms) on the active track.
    SetAbLoop {
        start_ms: Option<u64>,
        end_ms: Option<u64>,
    },
    /// Reorders upcoming queue tracks along a harmonically compatible Camelot + BPM path.
    AutoDjSortQueue,
    /// Toggles automatic per-device Sound Lab / AutoEq profile switching.
    SetAutoSwitchDeviceEq(bool),

    // --- Milestone 12: Playlist Importer & Artist Release Radar ---
    /// Parses a Spotify URL, Apple Music URL, or plain-text/CSV tracklist and matches songs on YTM.
    ImportPlaylistResolve {
        input: String,
    },
    /// Commits selected imported matches to a new YouTube Music playlist (or loads into queue).
    ImportPlaylistCommit {
        title: String,
        privacy: PlaylistPrivacy,
        items: Vec<MediaItem>,
        queue_only: bool,
    },
    /// Loads (or force-refreshes) the "New Releases from Your Artists" Release Radar shelf.
    LoadReleaseRadar {
        force_refresh: bool,
    },

    // --- Milestone 13: System Tray, Floating Mini-Player & Desktop Floating Lyrics ---
    /// Opens or closes the always-on-top Floating Liquid Glass Mini-Player companion window.
    ToggleMiniPlayer,
    /// Opens or closes the transparent Desktop Floating Lyrics karaoke overlay window.
    ToggleDesktopLyrics,
    /// Toggles click-through lock mode on the Desktop Floating Lyrics overlay.
    ToggleLyricsClickThrough,
    /// Requests the main window to un-hide and focus (e.g. from System Tray or Mini-Player).
    ShowMainWindow,
    /// Cleanly terminates GlassTube even when `close_to_tray` is enabled.
    QuitApp,

    // --- Milestone 14: Phone LAN Web Remote & OBS Streamer Overlay ---
    /// Enables, disables, or reconfigures the local LAN Phone Web Remote + OBS Overlay server.
    SetRemoteServer {
        enabled: bool,
        port: u16,
        pin: String,
    },

    // --- Milestone 17 & 26: Playback Health Check & System Diagnostic Dashboard ---
    /// Resolves a real public YouTube audio stream and probes its HTTP range + container header.
    RunPlaybackHealthCheck,
    /// Collects a full cross-subsystem diagnostic snapshot (Audio, Devices, Resolver, Casting, SQLite/Storage, Auth).
    RefreshDiagnostics,

    // --- Milestone 18: Wake-Up Alarm ---
    LoadAlarms,
    SaveAlarm(WakeAlarm),
    ToggleAlarm {
        id: i64,
        enabled: bool,
    },
    DeleteAlarm(i64),
    /// Immediately triggers an alarm with its smooth volume fade-in for previewing.
    TestAlarm(i64),
    /// Pauses active alarm playback and schedules a fresh fade-in after `minutes` (default 9).
    SnoozeAlarm {
        minutes: u16,
    },
    /// Dismisses the active alarm banner; if `stop_playback` is true, also pauses playback.
    DismissAlarm {
        stop_playback: bool,
    },

    // --- Milestone 19: Cast to Speakers & TVs (Chromecast, DLNA/UPnP, AirPlay) ---
    DiscoverCastDevices,
    ConnectCastDevice(String),
    DisconnectCast,
    CastSetVolume(f32),

    // --- Milestone 20: Advanced Playlist Intelligence ---
    /// Computes an interactive visual preview of the optimized queue progression without mutating queue.
    PreviewPlaylistIntelligence(PlaylistIntelligenceConfig),
    /// Applies the optimized ordering, deduplication, and automatic per-track transitions to the queue.
    ApplyPlaylistIntelligence(PlaylistIntelligenceConfig),

    // --- Milestone 21: Local-First Music Discovery Engine ---
    /// Loads local SQLite discovery (Forgotten Favorites, Time Capsule, Local Mixes) and augments
    /// with Similar Artists, Recently Released Albums, and Listening-History Recommendations.
    LoadDiscoveryHub {
        force_refresh: bool,
    },
    /// Explores fresh albums and tracks for a selected genre.
    ExploreGenre {
        genre: String,
    },
}

/// Live runtime status of the LAN Phone Web Remote & OBS Streamer Overlay HTTP/WS server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteServerStatus {
    pub running: bool,
    pub remote_url: String,
    pub obs_overlay_url: String,
    pub api_url: String,
    pub pin_required: bool,
    pub error: Option<String>,
}

/// Result of a real end-to-end YouTube stream resolution + Range/container playback health probe.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PlaybackHealthReport {
    pub healthy: bool,
    pub checked_at_utc: String,
    pub probe_video_id: String,
    pub resolver_source: Option<String>,
    pub codec: Option<String>,
    pub itag: Option<u32>,
    pub bitrate_kbps: Option<u32>,
    pub http_status: Option<u16>,
    pub bytes_probed: usize,
    pub container_valid: bool,
    pub latency_ms: u64,
    pub summary: String,
    pub error_category: Option<String>,
    pub guidance: Option<String>,
}

/// Events sent from the background Tokio runtime back to the `rust-glass` UI thread.
#[derive(Debug, Clone)]
pub enum AppEvent {
    AuthChanged(AuthStatus),
    Toast {
        message: String,
        is_error: bool,
    },
    AccountRefreshed(AccountProfile),

    // --- Milestone 2 Events ---
    HomeLoaded {
        page: FeedPage,
        append: bool,
        chip_params: Option<String>,
    },
    ExploreLoaded {
        page: FeedPage,
        append: bool,
    },
    SearchLoaded {
        page: SearchPage,
        append: bool,
    },
    SearchSuggestionsLoaded {
        query: String,
        suggestions: Vec<String>,
    },
    RecentSearchesLoaded(Vec<String>),
    LibraryLoaded {
        tab: LibraryTab,
        page: FeedPage,
        append: bool,
    },
    DetailLoaded {
        page: DetailPage,
        append: bool,
    },
    ArtworkLoaded(ArtworkPayload),
    ArtworkFailed {
        url: String,
        high_res: bool,
    },
    TrackRated {
        video_id: String,
        rating: LikeRating,
    },
    SubscriptionUpdated {
        channel_id: String,
        subscribed: bool,
    },
    PlaylistCreated {
        playlist_id: String,
        title: String,
    },
    PlaylistMutated {
        playlist_id: String,
    },
    FeedError {
        context: String,
        message: String,
    },

    // --- Milestone 3 Events ---
    PlaybackUpdated(PlaybackSnapshot),
    QueueUpdated(QueueState),
    OutputDevicesLoaded {
        devices: Vec<String>,
        active: Option<String>,
    },

    // --- Milestone 4 Events ---
    LyricsLoaded(LyricsDocument),
    SponsorSegmentsLoaded {
        video_id: String,
        segments: Vec<SponsorSegment>,
    },
    ChaptersLoaded {
        video_id: String,
        chapters: Vec<TrackChapter>,
    },
    CommentsLoaded {
        video_id: String,
        comments: Vec<TrackComment>,
    },
    DislikeStatsLoaded {
        video_id: String,
        stats: DislikeStats,
    },
    VideoVariantsLoaded {
        video_id: String,
        variants: Vec<VideoVariant>,
        ffmpeg_available: bool,
    },
    VideoFrameReady(VideoFramePayload),
    AudioTelemetryUpdated(Box<AudioTelemetry>),

    // --- Milestone 5 Events ---
    SoundLabUpdated(SoundLabState),
    TrackAnalysisLoaded {
        video_id: String,
        analysis: TrackAnalysis,
    },
    TrackOverrideLoaded {
        video_id: String,
        override_data: Option<TrackOverride>,
    },

    // --- Milestone 6 Events ---
    LocalLibraryLoaded {
        tracks: Vec<LocalTrack>,
        scanning: bool,
    },
    OfflineCacheLoaded {
        entries: Vec<OfflineCacheEntry>,
        stats: OfflineCacheStats,
    },
    SmartPlaylistsLoaded(Vec<SmartPlaylist>),

    // --- Milestone 7 Events ---
    RecapLoaded(RecapReport),
    IntegrationStatusUpdated(IntegrationStatus),
    JamUpdated(JamRoomState),
    /// Requests the UI to focus and populate a search query from a deep link.
    NavigateSearch(String),
    /// Navigates backward in app history (triggered by mouse Back button or OS back command).
    NavigateBack,
    /// Navigates forward in app history (triggered by mouse Forward button or OS forward command).
    NavigateForward,

    // --- Milestone 8 Events ---
    UpdateCheckFinished(UpdateInfo),

    // --- Milestone 12 Events ---
    ImportProgress {
        matched: usize,
        total: usize,
        status: String,
    },
    ImportPreviewReady(ImportPreviewState),
    ReleaseRadarLoaded(Option<Shelf>),

    // --- Milestone 13 Events ---
    ShowMainWindow,
    ForceQuit,
    CompanionStatusChanged {
        mini_player_open: bool,
        desktop_lyrics_open: bool,
        lyrics_click_through: bool,
    },

    // --- Milestone 14 Events ---
    RemoteServerUpdated(RemoteServerStatus),

    // --- Milestone 17 Events ---
    PlaybackHealthUpdated(PlaybackHealthReport),

    // --- Milestone 18 Events ---
    AlarmsLoaded(Vec<WakeAlarm>),
    ActiveAlarmUpdated(Option<ActiveAlarmState>),

    // --- Milestone 19 Events ---
    CastStateUpdated(CastState),

    // --- Milestone 20 Events ---
    PlaylistIntelligencePreviewReady(PlaylistIntelligencePreview),

    // --- Milestone 21 Events ---
    DiscoveryHubLoaded(Box<DiscoveryHubData>),
    GenreExplorationLoaded(GenreExplorationResult),

    // --- Milestone 26 Events ---
    DiagnosticsSnapshot(Box<SystemDiagnosticsSnapshot>),
}
