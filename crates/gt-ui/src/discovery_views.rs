use gt_core::{AppCommand, AuthStatus, NavSection, SearchFilter};
use rust_glass::input::Key;
use rust_glass::prelude::*;

use crate::GlassTubeApp;
use crate::media::{show_mood_chips, show_shelf};

pub(crate) fn show_home_page(app: &mut GlassTubeApp, ui: &mut Ui) {
    app.ensure_page_loaded(NavSection::Home);

    ui.horizontal(|ui| {
        ui.heading("Home");
        ui.spacer();
        if ui.button("Refresh").clicked() {
            app.home_loading = true;
            let chip = app.home_chip_params.clone();
            app.send_command(AppCommand::LoadHome {
                chip_params: chip,
                continuation: None,
            });
        }
    });

    if let AuthStatus::SignedIn {
        active_account: Some(acc),
        ..
    } = &app.auth_status
    {
        ui.secondary(&format!("Personalized picks for {}.", acc.name));
    } else {
        ui.secondary("Live YouTube Music discovery feed.");
    }
    ui.space(10.0);

    let chips = app.home_feed.chips.clone();
    show_mood_chips(app, ui, &chips, "home_mood_chips");

    if let Some(radar) = app.release_radar_shelf.clone() {
        show_shelf(app, ui, &radar, 30);
    }

    if app.home_loading && app.home_feed.shelves.is_empty() {
        ui.card(|ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.space(8.0);
                ui.label("Loading your YouTube Music Home feed…");
            });
        });
        return;
    }

    if app.home_feed.shelves.is_empty() {
        ui.card(|ui| {
            ui.strong("No feed items loaded yet");
            ui.caption("Click Refresh to fetch live shelves from YouTube Music.");
        });
        return;
    }

    let shelves = app.home_feed.shelves.clone();
    for (idx, shelf) in shelves.iter().enumerate() {
        show_shelf(app, ui, shelf, idx);
    }

    if let Some(cont) = app.home_feed.continuation.clone() {
        ui.horizontal_centered(|ui| {
            if app.home_loading {
                ui.spinner();
            } else if ui.button("Load More").clicked() {
                app.home_loading = true;
                app.send_command(AppCommand::LoadHome {
                    chip_params: app.home_chip_params.clone(),
                    continuation: Some(cont),
                });
            }
        });
    }
}

pub(crate) fn show_explore_page(app: &mut GlassTubeApp, ui: &mut Ui) {
    app.ensure_page_loaded(NavSection::Explore);

    ui.horizontal(|ui| {
        ui.heading("Explore");
        ui.spacer();
        if ui.button("Refresh Radar").clicked() {
            app.release_radar_loading = true;
            app.send_command(AppCommand::LoadReleaseRadar {
                force_refresh: true,
            });
        }
        if ui.button("Refresh").clicked() {
            app.explore_loading = true;
            app.send_command(AppCommand::LoadExplore { continuation: None });
        }
    });
    ui.secondary("New releases, Release Radar, charts, moods & genres, and podcasts.");
    ui.space(12.0);

    if let Some(radar) = app.release_radar_shelf.clone() {
        show_shelf(app, ui, &radar, 31);
    } else if app.release_radar_loading {
        ui.card(|ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.space(8.0);
                ui.caption("Checking Release Radar for new drops from your artists…");
            });
        });
        ui.space(10.0);
    }

    if app.explore_loading && app.explore_feed.shelves.is_empty() {
        ui.card(|ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.space(8.0);
                ui.label("Loading Explore charts and new releases…");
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

pub(crate) fn show_search_page(app: &mut GlassTubeApp, ui: &mut Ui) {
    app.ensure_page_loaded(NavSection::Search);

    ui.heading("Search");
    ui.space(8.0);

    let mut trigger_search = false;
    ui.horizontal(|ui| {
        Fill::new().min(200.0).max(560.0).show(ui, |ui| {
            let r = ui.add(
                TextEdit::new(&mut app.search_query)
                    .search()
                    .hint("Search songs, albums, artists, playlists, podcasts…"),
            );
            if r.changed {
                let q = app.search_query.trim().to_string();
                if q.len() >= 2 && q != app.last_suggestion_query {
                    app.last_suggestion_query = q.clone();
                    app.send_command(AppCommand::FetchSearchSuggestions(q));
                } else if q.is_empty() {
                    app.search_suggestions.clear();
                    app.last_suggestion_query.clear();
                }
            }
        });
        if ui.prominent_button("Search").clicked() {
            trigger_search = true;
        }
    });

    if ui.ctx.input.take_key(Key::Enter) && !app.search_query.trim().is_empty() {
        trigger_search = true;
    }

    if trigger_search {
        app.execute_search(app.search_query.clone(), app.search_filter);
    }

    // Filter tabs
    ui.space(8.0);
    ScrollArea::horizontal()
        .id("search_filters")
        .height(42.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                for filter in SearchFilter::ALL {
                    let clicked = if app.search_filter == filter {
                        ui.prominent_button(filter.label()).clicked()
                    } else {
                        ui.button(filter.label()).clicked()
                    };
                    if clicked && app.search_filter != filter {
                        app.search_filter = filter;
                        if !app.search_query.trim().is_empty() {
                            app.execute_search(app.search_query.clone(), filter);
                        }
                    }
                }
            });
        });

    // Live suggestions strip
    if !app.search_suggestions.is_empty() && app.search_results.shelves.is_empty() {
        ui.space(6.0);
        ui.card(|ui| {
            ui.caption("Suggestions");
            let suggestions = app.search_suggestions.clone();
            for s in suggestions {
                if ui.button(&s).clicked() {
                    app.search_query = s.clone();
                    app.execute_search(s, app.search_filter);
                }
            }
        });
    }

    ui.space(10.0);

    if app.search_loading && app.search_results.shelves.is_empty() {
        ui.card(|ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.space(8.0);
                ui.label(&format!(
                    "Searching YouTube Music for \"{}\"…",
                    app.search_query.trim()
                ));
            });
        });
        return;
    }

    if app.search_results.shelves.is_empty() {
        if !app.recent_searches.is_empty() {
            section(ui, "Recent Searches", |ui| {
                let recents = app.recent_searches.clone();
                ui.horizontal(|ui| {
                    for q in recents {
                        if ui.button(&q).clicked() {
                            app.search_query = q.clone();
                            app.execute_search(q, app.search_filter);
                        }
                    }
                });
            });
        } else {
            ui.card(|ui| {
                ui.strong("Search YouTube Music");
                ui.caption("Type any artist, track, album, or remix and press Enter.");
            });
        }
        return;
    }

    let shelves = app.search_results.shelves.clone();
    for (idx, shelf) in shelves.iter().enumerate() {
        show_shelf(app, ui, shelf, idx);
    }

    if let Some(cont) = app.search_results.continuation.clone() {
        ui.horizontal_centered(|ui| {
            if app.search_loading {
                ui.spinner();
            } else if ui.button("Load More Results").clicked() {
                app.search_loading = true;
                app.send_command(AppCommand::Search {
                    query: app.search_results.query.clone(),
                    filter: app.search_results.filter,
                    continuation: Some(cont),
                });
            }
        });
    }
}
