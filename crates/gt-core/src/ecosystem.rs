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
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TopArtistStat {
    pub artist: String,
    pub play_count: u64,
    pub total_secs: u64,
    pub unique_tracks: u64,
    pub top_track_video_id: Option<String>,
    pub top_track_title: Option<String>,
    pub share_percent: u8,
}

/// Aggregated track listening statistic for Local Recap.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TopTrackStat {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub play_count: u64,
    pub total_secs: u64,
    pub last_played_at: Option<String>,
    pub share_percent: u8,
}

/// Single recent play item shown in the Recap Studio listening timeline.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RecentPlayStat {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub played_at: String,
    pub duration_secs: u64,
}

/// Always-On Local Recap report computed from SQLite `listening_history`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RecapReport {
    pub period: RecapPeriod,
    pub total_plays: u64,
    pub total_secs: u64,
    pub unique_tracks: u64,
    pub unique_artists: u64,
    pub current_streak_days: u32,
    pub longest_streak_days: u32,
    pub active_days_count: u32,
    pub avg_daily_mins: u64,
    pub peak_hour: Option<u8>,
    pub peak_weekday: Option<u8>,
    pub discovery_percent: u8,
    pub listening_persona: String,
    pub top_artists: Vec<TopArtistStat>,
    pub top_tracks: Vec<TopTrackStat>,
    pub recent_plays: Vec<RecentPlayStat>,
    /// Number of plays per local hour (0..=23).
    pub hour_distribution: [u32; 24],
    /// Number of plays per local weekday (0 = Mon .. 6 = Sun).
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

/// Source played when a Wake-Up Alarm fires.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlarmSourceKind {
    /// Plays a chosen YouTube Music playlist (`source_id` = playlist browse ID).
    #[default]
    Playlist,
    /// Searches YouTube Music for `source_id` (song/artist/mood query) and starts song radio.
    SearchRadio,
    /// Resumes or starts the current Up Next queue.
    CurrentQueue,
}

impl AlarmSourceKind {
    pub const ALL: [AlarmSourceKind; 3] = [
        AlarmSourceKind::Playlist,
        AlarmSourceKind::SearchRadio,
        AlarmSourceKind::CurrentQueue,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AlarmSourceKind::Playlist => "Playlist",
            AlarmSourceKind::SearchRadio => "Station / Search",
            AlarmSourceKind::CurrentQueue => "Current Queue",
        }
    }

    pub fn as_db_str(self) -> &'static str {
        match self {
            AlarmSourceKind::Playlist => "playlist",
            AlarmSourceKind::SearchRadio => "search_radio",
            AlarmSourceKind::CurrentQueue => "current_queue",
        }
    }

    pub fn from_db_str(s: &str) -> Self {
        match s {
            "search_radio" => AlarmSourceKind::SearchRadio,
            "current_queue" => AlarmSourceKind::CurrentQueue,
            _ => AlarmSourceKind::Playlist,
        }
    }
}

/// Persistent Wake-Up Alarm that starts chosen music at a local time with smooth volume fade-in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WakeAlarm {
    pub id: i64,
    pub label: String,
    pub enabled: bool,
    /// Local 24-hour clock hour (`0..=23`).
    pub hour: u8,
    /// Local clock minute (`0..=59`).
    pub minute: u8,
    /// Weekday repeat bitmask: bit 0 = Mon, bit 1 = Tue, ..., bit 6 = Sun (`0` = one-shot).
    pub days_mask: u8,
    pub source_kind: AlarmSourceKind,
    /// Playlist browse ID (`VL...`), search query, or empty for current queue.
    pub source_id: String,
    /// Human-readable display title for the chosen playlist/station.
    pub source_title: String,
    /// Smooth volume fade-in ramp duration in seconds (`5..=300`).
    pub fade_in_secs: u16,
    /// Target peak playback volume (`0.10..=1.0`).
    pub target_volume: f32,
    pub shuffle: bool,
}

impl Default for WakeAlarm {
    fn default() -> Self {
        Self {
            id: 0,
            label: "Morning Wake-Up".to_string(),
            enabled: true,
            hour: 7,
            minute: 0,
            days_mask: 0b001_1111, // Mon–Fri
            source_kind: AlarmSourceKind::SearchRadio,
            source_id: "Morning Chill Acoustic".to_string(),
            source_title: "Morning Chill Acoustic".to_string(),
            fade_in_secs: 45,
            target_volume: 0.80,
            shuffle: true,
        }
    }
}

impl WakeAlarm {
    /// Formats `HH:MM` in 24-hour local time.
    pub fn time_string(&self) -> String {
        format!("{:02}:{:02}", self.hour.min(23), self.minute.min(59))
    }

    /// Returns `true` if this enabled alarm should fire at `(hour, minute, weekday_mon0)`.
    /// `weekday_mon0` is `0` for Monday through `6` for Sunday.
    pub fn matches_local_time(&self, hour: u8, minute: u8, weekday_mon0: u8) -> bool {
        if !self.enabled || self.hour != hour || self.minute != minute {
            return false;
        }
        if self.days_mask == 0 {
            true
        } else {
            (self.days_mask & (1u8 << (weekday_mon0 % 7))) != 0
        }
    }

    /// Human-readable summary of repeat days (`Every day`, `Weekdays`, `Weekends`, `Once`, or day list).
    pub fn days_summary(&self) -> String {
        match self.days_mask & 0x7F {
            0 => "Once".to_string(),
            0x7F => "Every day".to_string(),
            0b001_1111 => "Weekdays".to_string(),
            0b110_0000 => "Weekends".to_string(),
            mask => {
                const NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
                NAMES
                    .iter()
                    .enumerate()
                    .filter_map(|(i, name)| ((mask & (1 << i)) != 0).then_some(*name))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        }
    }
}

/// Live UI banner state while a Wake-Up Alarm is actively fading in or snoozed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActiveAlarmState {
    pub alarm_id: i64,
    pub label: String,
    pub source_title: String,
    pub fade_progress: f32,
    pub snoozed_until_label: Option<String>,
}

/// Supported network casting protocols for speakers and TVs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CastProtocol {
    Chromecast,
    Dlna,
    AirPlay,
}

impl CastProtocol {
    pub fn label(self) -> &'static str {
        match self {
            CastProtocol::Chromecast => "Chromecast",
            CastProtocol::Dlna => "DLNA / UPnP",
            CastProtocol::AirPlay => "AirPlay",
        }
    }
}

/// A speaker, AVR, or TV discovered on the local Wi-Fi network.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CastDevice {
    pub id: String,
    pub name: String,
    pub model: Option<String>,
    pub protocol: CastProtocol,
    pub host: String,
    pub port: u16,
    /// Protocol-specific endpoint (e.g., UPnP `AVTransport` SOAP control URL).
    pub control_url: Option<String>,
    /// Optional UPnP `RenderingControl` SOAP URL for volume/mute.
    pub rendering_control_url: Option<String>,
}

/// Live casting discovery and controller state pushed from `gt-cast` to the desktop UI.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CastState {
    pub scanning: bool,
    pub devices: Vec<CastDevice>,
    pub active_device: Option<CastDevice>,
    pub is_playing: bool,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub volume: f32,
    pub muted: bool,
    pub status_note: Option<String>,
}
