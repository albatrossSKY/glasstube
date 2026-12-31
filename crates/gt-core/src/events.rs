use crate::{
    AccountProfile, ArtworkPayload, AudioQuality, AudioTelemetry, AuthStatus, DetailPage,
    DislikeStats, FeedPage, IntegrationConfig, IntegrationStatus, JamRoomState, LibraryTab,
    LikeRating, LocalTrack, LyricsDocument, MediaItem, MediaMode, OfflineCacheEntry,
    OfflineCacheStats, PlaybackSnapshot, PlaylistPrivacy, QueueState, RecapPeriod, RecapReport,
    SearchFilter, SearchPage, SmartPlaylist, SmartPlaylistRule, SoundLabState, SponsorSegment,
    TrackAnalysis, TrackChapter, TrackComment, TrackOverride, UpdateInfo, VideoFramePayload,
    VideoVariant,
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
    /// Removes an entry from the offline cache.
    RemoveOfflineEntry(String),
    /// Clears all non-pinned predictive cache files.
    ClearUnpinnedOfflineCache,
    /// Refreshes offline cache entries & disk quota stats.
    LoadOfflineCache,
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
}
