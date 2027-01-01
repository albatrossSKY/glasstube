use std::sync::Arc;
use std::time::Duration;

use gt_auth::{AuthError, parse_cookie_input, spawn_webview_sign_in, verify_and_discover_accounts};
use gt_core::{AppCommand, AppEvent, AuthStatus};
use gt_integrations::ScrobbleTrack;
use tracing::{error, warn};

use crate::backend::BackendState;
use crate::companions::finalize_sign_in;
use crate::emit;

impl BackendState {
    /// Handles Milestone 1–2 Auth, InnerTube discovery/detail/artwork, and library mutation commands.
    /// Returns `Some(cmd)` if the command belongs to another handler module.
    pub(crate) async fn handle_browse_or_auth(&mut self, cmd: AppCommand) -> Option<AppCommand> {
        let Self {
            db,
            http,
            innertube,
            artwork_cache,
            artwork_sem,
            detail_cache,
            store,
            auth_profile_dir,
            backend_name,
            current_session,
            playback,
            scrobbler,
            event_tx,
            waker,
            ..
        } = self;
        match cmd {
            // --- Milestone 1: Auth ---
            AppCommand::StartWebViewSignIn => {
                emit(
                    event_tx,
                    waker,
                    AppEvent::AuthChanged(AuthStatus::SigningIn {
                        message: "Waiting for Google Sign-In window…".into(),
                    }),
                );
                match spawn_webview_sign_in(Some(auth_profile_dir.as_path())).await {
                    Ok(session) => {
                        finalize_sign_in(
                            session,
                            http,
                            innertube,
                            store,
                            db.as_deref(),
                            current_session,
                            event_tx,
                            waker,
                        )
                        .await;
                    }
                    Err(AuthError::Cancelled) => {
                        emit(
                            event_tx,
                            waker,
                            AppEvent::AuthChanged(AuthStatus::SignedOut),
                        );
                        emit(
                            event_tx,
                            waker,
                            AppEvent::Toast {
                                message: "Sign-in cancelled.".into(),
                                is_error: false,
                            },
                        );
                    }
                    Err(err) => {
                        error!("webview sign-in error: {err}");
                        emit(
                            event_tx,
                            waker,
                            AppEvent::AuthChanged(AuthStatus::SignedOut),
                        );
                        emit(
                            event_tx,
                            waker,
                            AppEvent::Toast {
                                message: format!("Sign-in failed: {err}"),
                                is_error: true,
                            },
                        );
                    }
                }
            }

            AppCommand::SignInWithCookieInput(raw) => {
                emit(
                    event_tx,
                    waker,
                    AppEvent::AuthChanged(AuthStatus::SigningIn {
                        message: "Validating cookies with YouTube Music…".into(),
                    }),
                );
                match parse_cookie_input(&raw) {
                    Ok(session) => {
                        finalize_sign_in(
                            session,
                            http,
                            innertube,
                            store,
                            db.as_deref(),
                            current_session,
                            event_tx,
                            waker,
                        )
                        .await;
                    }
                    Err(err) => {
                        emit(
                            event_tx,
                            waker,
                            AppEvent::AuthChanged(AuthStatus::SignedOut),
                        );
                        emit(
                            event_tx,
                            waker,
                            AppEvent::Toast {
                                message: err.to_string(),
                                is_error: true,
                            },
                        );
                    }
                }
            }

            AppCommand::VerifySession => {
                let Some(mut session) = current_session.clone() else {
                    emit(
                        event_tx,
                        waker,
                        AppEvent::Toast {
                            message: "No active session to verify.".into(),
                            is_error: true,
                        },
                    );
                    return None;
                };
                match verify_and_discover_accounts(http, &mut session).await {
                    Ok(accounts) => {
                        let _ = store.save(&session);
                        if let Some(db) = db {
                            let _ = db.save_accounts(&accounts).await;
                        }
                        let active = session.active_account().cloned();
                        innertube.set_session(Some(session.clone()));
                        *current_session = Some(session);
                        emit(
                            event_tx,
                            waker,
                            AppEvent::AuthChanged(AuthStatus::SignedIn {
                                active_account: active,
                                accounts,
                                keyring_backend: backend_name.clone(),
                            }),
                        );
                        emit(
                            event_tx,
                            waker,
                            AppEvent::Toast {
                                message: "Session verified with YouTube Music.".into(),
                                is_error: false,
                            },
                        );
                    }
                    Err(err) => {
                        emit(
                            event_tx,
                            waker,
                            AppEvent::Toast {
                                message: format!("Verification failed: {err}"),
                                is_error: true,
                            },
                        );
                    }
                }
            }

            AppCommand::SwitchAccount { auth_user, page_id } => {
                let mut session = current_session.clone()?;
                session.auth_user = auth_user;
                session.page_id = page_id;
                match verify_and_discover_accounts(http, &mut session).await {
                    Ok(accounts) => {
                        if let Err(err) = store.save(&session) {
                            warn!("account switched but keyring save failed: {err}");
                        }
                        if let Some(db) = db {
                            let _ = db.save_accounts(&accounts).await;
                        }
                        detail_cache.lock().clear();
                        playback.invalidate_resolver_cache();
                        let active = session.active_account().cloned();
                        let active_name = active
                            .as_ref()
                            .map(|a| a.name.clone())
                            .unwrap_or_else(|| "Account".into());
                        innertube.set_session(Some(session.clone()));
                        *current_session = Some(session);
                        emit(
                            event_tx,
                            waker,
                            AppEvent::AuthChanged(AuthStatus::SignedIn {
                                active_account: active,
                                accounts,
                                keyring_backend: backend_name.clone(),
                            }),
                        );
                        emit(
                            event_tx,
                            waker,
                            AppEvent::Toast {
                                message: format!("Switched to {active_name}"),
                                is_error: false,
                            },
                        );
                    }
                    Err(err) => {
                        emit(
                            event_tx,
                            waker,
                            AppEvent::Toast {
                                message: format!("Could not switch account: {err}"),
                                is_error: true,
                            },
                        );
                    }
                }
            }

            AppCommand::SignOut => {
                *current_session = None;
                innertube.set_session(None);
                detail_cache.lock().clear();
                playback.invalidate_resolver_cache();
                if let Err(err) = store.clear() {
                    warn!("keyring clear reported an error during sign-out: {err}");
                }
                if auth_profile_dir.exists()
                    && let Err(err) = std::fs::remove_dir_all(&*auth_profile_dir)
                {
                    warn!("could not remove auth_profile directory on sign-out: {err}");
                }
                if let Some(db) = db {
                    let _ = db.clear_user_caches().await;
                }
                emit(
                    event_tx,
                    waker,
                    AppEvent::AuthChanged(AuthStatus::SignedOut),
                );
                emit(
                    event_tx,
                    waker,
                    AppEvent::Toast {
                        message: "Signed out and scrubbed all local credentials & account caches."
                            .into(),
                        is_error: false,
                    },
                );
            }

            AppCommand::EnterGuestPreview => {
                innertube.set_session(None);
                emit(
                    event_tx,
                    waker,
                    AppEvent::AuthChanged(AuthStatus::GuestPreview),
                );
            }

            // --- Milestone 2: InnerTube Discovery & Detail ---
            AppCommand::LoadHome {
                chip_params,
                continuation,
            } => {
                let api = Arc::clone(innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(waker);
                tokio::spawn(async move {
                    let append = continuation.is_some();
                    match api
                        .browse_home(chip_params.as_deref(), continuation.as_deref())
                        .await
                    {
                        Ok(page) => {
                            let mut next_cont = page.continuation.clone();
                            emit(
                                &tx,
                                &wk,
                                AppEvent::HomeLoaded {
                                    page,
                                    append,
                                    chip_params: chip_params.clone(),
                                },
                            );

                            // On initial Home load / refresh / mood switch, automatically stream
                            // the next 3 continuation batches so all Home shelves appear by default
                            // without clicking "Load More" multiple times.
                            if !append {
                                const HOME_AUTO_CONTINUATION_PAGES: usize = 3;
                                for _ in 0..HOME_AUTO_CONTINUATION_PAGES {
                                    let Some(token) = next_cont.take() else {
                                        break;
                                    };
                                    match api
                                        .browse_home(chip_params.as_deref(), Some(&token))
                                        .await
                                    {
                                        Ok(more) => {
                                            next_cont = more.continuation.clone();
                                            let has_items = !more.shelves.is_empty();
                                            emit(
                                                &tx,
                                                &wk,
                                                AppEvent::HomeLoaded {
                                                    page: more,
                                                    append: true,
                                                    chip_params: chip_params.clone(),
                                                },
                                            );
                                            if !has_items {
                                                break;
                                            }
                                        }
                                        Err(err) => {
                                            warn!("Home auto-continuation stopped: {err}");
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::FeedError {
                                context: "Home".into(),
                                message: err.to_string(),
                            },
                        ),
                    }
                });
            }

            AppCommand::LoadExplore { continuation } => {
                let api = Arc::clone(innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(waker);
                tokio::spawn(async move {
                    let append = continuation.is_some();
                    match api.browse_explore(continuation.as_deref()).await {
                        Ok(page) => {
                            let next_cont = page.continuation.clone();
                            emit(&tx, &wk, AppEvent::ExploreLoaded { page, append });
                            if !append
                                && let Some(token) = next_cont
                                && let Ok(more) = api.browse_explore(Some(&token)).await
                                && !more.shelves.is_empty()
                            {
                                emit(
                                    &tx,
                                    &wk,
                                    AppEvent::ExploreLoaded {
                                        page: more,
                                        append: true,
                                    },
                                );
                            }
                        }
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::FeedError {
                                context: "Explore".into(),
                                message: err.to_string(),
                            },
                        ),
                    }
                });
            }

            AppCommand::Search {
                query,
                filter,
                continuation,
            } => {
                let api = Arc::clone(innertube);
                let db_opt = db.clone();
                let tx = event_tx.clone();
                let wk = Arc::clone(waker);
                tokio::spawn(async move {
                    let append = continuation.is_some();
                    if !append && let Some(db) = db_opt {
                        let _ = db.record_search(&query).await;
                        if let Ok(recents) = db.recent_searches(12).await {
                            emit(&tx, &wk, AppEvent::RecentSearchesLoaded(recents));
                        }
                    }
                    match api.search(&query, filter, continuation.as_deref()).await {
                        Ok(page) => emit(&tx, &wk, AppEvent::SearchLoaded { page, append }),
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::FeedError {
                                context: "Search".into(),
                                message: err.to_string(),
                            },
                        ),
                    }
                });
            }

            AppCommand::FetchSearchSuggestions(query) => {
                let api = Arc::clone(innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(waker);
                tokio::spawn(async move {
                    if let Ok(suggestions) = api.search_suggestions(&query).await {
                        emit(
                            &tx,
                            &wk,
                            AppEvent::SearchSuggestionsLoaded { query, suggestions },
                        );
                    }
                });
            }

            AppCommand::LoadRecentSearches => {
                if let Some(db) = db.clone() {
                    let tx = event_tx.clone();
                    let wk = Arc::clone(waker);
                    tokio::spawn(async move {
                        if let Ok(recents) = db.recent_searches(12).await {
                            emit(&tx, &wk, AppEvent::RecentSearchesLoaded(recents));
                        }
                    });
                }
            }

            AppCommand::LoadLibrary { tab, continuation } => {
                let api = Arc::clone(innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(waker);
                tokio::spawn(async move {
                    let append = continuation.is_some();
                    match api.browse_library(tab, continuation.as_deref()).await {
                        Ok(page) => emit(&tx, &wk, AppEvent::LibraryLoaded { tab, page, append }),
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::FeedError {
                                context: format!("Library ({})", tab.label()),
                                message: err.to_string(),
                            },
                        ),
                    }
                });
            }

            AppCommand::OpenDetail {
                browse_id,
                params,
                continuation,
            } => {
                let api = Arc::clone(innertube);
                let cache = Arc::clone(detail_cache);
                let art_cache = Arc::clone(artwork_cache);
                let tx = event_tx.clone();
                let wk = Arc::clone(waker);
                tokio::spawn(async move {
                    let append = continuation.is_some();
                    let cache_key = format!("{browse_id}|{}", params.as_deref().unwrap_or(""));
                    if !append
                        && let Some((ts, cached)) = cache.lock().get(&cache_key).cloned()
                        && ts.elapsed() < Duration::from_secs(300)
                    {
                        emit(
                            &tx,
                            &wk,
                            AppEvent::DetailLoaded {
                                page: cached,
                                append: false,
                            },
                        );
                        return;
                    }

                    match api
                        .browse_detail(&browse_id, params.as_deref(), continuation.as_deref())
                        .await
                    {
                        Ok(page) => {
                            if !append {
                                let mut map = cache.lock();
                                if map.len() > 64 {
                                    map.clear();
                                }
                                map.insert(cache_key, (std::time::Instant::now(), page.clone()));
                            }
                            let hero_art = page.header.thumbnail_url.clone();
                            emit(&tx, &wk, AppEvent::DetailLoaded { page, append });

                            // Eagerly fetch crisp 1024px album/artist cover art in the priority lane.
                            if let Some(url) = hero_art
                                && let Ok(payload) = art_cache.fetch(&url, 1024).await
                            {
                                emit(&tx, &wk, AppEvent::ArtworkLoaded(payload));
                            }
                        }
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::FeedError {
                                context: "Details".into(),
                                message: err.to_string(),
                            },
                        ),
                    }
                });
            }

            AppCommand::RequestArtwork { url, high_res } => {
                let cache = Arc::clone(artwork_cache);
                let sem = Arc::clone(artwork_sem);
                let tx = event_tx.clone();
                let wk = Arc::clone(waker);
                tokio::spawn(async move {
                    // Priority lane: high-res Now Playing / Detail cover art bypasses the thumbnail queue!
                    let _permit = if high_res {
                        None
                    } else {
                        match sem.acquire().await {
                            Ok(p) => Some(p),
                            Err(_) => return,
                        }
                    };
                    let max_dim = if high_res { 1024 } else { 320 };
                    match cache.fetch(&url, max_dim).await {
                        Ok(payload) => emit(&tx, &wk, AppEvent::ArtworkLoaded(payload)),
                        Err(err) => {
                            warn!(url = %url, high_res, "artwork fetch failed: {err}");
                            emit(&tx, &wk, AppEvent::ArtworkFailed { url, high_res });
                        }
                    }
                });
            }

            // --- Milestone 2: Two-Way Library & Playlist Mutations ---
            AppCommand::RateTrack { video_id, rating } => {
                let api = Arc::clone(innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(waker);
                let sc = scrobbler.clone();
                let love_track = playback
                    .current_media_item()
                    .filter(|c| c.video_id.as_deref() == Some(video_id.as_str()))
                    .map(|c| {
                        ScrobbleTrack::from_media(
                            &c.title,
                            &c.subtitle,
                            playback.current_snapshot().duration_ms,
                        )
                    });
                tokio::spawn(async move {
                    match api.rate_track(&video_id, rating).await {
                        Ok(()) => {
                            emit(&tx, &wk, AppEvent::TrackRated { video_id, rating });
                            if let Some(track) = love_track {
                                sc.sync_love(&track, rating).await;
                            }
                        }
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::Toast {
                                message: format!("Could not update like: {err}"),
                                is_error: true,
                            },
                        ),
                    }
                });
            }

            AppCommand::CreatePlaylist {
                title,
                description,
                privacy,
            } => {
                let api = Arc::clone(innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(waker);
                tokio::spawn(async move {
                    match api
                        .create_playlist(&title, &description, privacy, &[])
                        .await
                    {
                        Ok(playlist_id) => {
                            emit(&tx, &wk, AppEvent::PlaylistCreated { playlist_id, title })
                        }
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::Toast {
                                message: format!("Could not create playlist: {err}"),
                                is_error: true,
                            },
                        ),
                    }
                });
            }

            AppCommand::DeletePlaylist { playlist_id } => {
                let api = Arc::clone(innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(waker);
                tokio::spawn(async move {
                    match api.delete_playlist(&playlist_id).await {
                        Ok(()) => emit(
                            &tx,
                            &wk,
                            AppEvent::Toast {
                                message: "Deleted playlist from YouTube Music.".into(),
                                is_error: false,
                            },
                        ),
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::Toast {
                                message: format!("Delete failed: {err}"),
                                is_error: true,
                            },
                        ),
                    }
                });
            }

            AppCommand::AddToPlaylist {
                playlist_id,
                video_id,
            } => {
                let api = Arc::clone(innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(waker);
                tokio::spawn(async move {
                    match api.add_to_playlist(&playlist_id, &[video_id]).await {
                        Ok(()) => {
                            emit(&tx, &wk, AppEvent::PlaylistMutated { playlist_id });
                            emit(
                                &tx,
                                &wk,
                                AppEvent::Toast {
                                    message: "Added song to playlist.".into(),
                                    is_error: false,
                                },
                            );
                        }
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::Toast {
                                message: format!("Add to playlist failed: {err}"),
                                is_error: true,
                            },
                        ),
                    }
                });
            }

            AppCommand::RemoveFromPlaylist {
                playlist_id,
                video_id,
                set_video_id,
            } => {
                let api = Arc::clone(innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(waker);
                tokio::spawn(async move {
                    match api
                        .remove_from_playlist(&playlist_id, &video_id, &set_video_id)
                        .await
                    {
                        Ok(()) => {
                            emit(&tx, &wk, AppEvent::PlaylistMutated { playlist_id });
                            emit(
                                &tx,
                                &wk,
                                AppEvent::Toast {
                                    message: "Removed song from playlist.".into(),
                                    is_error: false,
                                },
                            );
                        }
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::Toast {
                                message: format!("Remove failed: {err}"),
                                is_error: true,
                            },
                        ),
                    }
                });
            }

            AppCommand::MovePlaylistTrack {
                playlist_id,
                set_video_id,
                before_set_video_id,
            } => {
                let api = Arc::clone(innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(waker);
                tokio::spawn(async move {
                    match api
                        .move_playlist_track(
                            &playlist_id,
                            &set_video_id,
                            before_set_video_id.as_deref(),
                        )
                        .await
                    {
                        Ok(()) => emit(&tx, &wk, AppEvent::PlaylistMutated { playlist_id }),
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::Toast {
                                message: format!("Reorder failed: {err}"),
                                is_error: true,
                            },
                        ),
                    }
                });
            }

            AppCommand::ToggleLibraryFeedback {
                feedback_token,
                adding,
            } => {
                let api = Arc::clone(innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(waker);
                tokio::spawn(async move {
                    match api.send_feedback(&feedback_token).await {
                        Ok(()) => emit(
                            &tx,
                            &wk,
                            AppEvent::Toast {
                                message: if adding {
                                    "Saved to YouTube Music library.".into()
                                } else {
                                    "Removed from YouTube Music library.".into()
                                },
                                is_error: false,
                            },
                        ),
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::Toast {
                                message: format!("Library sync failed: {err}"),
                                is_error: true,
                            },
                        ),
                    }
                });
            }

            AppCommand::ToggleSubscription {
                channel_id,
                subscribe,
            } => {
                let api = Arc::clone(innertube);
                let tx = event_tx.clone();
                let wk = Arc::clone(waker);
                tokio::spawn(async move {
                    match api.subscribe_channel(&channel_id, subscribe).await {
                        Ok(()) => emit(
                            &tx,
                            &wk,
                            AppEvent::SubscriptionUpdated {
                                channel_id,
                                subscribed: subscribe,
                            },
                        ),
                        Err(err) => emit(
                            &tx,
                            &wk,
                            AppEvent::Toast {
                                message: format!("Subscription update failed: {err}"),
                                is_error: true,
                            },
                        ),
                    }
                });
            }
            other => return Some(other),
        }
        None
    }
}
