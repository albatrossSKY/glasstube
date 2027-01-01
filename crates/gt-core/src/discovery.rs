use serde::{Deserialize, Serialize};

use crate::MediaItem;

/// Curated genres for interactive Genre Exploration inside the Music Discovery Engine.
pub const DISCOVERY_GENRES: &[(&str, &str)] = &[
    ("Indie & Alt", "indie alternative rock new releases"),
    ("Electronic", "electronic house melodic techno"),
    ("Synthwave", "synthwave retrowave outrun"),
    ("Lo-Fi & Chill", "lofi chillhop instrumental beats"),
    ("Rock", "rock modern classic alternative"),
    ("Hip-Hop", "hip hop rap instrumental"),
    ("Jazz", "modern jazz nu jazz fusion"),
    ("R&B & Soul", "r&b neo soul"),
    ("Metal", "progressive metal post metal"),
    ("Ambient", "ambient atmospheric downtempo"),
    ("Funk & Disco", "funk nu disco groove"),
    ("Acoustic & Folk", "indie folk acoustic singer songwriter"),
    ("Classical", "modern classical cinematic piano"),
    ("Punk", "post punk indie punk"),
];

/// A recommended or rediscovered track enriched with local-first provenance metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiscoveryTrack {
    pub item: MediaItem,
    /// Human-readable rationale (e.g. `"Last played 94 days ago · 12 plays"` or `"Based on Midnight City"`).
    pub reason: String,
    pub play_count: u64,
    pub days_since_played: Option<u64>,
    /// `true` when computed purely from local SQLite history or local Hi-Res files.
    pub is_local_first: bool,
}

/// An artist recommended because of similarity to one of the user's top favorite artists.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SimilarArtistPick {
    pub artist: MediaItem,
    pub based_on_artist: String,
    pub similarity_note: String,
}

/// An auto-generated discovery playlist / mix (either 100% local SQLite or hybrid online-enriched).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiscoveryPlaylist {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    /// Short badge label such as `"Local SQLite"`, `"Time Capsule"`, or `"Hybrid Radio"`.
    pub badge: String,
    pub is_local_first: bool,
    pub tracks: Vec<MediaItem>,
}

/// Local-first discovery profile computed directly from SQLite `listening_history` and `local_tracks`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct LocalDiscoveryProfile {
    pub total_history_plays: u64,
    pub unique_artists_count: u64,
    pub unique_tracks_count: u64,
    pub local_library_count: usize,
    /// Top artists ranked by local play count + listening time.
    pub favorite_artists: Vec<String>,
    /// Top seed tracks used for Watch Radio history recommendations.
    pub seed_tracks: Vec<DiscoveryTrack>,
    /// Frequently played favorites that haven't been spun recently.
    pub forgotten_favorites: Vec<DiscoveryTrack>,
    /// Deepest dormant tracks (haven't heard in a year+ or oldest in history + unplayed local gems).
    pub unheard_in_years: Vec<DiscoveryTrack>,
    /// Instant local-first playable discovery playlists built from SQLite + local library.
    pub local_playlists: Vec<DiscoveryPlaylist>,
}

/// Live state for interactive Genre Exploration inside the Discovery Engine.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct GenreExplorationResult {
    pub genre: String,
    pub albums: Vec<MediaItem>,
    pub tracks: Vec<MediaItem>,
}

/// Complete Music Discovery Engine hub payload delivered to the UI.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct DiscoveryHubData {
    pub local_profile: LocalDiscoveryProfile,
    /// Fresh artists similar to the user's top local & subscribed favorites.
    pub similar_artists: Vec<SimilarArtistPick>,
    /// Recently released albums, singles, and EPs from favorite & similar artists.
    pub recent_albums: Vec<MediaItem>,
    /// Personalized tracks seeded from local SQLite listening history via Watch Radio.
    pub history_recommendations: Vec<DiscoveryTrack>,
    /// Combined discovery mixes (local-first mixes + hybrid online discovery mixes).
    pub discovery_playlists: Vec<DiscoveryPlaylist>,
    pub online_enriched: bool,
    pub last_updated_label: String,
}
