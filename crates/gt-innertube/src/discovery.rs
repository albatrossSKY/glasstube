use std::collections::HashSet;
use std::sync::Arc;

use gt_core::{
    DISCOVERY_GENRES, DiscoveryHubData, DiscoveryPlaylist, DiscoveryTrack, GenreExplorationResult,
    LocalDiscoveryProfile, MediaItem, MediaKind, SearchFilter, SimilarArtistPick,
};
use tokio::sync::Semaphore;

use crate::InnerTubeClient;
use crate::radar::extract_release_year;

fn is_release_shelf_title(title: &str) -> bool {
    let l = title.trim().to_ascii_lowercase();
    l.contains("album")
        || l.contains("single")
        || l.contains("ep")
        || l.contains("release")
        || l.contains("latest")
}

fn is_similar_artist_shelf_title(title: &str) -> bool {
    let l = title.trim().to_ascii_lowercase();
    l.contains("fans might also like")
        || l.contains("similar")
        || l.contains("related artist")
        || l.contains("you might also like")
}

/// Builds the full local-first + online-augmented Music Discovery Engine payload.
/// Local SQLite results (`forgotten_favorites`, `unheard_in_years`, `local_playlists`) are always
/// preserved even when offline or guest; online InnerTube queries enrich with Similar Artists,
/// Recently Released Albums, and Listening-History Watch Radio Recommendations.
pub async fn build_discovery_hub(
    innertube: Arc<InnerTubeClient>,
    local_profile: LocalDiscoveryProfile,
    subscribed_artists: Vec<(String, Option<String>)>,
    recent_video_ids: HashSet<String>,
) -> DiscoveryHubData {
    // 1. Collect up to 6 seed artists (prioritizing local SQLite favorites + subscribed artists).
    let mut seeds: Vec<(String, Option<String>)> = Vec::new();
    let mut known_artists: HashSet<String> = HashSet::new();

    for name in &local_profile.favorite_artists {
        let k = name.trim().to_ascii_lowercase();
        if !k.is_empty() {
            known_artists.insert(k);
        }
    }
    for (name, _) in &subscribed_artists {
        let k = name.trim().to_ascii_lowercase();
        if !k.is_empty() {
            known_artists.insert(k);
        }
    }

    let mut seed_seen: HashSet<String> = HashSet::new();
    // Prefer subscribed artists that already have a UC channel browse_id AND appear in local favorites
    for (name, bid) in &subscribed_artists {
        let k = name.trim().to_ascii_lowercase();
        if !k.is_empty() && seed_seen.insert(k) {
            seeds.push((name.trim().to_string(), bid.clone()));
            if seeds.len() >= 4 {
                break;
            }
        }
    }
    for name in &local_profile.favorite_artists {
        if seeds.len() >= 6 {
            break;
        }
        let k = name.trim().to_ascii_lowercase();
        if !k.is_empty() && seed_seen.insert(k) {
            seeds.push((name.trim().to_string(), None));
        }
    }

    // 2. Query artist detail pages concurrently for BOTH Similar Artists and Recent Releases!
    let sem = Arc::new(Semaphore::new(3));
    let mut artist_handles = Vec::with_capacity(seeds.len());

    for (artist_name, maybe_bid) in seeds {
        let permit_sem = Arc::clone(&sem);
        let api = Arc::clone(&innertube);
        artist_handles.push(tokio::spawn(async move {
            let _permit = permit_sem.acquire_owned().await;
            let browse_id = match maybe_bid {
                Some(b) if !b.is_empty() => b,
                _ => {
                    let Ok(search) = api.search(&artist_name, SearchFilter::Artists, None).await
                    else {
                        return (Vec::new(), Vec::new());
                    };
                    let found = search
                        .shelves
                        .into_iter()
                        .flat_map(|s| s.items)
                        .find_map(|it| it.browse_id.filter(|b| b.starts_with("UC")));
                    match found {
                        Some(b) => b,
                        None => return (Vec::new(), Vec::new()),
                    }
                }
            };

            let Ok(detail) = api.browse_detail(&browse_id, None, None).await else {
                return (Vec::new(), Vec::new());
            };
            let display_artist = if detail.header.title.trim().is_empty() {
                artist_name
            } else {
                detail.header.title
            };

            let mut similar: Vec<SimilarArtistPick> = Vec::new();
            let mut releases: Vec<(u32, MediaItem)> = Vec::new();

            for shelf in detail.shelves {
                if is_similar_artist_shelf_title(&shelf.title) {
                    for mut item in shelf.items.into_iter().take(6) {
                        if item.kind == MediaKind::Artist
                            || item
                                .browse_id
                                .as_deref()
                                .is_some_and(|b| b.starts_with("UC"))
                        {
                            item.kind = MediaKind::Artist;
                            similar.push(SimilarArtistPick {
                                similarity_note: format!("Similar to {display_artist}"),
                                based_on_artist: display_artist.clone(),
                                artist: item,
                            });
                        }
                    }
                } else if is_release_shelf_title(&shelf.title) {
                    for mut item in shelf.items.into_iter().take(5) {
                        if !matches!(item.kind, MediaKind::Album | MediaKind::Song) {
                            continue;
                        }
                        if !item
                            .subtitle
                            .to_ascii_lowercase()
                            .contains(&display_artist.to_ascii_lowercase())
                        {
                            if item.subtitle.is_empty() {
                                item.subtitle = display_artist.clone();
                            } else {
                                item.subtitle = format!("{display_artist} • {}", item.subtitle);
                            }
                        }
                        if item.artist_browse_id.is_none() {
                            item.artist_browse_id = Some(browse_id.clone());
                        }
                        let year = extract_release_year(&item.subtitle).unwrap_or(0);
                        releases.push((year, item));
                    }
                }
            }

            (similar, releases)
        }));
    }

    // 3. Listening-history Watch Radio seeds (up to 3 diverse tracks: top favorites + 1 forgotten favorite)
    let mut radio_seeds: Vec<(String, String)> = Vec::new();
    let mut seed_vid_seen: HashSet<String> = HashSet::new();
    for t in local_profile.seed_tracks.iter().take(2) {
        if let Some(vid) = t.item.video_id.clone()
            && !vid.starts_with("local:")
            && seed_vid_seen.insert(vid.clone())
        {
            radio_seeds.push((vid, t.item.title.clone()));
        }
    }
    if let Some(ff) = local_profile.forgotten_favorites.iter().find(|t| {
        t.item
            .video_id
            .as_deref()
            .is_some_and(|v| !v.starts_with("local:"))
    }) && let Some(vid) = ff.item.video_id.clone()
        && seed_vid_seen.insert(vid.clone())
    {
        radio_seeds.push((vid, ff.item.title.clone()));
    }

    let mut radio_handles = Vec::with_capacity(radio_seeds.len());
    for (seed_vid, seed_title) in radio_seeds {
        let permit_sem = Arc::clone(&sem);
        let api = Arc::clone(&innertube);
        radio_handles.push(tokio::spawn(async move {
            let _permit = permit_sem.acquire_owned().await;
            let Ok(wp) = api
                .get_watch_playlist(Some(&seed_vid), None, None, None)
                .await
            else {
                return Vec::new();
            };
            wp.tracks
                .into_iter()
                .filter(|it| it.video_id.as_deref() != Some(seed_vid.as_str()))
                .take(10)
                .map(|item| DiscoveryTrack {
                    item,
                    reason: format!("Because you listen to {seed_title}"),
                    play_count: 0,
                    days_since_played: None,
                    is_local_first: false,
                })
                .collect::<Vec<_>>()
        }));
    }

    // Collect Similar Artists & Recent Releases
    let mut raw_similar: Vec<SimilarArtistPick> = Vec::new();
    let mut raw_releases: Vec<(u32, MediaItem)> = Vec::new();
    for h in artist_handles {
        if let Ok((sim, rel)) = h.await {
            raw_similar.extend(sim);
            raw_releases.extend(rel);
        }
    }

    let mut similar_artists: Vec<SimilarArtistPick> = Vec::new();
    let mut seen_similar: HashSet<String> = HashSet::new();
    for pick in raw_similar {
        let name_key = pick.artist.title.trim().to_ascii_lowercase();
        if name_key.is_empty() || known_artists.contains(&name_key) {
            continue;
        }
        let dedup = pick
            .artist
            .browse_id
            .clone()
            .unwrap_or_else(|| name_key.clone());
        if seen_similar.insert(dedup) {
            similar_artists.push(pick);
            if similar_artists.len() >= 18 {
                break;
            }
        }
    }

    raw_releases.sort_by_key(|b| std::cmp::Reverse(b.0));
    let mut recent_albums: Vec<MediaItem> = Vec::new();
    let mut seen_releases: HashSet<String> = HashSet::new();
    for (_, item) in raw_releases {
        let key = item
            .browse_id
            .clone()
            .or_else(|| item.video_id.clone())
            .unwrap_or_else(|| format!("{}|{}", item.title, item.subtitle));
        if seen_releases.insert(key) {
            recent_albums.push(item);
            if recent_albums.len() >= 20 {
                break;
            }
        }
    }

    // Collect Listening-History Radio Recommendations (filtering out recently spun tracks)
    let mut history_recommendations: Vec<DiscoveryTrack> = Vec::new();
    let mut seen_rec_vids: HashSet<String> = recent_video_ids;
    for h in radio_handles {
        if let Ok(list) = h.await {
            for rec in list {
                let Some(vid) = rec.item.video_id.clone() else {
                    continue;
                };
                if seen_rec_vids.insert(vid) {
                    history_recommendations.push(rec);
                    if history_recommendations.len() >= 20 {
                        break;
                    }
                }
            }
        }
    }

    // Assemble combined Discovery Playlists (Local-First mixes first, then Hybrid Radar Mix!)
    let mut discovery_playlists = local_profile.local_playlists.clone();
    if history_recommendations.len() >= 3 {
        discovery_playlists.push(DiscoveryPlaylist {
            id: "hybrid_history_radar".to_string(),
            title: "Listening-History Radar".to_string(),
            subtitle: format!(
                "{} fresh picks seeded from your local SQLite taste profile",
                history_recommendations.len()
            ),
            badge: "Hybrid Radio".to_string(),
            is_local_first: false,
            tracks: history_recommendations
                .iter()
                .map(|r| r.item.clone())
                .collect(),
        });
    }

    let online_enriched = !similar_artists.is_empty()
        || !recent_albums.is_empty()
        || !history_recommendations.is_empty();

    let last_updated_label = "Just now".to_string();

    DiscoveryHubData {
        local_profile,
        similar_artists,
        recent_albums,
        history_recommendations,
        discovery_playlists,
        online_enriched,
        last_updated_label,
    }
}

/// Queries YouTube Music for fresh albums & tracks in a curated genre.
pub async fn explore_genre_catalog(
    innertube: Arc<InnerTubeClient>,
    genre_label: &str,
) -> GenreExplorationResult {
    let query = DISCOVERY_GENRES
        .iter()
        .find(|(label, _)| label.eq_ignore_ascii_case(genre_label))
        .map(|(_, q)| *q)
        .unwrap_or(genre_label);

    let (albums_res, songs_res) = tokio::join!(
        innertube.search(query, SearchFilter::Albums, None),
        innertube.search(query, SearchFilter::Songs, None),
    );

    let mut albums = Vec::new();
    let mut seen_albums = HashSet::new();
    if let Ok(page) = albums_res {
        for item in page.shelves.into_iter().flat_map(|s| s.items) {
            let key = item
                .browse_id
                .clone()
                .unwrap_or_else(|| format!("{}|{}", item.title, item.subtitle));
            if seen_albums.insert(key) {
                albums.push(item);
                if albums.len() >= 12 {
                    break;
                }
            }
        }
    }

    let mut tracks = Vec::new();
    let mut seen_tracks = HashSet::new();
    if let Ok(page) = songs_res {
        for item in page.shelves.into_iter().flat_map(|s| s.items) {
            if let Some(vid) = item.video_id.clone()
                && seen_tracks.insert(vid)
            {
                tracks.push(item);
                if tracks.len() >= 16 {
                    break;
                }
            }
        }
    }

    GenreExplorationResult {
        genre: genre_label.to_string(),
        albums,
        tracks,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_similar_artist_and_release_shelves() {
        assert!(is_similar_artist_shelf_title("Fans might also like"));
        assert!(is_similar_artist_shelf_title("Similar Artists"));
        assert!(!is_similar_artist_shelf_title("Top songs"));
        assert!(is_release_shelf_title("Albums"));
        assert!(is_release_shelf_title("Singles & EPs"));
    }
}
