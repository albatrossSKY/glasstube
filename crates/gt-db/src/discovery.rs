use std::collections::{HashMap, HashSet};

use anyhow::Result;
use chrono::{DateTime, Utc};
use gt_core::{
    DiscoveryHubData, DiscoveryPlaylist, DiscoveryTrack, LocalDiscoveryProfile, MediaItem,
    MediaKind,
};
use sqlx::Row;

use crate::Database;

struct TrackHistoryAgg {
    video_id: String,
    title: String,
    artist: String,
    duration_ms: Option<i64>,
    play_count: u64,
    last_played_at: DateTime<Utc>,
}

fn clean_primary_artist(raw: &str) -> String {
    raw.split(['•', '·'])
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("song"))
        .unwrap_or("Unknown Artist")
        .to_string()
}

fn format_dormancy_age(days: u64) -> String {
    if days >= 730 {
        format!("{} years ago", days / 365)
    } else if days >= 365 {
        "over a year ago".to_string()
    } else if days >= 60 {
        format!("{} months ago", days / 30)
    } else if days >= 30 {
        "a month ago".to_string()
    } else if days >= 7 {
        format!("{} weeks ago", days / 7)
    } else if days >= 1 {
        format!("{days}d ago")
    } else {
        "today".to_string()
    }
}

fn track_thumbnail_url(video_id: &str) -> Option<String> {
    if video_id.starts_with("local:") || video_id.is_empty() {
        None
    } else {
        Some(format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg"))
    }
}

fn format_duration_text(duration_ms: Option<i64>) -> Option<String> {
    let ms = duration_ms?;
    if ms <= 0 {
        return None;
    }
    let total_secs = ms / 1000;
    Some(format!("{}:{:02}", total_secs / 60, total_secs % 60))
}

fn make_history_media_item(agg: &TrackHistoryAgg) -> MediaItem {
    MediaItem {
        kind: MediaKind::Song,
        title: agg.title.clone(),
        subtitle: agg.artist.clone(),
        thumbnail_url: track_thumbnail_url(&agg.video_id),
        video_id: Some(agg.video_id.clone()),
        duration_text: format_duration_text(agg.duration_ms),
        ..Default::default()
    }
}

impl Database {
    /// Computes the local-first Music Discovery profile purely from SQLite `listening_history`
    /// and indexed `local_tracks` (zero external network calls required).
    pub async fn compute_local_discovery(&self) -> Result<LocalDiscoveryProfile> {
        let rows = sqlx::query(
            "SELECT video_id, title, artist, duration_ms, played_ms, played_at
             FROM listening_history
             ORDER BY played_at ASC",
        )
        .fetch_all(&self.pool)
        .await?;

        let now = Utc::now();
        let mut total_history_plays: u64 = 0;
        let mut artist_scores: HashMap<String, (String, u64, u64)> = HashMap::new();
        let mut track_map: HashMap<String, TrackHistoryAgg> = HashMap::new();
        let mut recent_order: Vec<String> = Vec::new();

        for r in rows {
            let video_id: String = r.get(0);
            let title: String = r.get(1);
            let raw_artist: String = r.get(2);
            let duration_ms: Option<i64> = r.get(3);
            let played_ms: i64 = r.get(4);
            let played_at_str: String = r.get(5);

            if video_id.trim().is_empty() || title.trim().is_empty() {
                continue;
            }
            let artist = clean_primary_artist(&raw_artist);
            let artist_key = artist.to_ascii_lowercase();
            let dt = DateTime::parse_from_rfc3339(&played_at_str)
                .map(|d| d.with_timezone(&Utc))
                .unwrap_or(now);

            total_history_plays += 1;
            recent_order.push(video_id.clone());

            let secs = (played_ms.max(0) as u64) / 1000;
            let a = artist_scores
                .entry(artist_key)
                .or_insert_with(|| (artist.clone(), 0, 0));
            a.1 += 1;
            a.2 += secs;

            let entry = track_map
                .entry(video_id.clone())
                .or_insert_with(|| TrackHistoryAgg {
                    video_id: video_id.clone(),
                    title: title.clone(),
                    artist: artist.clone(),
                    duration_ms,
                    play_count: 0,
                    last_played_at: dt,
                });
            entry.play_count += 1;
            if dt >= entry.last_played_at {
                entry.last_played_at = dt;
                entry.title = title;
                entry.artist = artist;
                if duration_ms.is_some() {
                    entry.duration_ms = duration_ms;
                }
            }
        }

        // Most recently played tracks (last 4 distinct) — avoid immediately listing them as "forgotten".
        let mut ultra_recent: HashSet<String> = HashSet::new();
        for vid in recent_order.iter().rev() {
            ultra_recent.insert(vid.clone());
            if ultra_recent.len() >= 4 {
                break;
            }
        }

        // Top favorite artists
        let mut ranked_artists: Vec<(String, u64, u64)> = artist_scores.into_values().collect();
        ranked_artists.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)));
        let unique_artists_count = ranked_artists.len() as u64;
        let favorite_artists: Vec<String> = ranked_artists
            .into_iter()
            .filter(|(name, _, _)| !name.eq_ignore_ascii_case("unknown artist"))
            .take(12)
            .map(|(name, _, _)| name)
            .collect();

        let unique_tracks_count = track_map.len() as u64;
        let all_tracks: Vec<&TrackHistoryAgg> = track_map.values().collect();

        // Diverse top seed tracks for online Watch Radio recommendations (max 1 per artist)
        let mut by_popularity = all_tracks.clone();
        by_popularity.sort_by(|a, b| {
            b.play_count
                .cmp(&a.play_count)
                .then_with(|| b.last_played_at.cmp(&a.last_played_at))
        });
        let mut seed_tracks: Vec<DiscoveryTrack> = Vec::new();
        let mut seen_seed_artists: HashSet<String> = HashSet::new();
        for agg in &by_popularity {
            if agg.video_id.starts_with("local:") {
                continue;
            }
            let ak = agg.artist.to_ascii_lowercase();
            if seen_seed_artists.insert(ak) {
                let days = now
                    .signed_duration_since(agg.last_played_at)
                    .num_days()
                    .max(0) as u64;
                seed_tracks.push(DiscoveryTrack {
                    item: make_history_media_item(agg),
                    reason: format!("Top favorite · {} plays", agg.play_count),
                    play_count: agg.play_count,
                    days_since_played: Some(days),
                    is_local_first: true,
                });
                if seed_tracks.len() >= 6 {
                    break;
                }
            }
        }

        // 1. Forgotten Favorites: loved tracks (play_count >= 2) not heard in >= 30 days.
        //    Gracefully falls back to oldest dormant repeat tracks if history is newer than 30 days.
        let mut dormant_favs: Vec<(&TrackHistoryAgg, u64, f64)> = all_tracks
            .iter()
            .filter(|t| t.play_count >= 2)
            .filter_map(|t| {
                let days = now
                    .signed_duration_since(t.last_played_at)
                    .num_days()
                    .max(0) as u64;
                if days >= 30 {
                    let score = (t.play_count as f64) * ((days as f64) + 1.0).ln();
                    Some((*t, days, score))
                } else {
                    None
                }
            })
            .collect();
        dormant_favs.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));

        if dormant_favs.is_empty() {
            // Fallback for fresh installations: repeat favorites not in the last 4 plays (oldest first)
            dormant_favs = all_tracks
                .iter()
                .filter(|t| t.play_count >= 2 && !ultra_recent.contains(&t.video_id))
                .map(|t| {
                    let days = now
                        .signed_duration_since(t.last_played_at)
                        .num_days()
                        .max(0) as u64;
                    let age_secs = now
                        .signed_duration_since(t.last_played_at)
                        .num_seconds()
                        .max(0) as f64;
                    (*t, days, (t.play_count as f64) * (age_secs + 60.0).ln())
                })
                .collect();
            dormant_favs.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
        }

        // If still empty (e.g. only 1-play tracks or <=4 tracks), pull oldest repeat tracks regardless
        if dormant_favs.is_empty() {
            dormant_favs = all_tracks
                .iter()
                .filter(|t| t.play_count >= 2)
                .map(|t| {
                    let days = now
                        .signed_duration_since(t.last_played_at)
                        .num_days()
                        .max(0) as u64;
                    (*t, days, t.play_count as f64)
                })
                .collect();
            dormant_favs.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
        }

        let forgotten_favorites: Vec<DiscoveryTrack> = dormant_favs
            .into_iter()
            .take(15)
            .map(|(agg, days, _)| DiscoveryTrack {
                item: make_history_media_item(agg),
                reason: format!(
                    "Last played {} · {} plays",
                    format_dormancy_age(days),
                    agg.play_count
                ),
                play_count: agg.play_count,
                days_since_played: Some(days),
                is_local_first: true,
            })
            .collect();

        // 2. Tracks You Haven't Heard in Years (Time Capsule):
        //    Prioritizes tracks dormant >= 365 days, then oldest dormant history tracks, plus unplayed
        //    local Hi-Res files from `local_tracks`!
        let mut by_oldest: Vec<(&TrackHistoryAgg, u64)> = all_tracks
            .iter()
            .map(|t| {
                let days = now
                    .signed_duration_since(t.last_played_at)
                    .num_days()
                    .max(0) as u64;
                (*t, days)
            })
            .collect();
        by_oldest.sort_by_key(|a| a.0.last_played_at);

        let mut unheard_in_years: Vec<DiscoveryTrack> = Vec::new();
        let mut unheard_ids: HashSet<String> = HashSet::new();

        // First take true 365+ day dormant tracks
        for (agg, days) in by_oldest.iter().filter(|(_, d)| *d >= 365) {
            unheard_ids.insert(agg.video_id.clone());
            unheard_in_years.push(DiscoveryTrack {
                item: make_history_media_item(agg),
                reason: format!("Haven't heard in {}", format_dormancy_age(*days)),
                play_count: agg.play_count,
                days_since_played: Some(*days),
                is_local_first: true,
            });
            if unheard_in_years.len() >= 15 {
                break;
            }
        }

        // Complement with oldest dormant history tracks (excluding ultra-recent spins)
        if unheard_in_years.len() < 12 {
            for (agg, days) in &by_oldest {
                if unheard_ids.contains(&agg.video_id) || ultra_recent.contains(&agg.video_id) {
                    continue;
                }
                unheard_ids.insert(agg.video_id.clone());
                let reason = if *days >= 30 {
                    format!("Dormant · last heard {}", format_dormancy_age(*days))
                } else {
                    format!("Archived spin · {}", format_dormancy_age(*days))
                };
                unheard_in_years.push(DiscoveryTrack {
                    item: make_history_media_item(agg),
                    reason,
                    play_count: agg.play_count,
                    days_since_played: Some(*days),
                    is_local_first: true,
                });
                if unheard_in_years.len() >= 12 {
                    break;
                }
            }
        }

        // Local Hi-Res library unplayed gems!
        let local_tracks = self.list_local_tracks().await.unwrap_or_default();
        let local_library_count = local_tracks.len();
        let mut unplayed_local_items: Vec<MediaItem> = Vec::new();
        for lt in &local_tracks {
            let local_vid = format!("local:{}", lt.path);
            if !track_map.contains_key(&local_vid) {
                let subtitle = match lt.album.as_deref().filter(|a| !a.trim().is_empty()) {
                    Some(alb) => format!("{} • {alb}", lt.artist),
                    None => lt.artist.clone(),
                };
                let item = MediaItem {
                    kind: MediaKind::Song,
                    title: lt.title.clone(),
                    subtitle,
                    video_id: Some(local_vid.clone()),
                    duration_text: format_duration_text(Some(lt.duration_ms as i64)),
                    ..Default::default()
                };
                unplayed_local_items.push(item.clone());
                if unheard_in_years.len() < 15 && unheard_ids.insert(local_vid) {
                    let badge = if lt.is_lossless {
                        format!(
                            "Unplayed Local Hi-Res · {:.1} kHz",
                            lt.sample_rate_hz as f32 / 1000.0
                        )
                    } else {
                        "Unplayed Local Library Track".to_string()
                    };
                    unheard_in_years.push(DiscoveryTrack {
                        item,
                        reason: badge,
                        play_count: 0,
                        days_since_played: None,
                        is_local_first: true,
                    });
                }
            }
        }

        // 3. Local-First Auto-Generated Discovery Playlists
        let mut local_playlists: Vec<DiscoveryPlaylist> = Vec::new();

        if !forgotten_favorites.is_empty() {
            local_playlists.push(DiscoveryPlaylist {
                id: "local_forgotten_favorites".to_string(),
                title: "Forgotten Favorites".to_string(),
                subtitle: format!(
                    "{} beloved tracks waiting for a comeback",
                    forgotten_favorites.len()
                ),
                badge: "Local SQLite".to_string(),
                is_local_first: true,
                tracks: forgotten_favorites.iter().map(|d| d.item.clone()).collect(),
            });
        }

        if !unheard_in_years.is_empty() {
            local_playlists.push(DiscoveryPlaylist {
                id: "local_time_capsule".to_string(),
                title: "Time Capsule Mix".to_string(),
                subtitle: format!(
                    "{} long-unheard gems & archive rediscoveries",
                    unheard_in_years.len()
                ),
                badge: "Time Capsule".to_string(),
                is_local_first: true,
                tracks: unheard_in_years.iter().map(|d| d.item.clone()).collect(),
            });
        }

        // Deep Rotation Rediscovery: diverse artists from tracks with moderate play counts (1..=4)
        let mut deep_cuts: Vec<MediaItem> = Vec::new();
        let mut deep_artists: HashSet<String> = HashSet::new();
        for (agg, _) in &by_oldest {
            if agg.play_count <= 4 && deep_artists.insert(agg.artist.to_ascii_lowercase()) {
                deep_cuts.push(make_history_media_item(agg));
                if deep_cuts.len() >= 20 {
                    break;
                }
            }
        }
        if deep_cuts.len() >= 3 {
            local_playlists.push(DiscoveryPlaylist {
                id: "local_deep_rotation".to_string(),
                title: "Deep Cuts Rediscovery".to_string(),
                subtitle: format!(
                    "{} under-played tracks across {} artists",
                    deep_cuts.len(),
                    deep_artists.len()
                ),
                badge: "Local SQLite".to_string(),
                is_local_first: true,
                tracks: deep_cuts,
            });
        }

        if unplayed_local_items.len() >= 2 {
            let count = unplayed_local_items.len().min(25);
            local_playlists.push(DiscoveryPlaylist {
                id: "local_unplayed_hires".to_string(),
                title: "Unplayed Local Hi-Res Gems".to_string(),
                subtitle: format!("{count} indexed local audio files you haven't played yet"),
                badge: "Local FLAC".to_string(),
                is_local_first: true,
                tracks: unplayed_local_items.into_iter().take(25).collect(),
            });
        }

        Ok(LocalDiscoveryProfile {
            total_history_plays,
            unique_artists_count,
            unique_tracks_count,
            local_library_count,
            favorite_artists,
            seed_tracks,
            forgotten_favorites,
            unheard_in_years,
            local_playlists,
        })
    }

    /// Returns the set of most recently played `video_id`s so online discovery filters out repeats.
    pub async fn recent_played_video_ids(&self, limit: i64) -> Result<HashSet<String>> {
        let rows = sqlx::query(
            "SELECT DISTINCT video_id
             FROM listening_history
             ORDER BY played_at DESC
             LIMIT ?",
        )
        .bind(limit.max(10))
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|r| r.get::<String, _>(0)).collect())
    }

    /// Persists an enriched Discovery Hub snapshot in local SQLite for instant offline-first loads.
    pub async fn save_discovery_hub_cache(&self, hub: &DiscoveryHubData) -> Result<()> {
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS discovery_hub_cache (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                payload_json TEXT NOT NULL,
                fetched_at_epoch INTEGER NOT NULL
            )",
        )
        .execute(&self.pool)
        .await?;

        let json = serde_json::to_string(hub)?;
        let now_epoch = Utc::now().timestamp();
        sqlx::query(
            "INSERT INTO discovery_hub_cache (id, payload_json, fetched_at_epoch)
             VALUES (1, ?, ?)
             ON CONFLICT(id) DO UPDATE SET
               payload_json = excluded.payload_json,
               fetched_at_epoch = excluded.fetched_at_epoch",
        )
        .bind(json)
        .bind(now_epoch)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Loads the cached Discovery Hub payload if present and fresher than `max_age_secs`.
    pub async fn load_discovery_hub_cache(
        &self,
        max_age_secs: i64,
    ) -> Result<Option<DiscoveryHubData>> {
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS discovery_hub_cache (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                payload_json TEXT NOT NULL,
                fetched_at_epoch INTEGER NOT NULL
            )",
        )
        .execute(&self.pool)
        .await?;

        let row = sqlx::query(
            "SELECT payload_json, fetched_at_epoch FROM discovery_hub_cache WHERE id = 1",
        )
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let fetched_at: i64 = row.get(1);
        if Utc::now().timestamp().saturating_sub(fetched_at) > max_age_secs {
            return Ok(None);
        }
        let raw: String = row.get(0);
        let hub: DiscoveryHubData = serde_json::from_str(&raw)?;
        Ok(Some(hub))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    #[tokio::test]
    async fn computes_forgotten_favorites_and_unheard_in_years_locally() {
        let db = Database::open_in_memory().await.expect("open db");
        let now = Utc::now();

        // Insert a track played 4 times 90 days ago -> Forgotten Favorite
        let ninety_days_ago = (now - Duration::days(90)).to_rfc3339();
        for _ in 0..4 {
            sqlx::query(
                "INSERT INTO listening_history (video_id, title, artist, album, duration_ms, played_ms, played_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?)",
            )
            .bind("vid_forgotten")
            .bind("Midnight City")
            .bind("M83")
            .bind("Hurry Up, We're Dreaming")
            .bind(243_000i64)
            .bind(240_000i64)
            .bind(&ninety_days_ago)
            .execute(db.pool())
            .await
            .expect("insert forgotten");
        }

        // Insert a track played 500 days ago -> Unheard in Years (Time Capsule)
        let five_hundred_days_ago = (now - Duration::days(500)).to_rfc3339();
        sqlx::query(
            "INSERT INTO listening_history (video_id, title, artist, album, duration_ms, played_ms, played_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind("vid_ancient")
        .bind("Resonance")
        .bind("HOME")
        .bind("Odyssey")
        .bind(212_000i64)
        .bind(210_000i64)
        .bind(&five_hundred_days_ago)
        .execute(db.pool())
        .await
        .expect("insert ancient");

        // Insert a fresh track played today
        db.record_listen(
            "vid_today",
            "Fresh Track",
            "Daft Punk",
            Some("Discovery"),
            Some(220_000),
            215_000,
        )
        .await
        .expect("insert today");

        let profile = db.compute_local_discovery().await.expect("compute profile");
        assert_eq!(profile.total_history_plays, 6);
        assert_eq!(profile.unique_tracks_count, 3);
        assert_eq!(profile.favorite_artists[0], "M83");
        assert_eq!(profile.forgotten_favorites.len(), 1);
        assert_eq!(
            profile.forgotten_favorites[0].item.video_id.as_deref(),
            Some("vid_forgotten")
        );
        assert!(profile.forgotten_favorites[0].days_since_played.unwrap() >= 89);

        assert!(!profile.unheard_in_years.is_empty());
        assert_eq!(
            profile.unheard_in_years[0].item.video_id.as_deref(),
            Some("vid_ancient")
        );
        assert!(profile.unheard_in_years[0].reason.contains("year"));
        assert!(profile.local_playlists.len() >= 2);
    }
}
