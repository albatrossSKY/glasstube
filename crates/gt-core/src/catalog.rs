use serde::{Deserialize, Serialize};

/// Dominant primary and secondary RGB colors extracted from album/artist artwork.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DynamicPalette {
    pub primary: [f32; 3],
    pub secondary: [f32; 3],
}

/// Decoded RGBA artwork ready for upload into `rust-glass` GPU textures.
#[derive(Clone)]
pub struct ArtworkPayload {
    pub url: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub palette: DynamicPalette,
}

impl std::fmt::Debug for ArtworkPayload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ArtworkPayload")
            .field("url", &self.url)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("palette", &self.palette)
            .finish()
    }
}

/// Semantic kind of a YouTube Music item returned by InnerTube feeds and search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MediaKind {
    #[default]
    Song,
    Video,
    Album,
    Artist,
    Playlist,
    Podcast,
    Episode,
    MoodGenre,
}

impl MediaKind {
    pub fn label(self) -> &'static str {
        match self {
            MediaKind::Song => "Song",
            MediaKind::Video => "Video",
            MediaKind::Album => "Album",
            MediaKind::Artist => "Artist",
            MediaKind::Playlist => "Playlist",
            MediaKind::Podcast => "Podcast",
            MediaKind::Episode => "Episode",
            MediaKind::MoodGenre => "Mood & Genre",
        }
    }

    pub fn is_playable(self) -> bool {
        matches!(
            self,
            MediaKind::Song | MediaKind::Video | MediaKind::Episode
        )
    }
}

/// Like / Dislike / Neutral rating synced with YouTube Music.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum LikeRating {
    Like,
    Dislike,
    #[default]
    Indifferent,
}

/// Privacy visibility for newly created YouTube Music playlists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum PlaylistPrivacy {
    #[default]
    Private,
    Unlisted,
    Public,
}

impl PlaylistPrivacy {
    pub const ALL: [PlaylistPrivacy; 3] = [
        PlaylistPrivacy::Private,
        PlaylistPrivacy::Unlisted,
        PlaylistPrivacy::Public,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PlaylistPrivacy::Private => "Private",
            PlaylistPrivacy::Unlisted => "Unlisted",
            PlaylistPrivacy::Public => "Public",
        }
    }

    pub fn api_value(self) -> &'static str {
        match self {
            PlaylistPrivacy::Private => "PRIVATE",
            PlaylistPrivacy::Unlisted => "UNLISTED",
            PlaylistPrivacy::Public => "PUBLIC",
        }
    }
}

/// Unified catalog entity representing a song, video, album, artist, playlist, or podcast item.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaItem {
    pub kind: MediaKind,
    pub title: String,
    pub subtitle: String,
    /// Video ID for playable tracks/videos/episodes.
    pub video_id: Option<String>,
    /// Browse ID for navigable albums (`MPREb_...`), artists (`UC...`), playlists (`VL...`), or moods.
    pub browse_id: Option<String>,
    /// Optional browse params (e.g. for Mood & Genre chips/tiles).
    pub browse_params: Option<String>,
    /// Playlist ID (without `VL` prefix) for watch-playlist / queue actions.
    pub playlist_id: Option<String>,
    /// Set-video ID inside a user playlist (required for remove & drag-reorder mutations).
    pub set_video_id: Option<String>,
    pub thumbnail_url: Option<String>,
    pub duration_text: Option<String>,
    pub is_explicit: bool,
    pub like_rating: LikeRating,
    /// Optional InnerTube feedback token to add/remove from Library.
    pub library_add_token: Option<String>,
    pub library_remove_token: Option<String>,
    /// Optional browse ID (`UC...`) for direct artist page navigation from track rows/tiles.
    #[serde(default)]
    pub artist_browse_id: Option<String>,
    /// Optional browse ID (`MPREb_...`) for direct album page navigation from track rows/tiles.
    #[serde(default)]
    pub album_browse_id: Option<String>,
}

impl MediaItem {
    /// Returns a stable key suitable for UI list widget IDs.
    pub fn stable_key(&self) -> String {
        if let Some(sv) = &self.set_video_id {
            return format!("sv:{sv}");
        }
        if let Some(vid) = &self.video_id {
            return format!("v:{vid}");
        }
        if let Some(bid) = &self.browse_id {
            return format!("b:{bid}");
        }
        format!("t:{}:{}", self.title, self.subtitle)
    }

    /// Splits a YouTube Music subtitle (e.g. `"Finch • 94K plays • Back To Oblivion"`) into
    /// `(primary_artist, album_and_meta)` prioritizing the album name ahead of play counts.
    pub fn split_artist_and_meta(&self) -> (String, String) {
        let mut parts: Vec<&str> = self
            .subtitle
            .split(['•', '·'])
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();

        // Strip redundant leading kind tokens like "Song", "Video", "Episode" when followed by artist.
        if parts.len() > 1 {
            let first_lower = parts[0].to_ascii_lowercase();
            if matches!(
                first_lower.as_str(),
                "song" | "video" | "episode" | "single" | "ep"
            ) {
                parts.remove(0);
            }
        }

        if parts.is_empty() {
            return (self.kind.label().to_string(), String::new());
        }

        let artist = parts.remove(0).to_string();
        if parts.is_empty() {
            return (artist, String::new());
        }

        // Order non-play-count segments (Album name / year) before play/view counts so the album
        // stays visible without getting truncated behind "152K plays".
        let mut albums_or_other = Vec::new();
        let mut plays = Vec::new();
        for p in parts {
            let lower = p.to_ascii_lowercase();
            if lower.contains("play") || lower.contains("view") || lower.contains("listener") {
                plays.push(p);
            } else {
                albums_or_other.push(p);
            }
        }
        albums_or_other.extend(plays);
        (artist, albums_or_other.join(" · "))
    }
}

/// Visual layout hint for a shelf returned by YouTube Music.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ShelfLayout {
    /// Horizontal scrolling card carousel (albums, mixes, artists, playlists).
    #[default]
    Carousel,
    /// Vertical list of track rows (Quick Picks, Search results, Library songs).
    List,
    /// Multi-column grid (Library playlists/albums, Moods & Genres).
    Grid,
}

/// A titled section of items on Home, Explore, Search, Library, or Detail pages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shelf {
    pub title: String,
    pub strapline: Option<String>,
    pub layout: ShelfLayout,
    pub items: Vec<MediaItem>,
    pub more_browse_id: Option<String>,
    pub more_browse_params: Option<String>,
}

/// Interactive filter chip on Home/Explore (e.g. "Energize", "Focus", "Relax", "Workout").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoodChip {
    pub label: String,
    pub browse_id: String,
    pub params: Option<String>,
    pub is_selected: bool,
}

/// Paginated feed page used by Home, Explore, and Library tabs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedPage {
    pub chips: Vec<MoodChip>,
    pub shelves: Vec<Shelf>,
    pub continuation: Option<String>,
}

/// Header metadata for Album, Playlist, Artist, or Podcast detail pages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetailHeader {
    pub kind: MediaKind,
    pub title: String,
    pub subtitle: String,
    pub second_subtitle: Option<String>,
    pub description: Option<String>,
    pub thumbnail_url: Option<String>,
    pub play_playlist_id: Option<String>,
    pub channel_id: Option<String>,
    pub is_subscribed: Option<bool>,
    pub is_editable_playlist: bool,
}

/// Full detail page for an Album, Playlist, Artist, or Podcast.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetailPage {
    pub browse_id: String,
    pub header: DetailHeader,
    pub tracks: Vec<MediaItem>,
    pub shelves: Vec<Shelf>,
    pub continuation: Option<String>,
}

/// Search category filter tabs matching YouTube Music `WEB_REMIX`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SearchFilter {
    #[default]
    All,
    Songs,
    Videos,
    Albums,
    Artists,
    CommunityPlaylists,
    FeaturedPlaylists,
    Podcasts,
}

impl SearchFilter {
    pub const ALL: [SearchFilter; 8] = [
        SearchFilter::All,
        SearchFilter::Songs,
        SearchFilter::Videos,
        SearchFilter::Albums,
        SearchFilter::Artists,
        SearchFilter::CommunityPlaylists,
        SearchFilter::FeaturedPlaylists,
        SearchFilter::Podcasts,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SearchFilter::All => "All",
            SearchFilter::Songs => "Songs",
            SearchFilter::Videos => "Videos",
            SearchFilter::Albums => "Albums",
            SearchFilter::Artists => "Artists",
            SearchFilter::CommunityPlaylists => "Playlists",
            SearchFilter::FeaturedPlaylists => "Featured",
            SearchFilter::Podcasts => "Podcasts",
        }
    }

    /// Official YouTube Music `WEB_REMIX` search `params` protobuf token for each filter.
    pub fn innertube_params(self) -> Option<&'static str> {
        match self {
            SearchFilter::All => None,
            SearchFilter::Songs => Some("EgWKAQIIAWoKEAkQBRAKEAMQBA%3D%3D"),
            SearchFilter::Videos => Some("EgWKAQIQAWoKEAkQChAFEAMQBA%3D%3D"),
            SearchFilter::Albums => Some("EgWKAQIYAWoKEAkQChAFEAMQBA%3D%3D"),
            SearchFilter::Artists => Some("EgWKAQIgAWoKEAkQChAFEAMQBA%3D%3D"),
            SearchFilter::CommunityPlaylists => Some("EgeKAQQoAEABagoQAxAEEAoQCRAF"),
            SearchFilter::FeaturedPlaylists => Some("EgeKAQQoADgBagwQDhAKEAMQBRAJEAQ%3D"),
            SearchFilter::Podcasts => Some("EgWKAQJQAWoIEBAQERADEBU%3D"),
        }
    }
}

/// Paginated search results page.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchPage {
    pub query: String,
    pub filter: SearchFilter,
    pub shelves: Vec<Shelf>,
    pub continuation: Option<String>,
}

/// Library tabs synced with the user's YouTube Music account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LibraryTab {
    #[default]
    Playlists,
    Songs,
    Albums,
    Artists,
    History,
}

impl LibraryTab {
    pub const ALL: [LibraryTab; 5] = [
        LibraryTab::Playlists,
        LibraryTab::Songs,
        LibraryTab::Albums,
        LibraryTab::Artists,
        LibraryTab::History,
    ];

    pub fn label(self) -> &'static str {
        match self {
            LibraryTab::Playlists => "Playlists",
            LibraryTab::Songs => "Songs",
            LibraryTab::Albums => "Albums",
            LibraryTab::Artists => "Artists",
            LibraryTab::History => "History",
        }
    }

    pub fn browse_id(self) -> &'static str {
        match self {
            LibraryTab::Playlists => "FEmusic_liked_playlists",
            LibraryTab::Songs => "FEmusic_liked_videos",
            LibraryTab::Albums => "FEmusic_liked_albums",
            LibraryTab::Artists => "FEmusic_library_corpus_artists",
            LibraryTab::History => "FEmusic_history",
        }
    }
}

/// A raw parsed source track extracted from Spotify, Apple Music, CSV, M3U, or plain-text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportTrackSource {
    pub title: String,
    pub artist: String,
}

/// One row inside the interactive Playlist Importer match preview table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImportMatchRow {
    pub source_title: String,
    pub source_artist: String,
    pub matched: Option<MediaItem>,
    /// Normalized fuzzy match score (`0.0..=1.0`).
    pub confidence: f32,
    pub selected: bool,
}

/// Complete match preview returned by the Spotify / Apple Music / Text playlist importer.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ImportPreviewState {
    pub playlist_title: String,
    pub source_label: String,
    pub rows: Vec<ImportMatchRow>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_artist_and_prioritizes_album_over_play_count() {
        let item = MediaItem {
            kind: MediaKind::Song,
            title: "New Wave".into(),
            subtitle: "Finch • 94K plays • Back To Oblivion".into(),
            ..Default::default()
        };
        let (artist, meta) = item.split_artist_and_meta();
        assert_eq!(artist, "Finch");
        assert_eq!(meta, "Back To Oblivion · 94K plays");

        let prefixed = MediaItem {
            kind: MediaKind::Song,
            title: "Disarm".into(),
            subtitle: "Song • Smashing Pumpkins • Siamese Dream".into(),
            ..Default::default()
        };
        let (a2, m2) = prefixed.split_artist_and_meta();
        assert_eq!(a2, "Smashing Pumpkins");
        assert_eq!(m2, "Siamese Dream");
    }
}
