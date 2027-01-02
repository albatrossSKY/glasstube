pub mod auth;
pub mod catalog;
pub mod diagnostics;
pub mod discovery;
pub mod dsp;
pub mod ecosystem;
pub mod events;
pub mod i18n;
pub mod local;
pub mod media_extras;
pub mod music;
pub mod nav;
pub mod playlist_intelligence;
pub mod queue;
pub mod theme;

pub use auth::{AccountProfile, AuthSession, AuthStatus};
pub use catalog::{
    ArtworkPayload, DetailHeader, DetailPage, DynamicPalette, FeedPage, ImportMatchRow,
    ImportPreviewState, ImportTrackSource, LibraryTab, LikeRating, MediaItem, MediaKind, MoodChip,
    PlaylistPrivacy, SearchFilter, SearchPage, Shelf, ShelfLayout,
};
pub use diagnostics::{
    ResolverClientDiag, SystemDiagnosticsSnapshot, classify_playback_error,
    format_anonymized_diagnostics, format_system_diagnostics_report, redact_sensitive_text,
};
pub use discovery::{
    DISCOVERY_GENRES, DiscoveryHubData, DiscoveryPlaylist, DiscoveryTrack, GenreExplorationResult,
    LocalDiscoveryProfile, SimilarArtistPick,
};
pub use dsp::{
    AutoMixMode, BitPerfectStatus, EqPreset, FilterKind, GRAPHIC_10_FREQS_HZ, ParametricBand,
    SoundLabState, TrackAnalysis, TrackOverride,
};
pub use ecosystem::{
    ActiveAlarmState, AlarmSourceKind, CastDevice, CastProtocol, CastState, DeepLinkAction,
    IntegrationConfig, IntegrationStatus, JamPeer, JamRoomState, PendingScrobble, RecapPeriod,
    RecapReport, RecentPlayStat, TopArtistStat, TopTrackStat, UpdateInfo, WakeAlarm,
};
pub use events::{AppCommand, AppEvent, PlaybackHealthReport, RemoteServerStatus};
pub use i18n::{GpuQualityMode, Language};
pub use local::{
    LocalTrack, OfflineCacheEntry, OfflineCacheStats, SmartPlaylist, SmartPlaylistRule,
    default_smart_playlists,
};
pub use media_extras::{
    AudioTelemetry, DislikeStats, LyricLine, LyricWord, LyricsDocument, MediaMode,
    SavedVisualizerPreset, SponsorCategory, SponsorSegment, TrackChapter, TrackComment,
    VideoFramePayload, VideoVariant, VisualizerColorMode, VisualizerMode, VisualizerParams,
};
pub use music::{
    AlbumRef, ArtistRef, AudioQuality, PlaybackStatus, PlaylistSummary, SignalPathInfo, Track,
};
pub use nav::NavSection;
pub use playlist_intelligence::{
    EnergyCurvePreset, IntelligenceTrackNode, KeyCompatibility, MoodCategory,
    PlaylistIntelligenceConfig, PlaylistIntelligencePreview, TrackTransitionPlan,
};
pub use queue::{
    AudioCodec, PlaybackSnapshot, QueueItem, QueueState, RadioChip, RepeatMode, ResolvedStream,
    WatchPlaylist,
};
pub use theme::{AccentPreset, GlassThemePreset, ListDensity, ThemeMode};
