use std::collections::HashSet;
use std::sync::Arc;

use gt_core::{MediaItem, MediaKind, SearchFilter, Shelf, ShelfLayout};
use tokio::sync::Semaphore;

use crate::InnerTubeClient;

/// Extracts a 4-digit release year (`1960..=2035`) from a release subtitle such as
/// `"Single • 2026"` or `"2025 • Album"`.
pub fn extract_release_year(subtitle: &str) -> Option<u32> {
    subtitle
        .split(|c: char| !c.is_ascii_digit())
        .filter(|tok| tok.len() == 4)
        .filter_map(|tok| tok.parse::<u32>().ok())
        .find(|&y| (1960..=2035).contains(&y))
}

fn is_release_shelf_title(title: &str) -> bool {
    let l = title.trim().to_ascii_lowercase();
    l.contains("album")
        || l.contains("single")
        || l.contains("ep")
        || l.contains("release")
        || l.contains("latest")
}

/// Builds a live **"New Releases from Your Artists"** carousel shelf by querying the user's
/// subscribed artists + top listened artists via InnerTube artist browse endpoints.
pub async fn build_release_radar(
    innertube: Arc<InnerTubeClient>,
    subscribed_artists: Vec<(String, Option<String>)>,
    top_artist_names: Vec<String>,
) -> Option<Shelf> {
    // 1. Collect up to 8 unique seed artists (preferring subscribed artists with known UC browse IDs).
    let mut seeds: Vec<(String, Option<String>)> = Vec::new();
    let mut seen_names = HashSet::new();

    for (name, bid) in subscribed_artists {
        let key = name.trim().to_ascii_lowercase();
        if !key.is_empty() && seen_names.insert(key) {
            seeds.push((name.trim().to_string(), bid));
            if seeds.len() >= 8 {
                break;
            }
        }
    }
    for name in top_artist_names {
        if seeds.len() >= 8 {
            break;
        }
        let key = name.trim().to_ascii_lowercase();
        if !key.is_empty() && seen_names.insert(key) {
            seeds.push((name.trim().to_string(), None));
        }
    }

    if seeds.is_empty() {
        return None;
    }

    let sem = Arc::new(Semaphore::new(3));
    let mut handles = Vec::with_capacity(seeds.len());

    for (artist_name, maybe_bid) in seeds {
        let permit_sem = Arc::clone(&sem);
        let api = Arc::clone(&innertube);
        handles.push(tokio::spawn(async move {
            let _permit = permit_sem.acquire_owned().await;
            let browse_id = match maybe_bid {
                Some(b) if !b.is_empty() => b,
                _ => {
                    // Resolve artist channel browse ID via YouTube Music Artist search
                    let Ok(search) = api.search(&artist_name, SearchFilter::Artists, None).await
                    else {
                        return Vec::new();
                    };
                    let found = search
                        .shelves
                        .into_iter()
                        .flat_map(|s| s.items)
                        .find_map(|it| it.browse_id.filter(|b| b.starts_with("UC")));
                    match found {
                        Some(b) => b,
                        None => return Vec::new(),
                    }
                }
            };

            let Ok(detail) = api.browse_detail(&browse_id, None, None).await else {
                return Vec::new();
            };
            let display_artist = if detail.header.title.trim().is_empty() {
                artist_name
            } else {
                detail.header.title
            };

            let mut releases = Vec::new();
            for shelf in detail.shelves {
                if !is_release_shelf_title(&shelf.title) {
                    continue;
                }
                for mut item in shelf.items.into_iter().take(4) {
                    if !matches!(item.kind, MediaKind::Album | MediaKind::Song) {
                        continue;
                    }
                    // Ensure the Release Radar card subtitle clearly shows Artist + Release meta.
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
            releases
        }));
    }

    let mut all_releases: Vec<(u32, MediaItem)> = Vec::new();
    for h in handles {
        if let Ok(list) = h.await {
            all_releases.extend(list);
        }
    }

    if all_releases.is_empty() {
        return None;
    }

    // Sort newest releases first, deduplicate by browse_id / title.
    all_releases.sort_by_key(|b| std::cmp::Reverse(b.0));
    let mut seen_ids = HashSet::new();
    let mut items = Vec::new();
    for (_, item) in all_releases {
        let dedup_key = item
            .browse_id
            .clone()
            .or_else(|| item.video_id.clone())
            .unwrap_or_else(|| format!("{}|{}", item.title, item.subtitle));
        if seen_ids.insert(dedup_key) {
            items.push(item);
            if items.len() >= 20 {
                break;
            }
        }
    }

    if items.is_empty() {
        return None;
    }

    Some(Shelf {
        title: "New Releases from Your Artists".to_string(),
        strapline: Some("RELEASE RADAR".to_string()),
        layout: ShelfLayout::Carousel,
        items,
        more_browse_id: None,
        more_browse_params: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_release_years_and_identifies_release_shelves() {
        assert_eq!(extract_release_year("Single • 2026"), Some(2026));
        assert_eq!(extract_release_year("M83 • Album • 2023"), Some(2023));
        assert_eq!(extract_release_year("EP • 1999"), Some(1999));
        assert_eq!(extract_release_year("Popular Song"), None);

        assert!(is_release_shelf_title("Albums"));
        assert!(is_release_shelf_title("Singles & EPs"));
        assert!(is_release_shelf_title("Latest Release"));
        assert!(!is_release_shelf_title("Fans might also like"));
    }
}
