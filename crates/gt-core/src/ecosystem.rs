use serde::{Deserialize, Serialize};

/// Action parsed from a `glasstube://`, `ytmusic://`, or YouTube / YouTube Music URL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeepLinkAction {
    /// Immediately play a YouTube video/song by ID.
    PlayVideo {
        video_id: String,
        playlist_id: Option<String>,
    },
    /// Open an album, playlist, or artist browse page.
    OpenBrowse { browse_id: String },
    /// Execute a search query inside GlassTube.
    Search { query: String },
    /// Join a Listen Together (Jam Room) WebSocket session.
    JoinJam {
        server_url: String,
        room_code: String,
    },
}

/// Time range filter for the Always-On Local Recap dashboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RecapPeriod {
    Last7Days,
    #[default]
    Last30Days,
    Last90Days,
    ThisYear,
    AllTime,
}

impl RecapPeriod {
    pub const ALL: [RecapPeriod; 5] = [
        RecapPeriod::Last7Days,
        RecapPeriod::Last30Days,
        RecapPeriod::Last90Days,
        RecapPeriod::ThisYear,
        RecapPeriod::AllTime,
    ];

    pub fn label(self) -> &'static str {
        match self {
            RecapPeriod::Last7Days => "7 Days",
            RecapPeriod::Last30Days => "30 Days",
            RecapPeriod::Last90Days => "90 Days",
            RecapPeriod::ThisYear => "This Year",
            RecapPeriod::AllTime => "All Time",
        }
    }

    pub fn days(self) -> Option<i64> {
        match self {
            RecapPeriod::Last7Days => Some(7),
            RecapPeriod::Last30Days => Some(30),
            RecapPeriod::Last90Days => Some(90),
            RecapPeriod::ThisYear => Some(365),
            RecapPeriod::AllTime => None,
        }
    }
}

/// Aggregated artist listening statistic for Local Recap.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopArtistStat {
    pub artist: String,
    pub play_count: u64,
    pub total_secs: u64,
}

/// Aggregated track listening statistic for Local Recap.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopTrackStat {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub play_count: u64,
    pub total_secs: u64,
}

/// Always-On Local Recap report computed from SQLite `listening_history`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RecapReport {
    pub period: RecapPeriod,
    pub total_plays: u64,
    pub total_secs: u64,
    pub unique_tracks: u64,
    pub unique_artists: u64,
    pub current_streak_days: u32,
    pub longest_streak_days: u32,
    pub top_artists: Vec<TopArtistStat>,
    pub top_tracks: Vec<TopTrackStat>,
    /// Number of plays per local/UTC hour (0..=23).
    pub hour_distribution: [u32; 24],
    /// Number of plays per weekday (0 = Mon .. 6 = Sun).
    pub weekday_distribution: [u32; 7],
}

/// Configuration for Discord Rich Presence and scrobbling services.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IntegrationConfig {
    pub discord_rpc_enabled: bool,
    /// Optional Discord Application Client ID (defaults to GlassTube's built-in ID if empty).
    pub discord_client_id: String,
    pub lastfm_enabled: bool,
    pub lastfm_api_key: String,
    pub lastfm_api_secret: String,
    pub lastfm_session_key: String,
    pub lastfm_love_sync: bool,
    pub listenbrainz_enabled: bool,
    pub listenbrainz_token: String,
    pub maloja_enabled: bool,
    pub maloja_url: String,
    pub maloja_api_key: String,
}

impl Default for IntegrationConfig {
    fn default() -> Self {
        Self {
            discord_rpc_enabled: true,
            discord_client_id: "1322481203410165780".to_string(),
            lastfm_enabled: false,
            lastfm_api_key: String::new(),
            lastfm_api_secret: String::new(),
            lastfm_session_key: String::new(),
            lastfm_love_sync: true,
            listenbrainz_enabled: false,
            listenbrainz_token: String::new(),
            maloja_enabled: false,
            maloja_url: String::new(),
            maloja_api_key: String::new(),
        }
    }
}

/// Pending offline scrobble record stored in SQLite for automatic retry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingScrobble {
    pub id: i64,
    pub service: String,
    pub artist: String,
    pub title: String,
    pub album: Option<String>,
    pub duration_secs: Option<u32>,
    pub played_at_unix: i64,
    pub attempts: u32,
    pub last_error: Option<String>,
}

/// Live status telemetry for OS media controls, Discord RPC, and scrobblers.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct IntegrationStatus {
    pub os_media_backend: String,
    pub discord_connected: bool,
    pub discord_status: String,
    pub pending_scrobbles: usize,
    pub last_scrobble_note: Option<String>,
}

/// A connected participant in a Listen Together (Jam Room) session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JamPeer {
    pub peer_id: String,
    pub display_name: String,
    pub is_host: bool,
}

/// Live state of an active Listen Together (Jam Room) session.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct JamRoomState {
    pub connected: bool,
    pub is_host: bool,
    pub room_code: String,
    pub server_url: String,
    pub display_name: String,
    pub peers: Vec<JamPeer>,
    pub status_message: String,
}

/// Result of an opt-in GitHub Releases version check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub release_url: String,
    pub summary: String,
}
