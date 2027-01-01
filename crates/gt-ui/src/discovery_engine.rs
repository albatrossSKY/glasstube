use gt_core::{
    AppCommand, DISCOVERY_GENRES, DiscoveryPlaylist, DiscoveryTrack, MediaItem, Shelf, ShelfLayout,
    SimilarArtistPick,
};
use rust_glass::prelude::*;

use crate::GlassTubeApp;
use crate::artwork::draw_artwork;
use crate::media::{show_full_text_tooltip, show_shelf, truncate_str};

/// Sub-tabs inside the Explore — Local-First Music Discovery Engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiscoveryTab {
    #[default]
    Overview,
    SimilarArtists,
    NewAlbums,
    TimeCapsule,
    Genres,
    YouTubeCharts,
}

impl DiscoveryTab {
    pub const ALL: [DiscoveryTab; 6] = [
        DiscoveryTab::Overview,
        DiscoveryTab::SimilarArtists,
        DiscoveryTab::NewAlbums,
        DiscoveryTab::TimeCapsule,
        DiscoveryTab::Genres,
        DiscoveryTab::YouTubeCharts,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DiscoveryTab::Overview => "Overview",
            DiscoveryTab::SimilarArtists => "Similar Artists",
            DiscoveryTab::NewAlbums => "New Albums",
            DiscoveryTab::TimeCapsule => "Time Capsule",
            DiscoveryTab::Genres => "Genre Explorer",
            DiscoveryTab::YouTubeCharts => "YouTube Charts",
        }
    }
}

/// Renders the complete Milestone 21 Local-First Music Discovery Engine hub inside Explore.
pub fn show_discovery_engine_page(app: &mut GlassTubeApp, ui: &mut Ui) {
    // Header & actions
    ui.horizontal(|ui| {
        ui.heading("Music Discovery Engine");
        ui.spacer();
        if ui
            .add(Button::new("Refresh Discovery").small().clear())
            .clicked()
        {
            app.discovery_loading = true;
            app.release_radar_loading = true;
            app.send_command(AppCommand::LoadDiscoveryHub {
                force_refresh: true,
            });
            app.send_command(AppCommand::LoadReleaseRadar {
                force_refresh: true,
            });
        }
        if ui
            .add(Button::new("Refresh Charts").small().clear())
            .clicked()
        {
            app.explore_loading = true;
            app.send_command(AppCommand::LoadExplore { continuation: None });
        }
    });

    let profile = &app.discovery_hub.local_profile;
    let status_line = if profile.total_history_plays > 0 || profile.local_library_count > 0 {
        let enriched_tag = if app.discovery_hub.online_enriched {
            format!(
                "Hybrid Local + YouTube · Updated {}",
                app.discovery_hub.last_updated_label
            )
        } else if app.discovery_loading {
            "Local SQLite ready · Enriching similar artists & releases…".to_string()
        } else {
            "Local-First SQLite Engine".to_string()
        };
        format!(
            "{} local plays · {} artists · {} tracks · {} local files  |  {}",
            profile.total_history_plays,
            profile.unique_artists_count,
            profile.unique_tracks_count,
            profile.local_library_count,
            enriched_tag
        )
    } else {
        "Local-first discovery built on Artist Release Radar — play tracks or scan local audio folders to personalize Forgotten Favorites, Time Capsule, and Similar Artists.".to_string()
    };
    ui.secondary(&status_line);
    ui.space(10.0);

    // Discovery Engine Sub-Tabs
    ScrollArea::horizontal()
        .id("discovery_engine_tabs")
        .height(40.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                for tab in DiscoveryTab::ALL {
                    let active = app.discovery_tab == tab;
                    let btn = if active {
                        Button::new(tab.label()).small().prominent()
                    } else {
                        Button::new(tab.label()).small().clear()
                    };
                    if ui.add(btn).clicked() {
                        app.discovery_tab = tab;
                        if tab == DiscoveryTab::Genres
                            && app.genre_exploration.is_none()
                            && !app.genre_loading
                        {
                            let default_genre = DISCOVERY_GENRES[0].0.to_string();
                            app.active_discovery_genre = default_genre.clone();
                            app.genre_loading = true;
                            app.send_command(AppCommand::ExploreGenre {
                                genre: default_genre,
                            });
                        }
                    }
                }
            });
        });
    ui.space(12.0);

    match app.discovery_tab {
        DiscoveryTab::Overview => show_overview_tab(app, ui),
        DiscoveryTab::SimilarArtists => show_similar_artists_section(app, ui, 18),
        DiscoveryTab::NewAlbums => show_recent_albums_section(app, ui),
        DiscoveryTab::TimeCapsule => show_time_capsule_tab(app, ui),
        DiscoveryTab::Genres => show_genre_explorer_tab(app, ui),
        DiscoveryTab::YouTubeCharts => show_youtube_charts_tab(app, ui),
    }
}

fn show_overview_tab(app: &mut GlassTubeApp, ui: &mut Ui) {
    // 1. Discovery Playlists (Local-First Mixes + Hybrid History Radar)
    let playlists = app.discovery_hub.discovery_playlists.clone();
    if !playlists.is_empty() {
        show_discovery_playlists_section(app, ui, &playlists);
        ui.space(14.0);
    }

    // 2. Recently Released Albums (Enhanced Release Radar)
    show_recent_albums_section(app, ui);
    ui.space(14.0);

    // 3. Discover Artists Similar to Your Favorites
    show_similar_artists_section(app, ui, 6);
    ui.space(14.0);

    // 4. Forgotten Favorites & Tracks You Haven't Heard in Years (side-by-side 2-column grid)
    let forgotten = app.discovery_hub.local_profile.forgotten_favorites.clone();
    let unheard = app.discovery_hub.local_profile.unheard_in_years.clone();
    ui.grid(2, 14.0, |ui, col| match col {
        0 => {
            show_discovery_track_panel(
                app,
                ui,
                "Forgotten Favorites",
                "LOCAL SQLITE · LOVED TRACKS YOU HAVEN'T PLAYED RECENTLY",
                &forgotten,
                6,
                "Play more songs across sessions and your top dormant favorites will surface here automatically.",
            );
        }
        _ => {
            show_discovery_track_panel(
                app,
                ui,
                "Haven't Heard in Years",
                "LOCAL TIME CAPSULE · LONG-DORMANT & UNPLAYED LOCAL GEMS",
                &unheard,
                6,
                "Your oldest archived spins and unplayed local Hi-Res files will appear here as a Time Capsule.",
            );
        }
    });
    ui.space(14.0);

    // 5. Listening-History-Based Recommendations
    let history_recs = app.discovery_hub.history_recommendations.clone();
    show_discovery_track_panel(
        app,
        ui,
        "Listening-History Recommendations",
        "SEEDED FROM YOUR LOCAL SQLITE TASTE PROFILE",
        &history_recs,
        8,
        if app.discovery_loading {
            "Building personalized recommendations from your local listening history…"
        } else {
            "Play a few songs and hit Refresh Discovery to generate history-seeded recommendations."
        },
    );
    ui.space(14.0);

    // 6. Quick Genre Exploration Strip
    show_genre_explorer_tab(app, ui);
}

fn show_discovery_playlists_section(
    app: &mut GlassTubeApp,
    ui: &mut Ui,
    playlists: &[DiscoveryPlaylist],
) {
    ui.horizontal(|ui| {
        ui.subheading("Discovery Playlists");
        ui.spacer();
        ui.caption("Auto-curated local-first mixes ready to play");
    });
    ui.space(6.0);

    let cols = if ui.available_width() >= 720.0 { 2 } else { 1 };
    let shown: Vec<DiscoveryPlaylist> = playlists.iter().take(4).cloned().collect();
    for chunk in shown.chunks(cols) {
        ui.grid(cols, 12.0, |ui, col| {
            let Some(pl) = chunk.get(col) else { return };
            ui.card(|ui| {
                ui.horizontal(|ui| {
                    ui.caption(&pl.badge.to_ascii_uppercase());
                    ui.spacer();
                    ui.caption(&format!("{} tracks", pl.tracks.len()));
                });
                ui.space(2.0);
                ui.strong(&pl.title);
                ui.caption(&truncate_str(&pl.subtitle, 64));
                ui.space(8.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(Button::new("Play Mix").icon(Icon::Play).small().prominent())
                        .clicked()
                    {
                        app.send_command(AppCommand::PlayTrackList {
                            items: pl.tracks.clone(),
                            start_index: 0,
                            shuffle: false,
                        });
                    }
                    if ui.add(Button::new("Shuffle").small().clear()).clicked() {
                        app.send_command(AppCommand::PlayTrackList {
                            items: pl.tracks.clone(),
                            start_index: 0,
                            shuffle: true,
                        });
                    }
                    ui.spacer();
                    if ui
                        .add(Button::new("Queue All").icon(Icon::Plus).small().clear())
                        .clicked()
                    {
                        for t in &pl.tracks {
                            app.send_command(AppCommand::QueueAddLast(t.clone()));
                        }
                    }
                });
            });
        });
        ui.space(8.0);
    }
}

fn show_similar_artists_section(app: &mut GlassTubeApp, ui: &mut Ui, max_items: usize) {
    let picks: Vec<SimilarArtistPick> = app
        .discovery_hub
        .similar_artists
        .iter()
        .take(max_items)
        .cloned()
        .collect();

    ui.horizontal(|ui| {
        ui.subheading("Discover Artists Similar to Your Favorites");
        ui.spacer();
        if app.discovery_tab == DiscoveryTab::Overview
            && app.discovery_hub.similar_artists.len() > max_items
            && ui.add(Button::new("See All").small().clear()).clicked()
        {
            app.discovery_tab = DiscoveryTab::SimilarArtists;
        }
    });
    ui.space(6.0);

    if picks.is_empty() {
        ui.card(|ui| {
            if app.discovery_loading {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.space(8.0);
                    ui.caption("Discovering fresh artists similar to your favorites…");
                });
            } else {
                ui.caption(
                    "Listen to a few artists (or sign in with subscribed artists) to discover similar artists you haven't explored yet.",
                );
            }
        });
        return;
    }

    let cols = if ui.available_width() >= 900.0 {
        3
    } else if ui.available_width() >= 560.0 {
        2
    } else {
        1
    };

    for chunk in picks.chunks(cols) {
        ui.grid(cols, 12.0, |ui, col| {
            let Some(pick) = chunk.get(col) else { return };
            ui.card(|ui| {
                ui.horizontal(|ui| {
                    let _art_r = draw_artwork(
                        ui,
                        &mut app.artwork,
                        &app.cmd_tx,
                        pick.artist.thumbnail_url.as_deref(),
                        vec2(52.0, 52.0),
                        26.0,
                        false,
                    );

                    ui.space(10.0);
                    Fill::new().min(100.0).show(ui, |ui| {
                        let name_r = ui.strong(&truncate_str(&pick.artist.title, 26));
                        show_full_text_tooltip(ui, &name_r, &pick.artist.title);
                        ui.caption(&truncate_str(&pick.similarity_note, 34));
                    });

                    if ui.add(Button::new("Explore").small().clear()).clicked() {
                        if let Some(bid) = pick.artist.browse_id.clone() {
                            app.open_detail(bid, None);
                        } else {
                            app.search_query = pick.artist.title.clone();
                            app.navigate_to(gt_core::NavSection::Search);
                            app.execute_search(
                                pick.artist.title.clone(),
                                gt_core::SearchFilter::Artists,
                            );
                        }
                    }
                });
            });
        });
        ui.space(8.0);
    }
}

fn show_recent_albums_section(app: &mut GlassTubeApp, ui: &mut Ui) {
    // Combine Discovery Hub recent albums with Release Radar shelf (deduped) so user always sees newest drops!
    let mut items: Vec<MediaItem> = app.discovery_hub.recent_albums.clone();
    if items.is_empty()
        && let Some(radar) = &app.release_radar_shelf
    {
        items = radar.items.clone();
    }

    if !items.is_empty() {
        let shelf = Shelf {
            title: "Recently Released Albums & Drops".to_string(),
            strapline: Some("RELEASE RADAR · FAVORITE & SIMILAR ARTISTS".to_string()),
            layout: ShelfLayout::Carousel,
            items,
            more_browse_id: None,
            more_browse_params: None,
        };
        show_shelf(app, ui, &shelf, 29);
    } else if app.discovery_loading || app.release_radar_loading {
        ui.card(|ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.space(8.0);
                ui.caption("Checking Release Radar for recently released albums & singles…");
            });
        });
    } else {
        ui.card(|ui| {
            ui.strong("Recently Released Albums");
            ui.caption("Play or subscribe to artists and click Refresh Discovery to surface their newest releases.");
        });
    }
}

fn show_time_capsule_tab(app: &mut GlassTubeApp, ui: &mut Ui) {
    let forgotten = app.discovery_hub.local_profile.forgotten_favorites.clone();
    let unheard = app.discovery_hub.local_profile.unheard_in_years.clone();
    let history_recs = app.discovery_hub.history_recommendations.clone();

    show_discovery_track_panel(
        app,
        ui,
        "Forgotten Favorites",
        "LOCAL SQLITE · HIGH-PLAY FAVORITES YOU HAVEN'T SPUN LATELY",
        &forgotten,
        15,
        "Keep listening in GlassTube — repeat favorites that go quiet will surface here automatically.",
    );
    ui.space(14.0);

    show_discovery_track_panel(
        app,
        ui,
        "Tracks You Haven't Heard in Years",
        "LOCAL TIME CAPSULE · OLDEST ARCHIVED SPINS & UNPLAYED LOCAL HI-RES",
        &unheard,
        15,
        "Long-unheard tracks from your SQLite listening history and unplayed local FLAC/MP3 library files appear here.",
    );
    ui.space(14.0);

    show_discovery_track_panel(
        app,
        ui,
        "Listening-History Recommendations",
        "HYBRID RADIO · FRESH SONGS SEEDED FROM YOUR LOCAL TASTE",
        &history_recs,
        16,
        "Click Refresh Discovery to seed fresh recommendations from your local history.",
    );
}

fn show_genre_explorer_tab(app: &mut GlassTubeApp, ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.subheading("Genre Exploration");
        ui.spacer();
        ui.caption("Click any genre to explore fresh albums & tracks");
    });
    ui.space(6.0);

    ScrollArea::horizontal()
        .id("discovery_genre_chips")
        .height(42.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                for &(label, _) in DISCOVERY_GENRES {
                    let active = app.active_discovery_genre.eq_ignore_ascii_case(label);
                    let btn = if active {
                        Button::new(label).small().prominent()
                    } else {
                        Button::new(label).small().clear()
                    };
                    if ui.add(btn).clicked() {
                        app.active_discovery_genre = label.to_string();
                        app.genre_loading = true;
                        app.send_command(AppCommand::ExploreGenre {
                            genre: label.to_string(),
                        });
                    }
                }
            });
        });
    ui.space(8.0);

    if app.genre_loading {
        ui.card(|ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.space(8.0);
                ui.caption(&format!(
                    "Exploring {} albums & tracks…",
                    app.active_discovery_genre
                ));
            });
        });
        return;
    }

    let Some(res) = app.genre_exploration.clone() else {
        ui.card(|ui| {
            ui.caption("Select any genre chip above to dive into curated albums and fresh tracks.");
        });
        return;
    };

    if !res.albums.is_empty() {
        let shelf = Shelf {
            title: format!("{} Albums to Explore", res.genre),
            strapline: Some("GENRE EXPLORER".to_string()),
            layout: ShelfLayout::Carousel,
            items: res.albums,
            more_browse_id: None,
            more_browse_params: None,
        };
        show_shelf(app, ui, &shelf, 28);
        ui.space(10.0);
    }

    if !res.tracks.is_empty() {
        let wrapped: Vec<DiscoveryTrack> = res
            .tracks
            .into_iter()
            .map(|item| DiscoveryTrack {
                item,
                reason: format!("{} Discovery", res.genre),
                play_count: 0,
                days_since_played: None,
                is_local_first: false,
            })
            .collect();
        show_discovery_track_panel(
            app,
            ui,
            &format!("{} Tracks", res.genre),
            "FRESH TRACKS IN THIS GENRE",
            &wrapped,
            12,
            "No tracks found for this genre yet.",
        );
    }
}

fn show_youtube_charts_tab(app: &mut GlassTubeApp, ui: &mut Ui) {
    if app.explore_loading && app.explore_feed.shelves.is_empty() {
        ui.card(|ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.space(8.0);
                ui.label("Loading YouTube Music Explore charts & moods…");
            });
        });
        return;
    }

    let shelves = app.explore_feed.shelves.clone();
    for (idx, shelf) in shelves.iter().enumerate() {
        show_shelf(app, ui, shelf, idx);
    }

    if let Some(cont) = app.explore_feed.continuation.clone() {
        ui.horizontal_centered(|ui| {
            if app.explore_loading {
                ui.spinner();
            } else if ui.button("Load More").clicked() {
                app.explore_loading = true;
                app.send_command(AppCommand::LoadExplore {
                    continuation: Some(cont),
                });
            }
        });
    }
}

fn show_discovery_track_panel(
    app: &mut GlassTubeApp,
    ui: &mut Ui,
    title: &str,
    strapline: &str,
    tracks: &[DiscoveryTrack],
    max_rows: usize,
    empty_msg: &str,
) {
    ui.card(|ui| {
        ui.horizontal(|ui| {
            Fill::new().min(120.0).show(ui, |ui| {
                ui.caption(strapline);
                ui.strong(title);
            });
            if !tracks.is_empty()
                && ui
                    .add(Button::new("Play All").icon(Icon::Play).small().clear())
                    .clicked()
            {
                let items: Vec<MediaItem> = tracks.iter().map(|t| t.item.clone()).collect();
                app.send_command(AppCommand::PlayTrackList {
                    items,
                    start_index: 0,
                    shuffle: false,
                });
            }
        });
        ui.space(6.0);

        if tracks.is_empty() {
            ui.caption(empty_msg);
            return;
        }

        let shown = tracks.len().min(max_rows);
        for (idx, entry) in tracks.iter().take(shown).enumerate() {
            let item = &entry.item;
            let is_cached = item
                .video_id
                .as_deref()
                .is_some_and(|v| app.offline_entries.iter().any(|e| e.video_id == v));
            let is_local = item
                .video_id
                .as_deref()
                .is_some_and(|v| v.starts_with("local:"));

            ui.horizontal(|ui| {
                let art_r = draw_artwork(
                    ui,
                    &mut app.artwork,
                    &app.cmd_tx,
                    item.thumbnail_url.as_deref(),
                    vec2(38.0, 38.0),
                    7.0,
                    false,
                );
                if art_r.clicked() {
                    app.send_command(AppCommand::PlayTrack(item.clone()));
                }

                ui.space(8.0);
                Fill::new().min(110.0).show(ui, |ui| {
                    let t_r = ui.add(Button::new(&truncate_str(&item.title, 34)).small().clear());
                    show_full_text_tooltip(ui, &t_r, &format!("Play \"{}\"", item.title));
                    if t_r.clicked() {
                        app.send_command(AppCommand::PlayTrack(item.clone()));
                    }
                    ui.caption(&truncate_str(
                        &format!("{} · {}", item.subtitle, entry.reason),
                        52,
                    ));
                });

                let q_r = ui.add(Button::icon_only(Icon::Plus).small().clear());
                show_full_text_tooltip(ui, &q_r, "Play Next in Queue");
                if q_r.clicked() {
                    app.send_command(AppCommand::QueueAddNext(item.clone()));
                }

                if !is_local {
                    let dl_icon = if is_cached {
                        Icon::Check
                    } else {
                        Icon::Download
                    };
                    let dl_tip = if is_cached {
                        "Downloaded offline"
                    } else {
                        "Download for offline playback"
                    };
                    let dl_r = ui.add(Button::icon_only(dl_icon).small().clear());
                    show_full_text_tooltip(ui, &dl_r, dl_tip);
                    if dl_r.clicked() && !is_cached {
                        app.send_command(AppCommand::CacheTrackOffline(item.clone()));
                    }
                }
            });

            if idx + 1 < shown {
                ui.space(4.0);
            }
        }
    });
}
