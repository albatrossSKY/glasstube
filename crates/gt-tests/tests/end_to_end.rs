use std::sync::Arc;
use std::sync::mpsc;

use gt_auth::{compute_sapisidhash, parse_cookie_input};
use gt_config::AppConfig;
use gt_core::{
    AppCommand, AppEvent, AudioCodec, AuthStatus, DeepLinkAction, GpuQualityMode, Language,
    LocalTrack, NavSection, RecapPeriod, SmartPlaylistRule, SoundLabState, ThemeMode,
};
use gt_db::Database;
use gt_dsp::{DspChain, STUDIO_GRAPHIC_PRESETS, parse_apo_profile};
use gt_integrations::{is_newer_semver, scrobble::ScrobbleTrack};
use gt_local::{deduplicate_items, export_m3u, find_local_lossless_match, parse_m3u_or_csv};
use gt_lyrics::{parse_lrc, romanize_line};
use gt_platform::parse_deep_link;
use gt_ui::{GlassTubeApp, SharedWaker};
use parking_lot::Mutex;
use rust_glass::prelude::*;

#[test]
fn dsp_soak_and_bit_perfect_regression() {
    let mut state = SoundLabState {
        bit_perfect: false,
        eq_enabled: true,
        graphic_10_gains: STUDIO_GRAPHIC_PRESETS[2].gains, // Bass Booster
        bass_boost_db: 6.0,
        crossfeed: 0.4,
        reverb_mix: 0.35,
        reverb_room: 0.78,
        vocal_remover: 0.5,
        ..Default::default()
    };
    state.sanitize();

    let mut chain = DspChain::new(48_000, state.clone());

    // 5 seconds @ 48 kHz stereo = 480,000 samples continuous soak test.
    let mut buf = vec![0.0_f32; 4_096];
    for chunk in 0..120 {
        for (i, sample) in buf.iter_mut().enumerate() {
            let t = (chunk * 2048 + i / 2) as f32 / 48_000.0;
            *sample = 0.75 * (2.0 * std::f32::consts::PI * 220.0 * t).sin();
        }
        chain.process_interleaved(&mut buf);
        for &s in &buf {
            assert!(s.is_finite(), "DSP produced NaN/Inf during soak");
            assert!(s.abs() <= 1.05, "soft limiter failed to bound sample: {s}");
        }
    }

    // Now engage Bit-Perfect mode and verify 100% bit-exact sample pass-through.
    state.bit_perfect = true;
    chain.update_state(state);
    let original = vec![0.123_456_79_f32, -0.987_654_3, 0.0, 0.5, -0.25, 0.75];
    let mut pass = original.clone();
    chain.process_interleaved(&mut pass);
    assert_eq!(pass, original, "Bit-Perfect bypass must be bit-exact");

    // AutoEq / Equalizer APO profile parse sanity.
    let apo = "Preamp: -4.2 dB\nFilter 1: ON PK Fc 105 Hz Gain 5.5 dB Q 0.71\n";
    let preset = parse_apo_profile("Harman Test", apo).expect("parse APO");
    assert_eq!(preset.bands.len(), 1);
    assert!((preset.preamp_db - (-4.2)).abs() < 0.01);
}

#[test]
fn auth_lyrics_deeplink_and_semver_contracts() {
    let session = parse_cookie_input("SAPISID=abc123def; SID=xyz; __Secure-3PAPISID=abc123def")
        .expect("parse cookie");
    let sapisid = session
        .cookies
        .get("SAPISID")
        .expect("SAPISID cookie present");
    let sig = compute_sapisidhash(sapisid, "https://music.youtube.com", 1_700_000_000);
    assert!(sig.starts_with("1700000000_"));

    let lrc = parse_lrc(
        "vid_yoasobi",
        "Test",
        "[00:01.50]<00:01.50>夜に<00:02.00>駆ける",
    );
    assert_eq!(lrc.lines.len(), 1);
    assert_eq!(lrc.lines[0].words.len(), 2);
    assert!(romanize_line("夜に駆ける").is_some());

    assert_eq!(
        parse_deep_link("https://music.youtube.com/watch?v=dQw4w9WgXcQ"),
        Some(DeepLinkAction::PlayVideo {
            video_id: "dQw4w9WgXcQ".into(),
            playlist_id: None,
        })
    );
    assert!(is_newer_semver("0.1.0", "0.2.0"));
    assert!(!is_newer_semver("1.0.0", "0.9.5"));

    let sc = ScrobbleTrack::from_media("Luv(sic)", "Nujabes • Modal Soul", 280_000);
    assert_eq!(sc.artist, "Nujabes");
}

#[tokio::test]
async fn database_hybrid_local_smart_playlists_and_recap_e2e() {
    let db = Database::open_in_memory().await.expect("in-memory sqlite");

    let tracks = vec![
        LocalTrack {
            path: "/music/nujabes/aruarian_dance.flac".into(),
            title: "Aruarian Dance".into(),
            artist: "Nujabes".into(),
            album: Some("Modal Soul".into()),
            duration_ms: 250_000,
            codec: AudioCodec::Flac,
            sample_rate_hz: 96_000,
            bit_depth: Some(24),
            bitrate_kbps: Some(2_900),
            channels: 2,
            file_size_bytes: 48_000_000,
            is_lossless: true,
            modified_epoch: 1_700_000_000,
        },
        LocalTrack {
            path: "/music/daft/get_lucky.mp3".into(),
            title: "Get Lucky".into(),
            artist: "Daft Punk".into(),
            album: Some("Random Access Memories".into()),
            duration_ms: 369_000,
            codec: AudioCodec::Mp3,
            sample_rate_hz: 44_100,
            bit_depth: None,
            bitrate_kbps: Some(320),
            channels: 2,
            file_size_bytes: 9_000_000,
            is_lossless: false,
            modified_epoch: 1_700_000_000,
        },
    ];
    db.replace_local_tracks(&tracks)
        .await
        .expect("index local tracks");

    let loaded = db.list_local_tracks().await.expect("list local tracks");
    assert_eq!(loaded.len(), 2);

    // Smart Hybrid FLAC upgrade matches normalized YTM title to 24-bit/96kHz local FLAC.
    let matched =
        find_local_lossless_match("Aruarian Dance (Official Audio)", "Nujabes • 4:10", &loaded)
            .expect("hybrid lossless match");
    assert_eq!(matched.sample_rate_hz, 96_000);
    assert_eq!(matched.bit_depth, Some(24));

    // Custom Smart Playlist evaluation + M3U round-trip + deduplication.
    db.save_smart_playlist(
        "sp-nujabes",
        "Nujabes Lossless",
        &[
            SmartPlaylistRule::LosslessOnly,
            SmartPlaylistRule::ArtistContains("Nujabes".into()),
        ],
    )
    .await
    .expect("save smart playlist");
    let evaluated = db
        .evaluate_smart_playlists()
        .await
        .expect("evaluate smart playlists");
    let custom = evaluated
        .iter()
        .find(|p| p.id == "sp-nujabes")
        .expect("custom smart playlist found");
    assert_eq!(custom.matched_items.len(), 1);

    let doubled = vec![
        custom.matched_items[0].clone(),
        custom.matched_items[0].clone(),
    ];
    let (deduped, removed) = deduplicate_items(&doubled);
    assert_eq!(removed, 1);
    assert_eq!(deduped.len(), 1);
    let m3u = export_m3u("Nujabes Lossless", &deduped);
    assert_eq!(parse_m3u_or_csv(&m3u).len(), 1);

    // Listening history -> Always-On Recap + Offline Scrobble Queue.
    db.record_listen(
        "vid_aruarian",
        "Aruarian Dance",
        "Nujabes • Modal Soul",
        Some("Modal Soul"),
        Some(250_000),
        245_000,
    )
    .await
    .expect("record listen");
    let recap = db
        .compute_recap(RecapPeriod::Last30Days)
        .await
        .expect("compute recap");
    assert_eq!(recap.total_plays, 1);
    assert_eq!(recap.current_streak_days, 1);
    assert_eq!(recap.top_artists[0].artist, "Nujabes");

    db.enqueue_scrobble(
        "listenbrainz",
        "Nujabes",
        "Aruarian Dance",
        Some("Modal Soul"),
        Some(250),
        1_700_000_000,
        Some("offline"),
    )
    .await
    .expect("enqueue offline scrobble");
    assert_eq!(db.pending_scrobble_count().await.expect("count"), 1);
}

#[test]
fn headless_ui_renders_all_7_pages_command_palette_overlays_and_locales() {
    let (cmd_tx, _cmd_rx) = mpsc::channel::<AppCommand>();
    let (_ev_tx, ev_rx) = mpsc::channel::<AppEvent>();
    let waker: SharedWaker = Arc::new(Mutex::new(None));

    let mut app = GlassTubeApp::new(
        AppConfig::default(),
        None,
        AuthStatus::GuestPreview,
        cmd_tx,
        ev_rx,
        waker,
    );
    let mut ctx = Context::new();
    app.setup(&mut ctx);

    let frame = FrameInfo::default();

    // Exercise every single top-level navigation page in desktop layout.
    for (idx, nav) in NavSection::ALL.into_iter().enumerate() {
        app.navigate_to(nav);
        ctx.begin_frame(vec2(1360.0, 860.0), 1.0, idx as f64 * 0.016, &[]);
        app.update(&mut ctx, &frame);
        ctx.end_frame();
    }

    // Exercise floating Command Palette with a pasted YouTube Music URL.
    app.show_command_palette = true;
    app.palette_query = "https://music.youtube.com/watch?v=dQw4w9WgXcQ".to_string();
    ctx.begin_frame(vec2(1360.0, 860.0), 1.0, 0.2, &[]);
    app.update(&mut ctx, &frame);
    ctx.end_frame();
    app.show_command_palette = false;

    // Exercise Immersive Lyrics Overlay + Queue Drawer + Narrow layout + Eco GPU + Light Theme + Japanese i18n.
    app.show_immersive = true;
    app.show_queue = true;
    app.config.theme_mode = ThemeMode::Light;
    app.config.gpu_quality = GpuQualityMode::Eco;
    app.config.language = Language::Ja;
    ctx.begin_frame(vec2(430.0, 820.0), 2.0, 0.4, &[]);
    app.update(&mut ctx, &frame);
    ctx.end_frame();
}

#[test]
fn layout_settles_with_zero_flicker_across_all_pages_and_queue_drawer() {
    use gt_core::{MediaItem, MediaKind, QueueItem, RadioChip, Shelf, ShelfLayout};

    let (cmd_tx, _cmd_rx) = mpsc::channel::<AppCommand>();
    let (_ev_tx, ev_rx) = mpsc::channel::<AppEvent>();
    let waker: SharedWaker = Arc::new(Mutex::new(None));

    let mut app = GlassTubeApp::new(
        AppConfig::default(),
        None,
        AuthStatus::GuestPreview,
        cmd_tx,
        ev_rx,
        waker,
    );

    // Populate realistic tracks in Home & Queue + Radio Chips to stress-test FlexLayout settlement.
    let sample_items: Vec<MediaItem> = (0..10)
        .map(|i| MediaItem {
            kind: MediaKind::Song,
            title: format!("Very Long Song Title Number {i} (Deluxe Remaster)"),
            subtitle: format!("Awesome Band Name {i} • 1.2M plays • Great Album"),
            video_id: Some(format!("vid_{i:07}")),
            duration_text: Some("3:45".into()),
            artist_browse_id: Some(format!("UC_artist_{i}")),
            album_browse_id: Some(format!("MPREb_album_{i}")),
            ..Default::default()
        })
        .collect();
    app.home_feed.shelves.push(Shelf {
        title: "Quick picks".into(),
        strapline: Some("START RADIO FROM A SONG".into()),
        layout: ShelfLayout::List,
        items: sample_items.clone(),
        more_browse_id: Some("FEmusic_quick_picks".into()),
        more_browse_params: None,
    });
    // Populate realistic Explore feed: Moods & Genres grid, New Releases carousel with "See all",
    // Album Grid, and Trending Songs list!
    let mood_tiles: Vec<MediaItem> = [
        "New releases",
        "Charts",
        "Moods & genres",
        "Podcasts",
        "Chill",
        "Workout",
        "Focus",
        "Party",
    ]
    .into_iter()
    .enumerate()
    .map(|(i, name)| MediaItem {
        kind: MediaKind::MoodGenre,
        title: name.into(),
        subtitle: "Mood & Genre".into(),
        browse_id: Some(format!("FEmusic_mood_{i}")),
        browse_params: Some(format!("p_{i}")),
        ..Default::default()
    })
    .collect();
    app.explore_feed.shelves.push(Shelf {
        title: "Explore".into(),
        strapline: None,
        layout: ShelfLayout::Grid,
        items: mood_tiles.clone(),
        more_browse_id: None,
        more_browse_params: None,
    });
    app.explore_feed.shelves.push(Shelf {
        title: "New albums & singles".into(),
        strapline: Some("FRESH DROPS".into()),
        layout: ShelfLayout::Carousel,
        items: sample_items.clone(),
        more_browse_id: Some("FEmusic_new_releases_albums".into()),
        more_browse_params: None,
    });
    app.explore_feed.shelves.push(Shelf {
        title: "Featured Albums Grid".into(),
        strapline: None,
        layout: ShelfLayout::Grid,
        items: sample_items.clone(),
        more_browse_id: Some("FEmusic_charts".into()),
        more_browse_params: None,
    });
    app.explore_feed.shelves.push(Shelf {
        title: "Trending songs".into(),
        strapline: None,
        layout: ShelfLayout::List,
        items: sample_items.clone(),
        more_browse_id: Some("FEmusic_trending".into()),
        more_browse_params: None,
    });
    app.explore_feed.shelves.push(Shelf {
        title: "Moods & genres".into(),
        strapline: None,
        layout: ShelfLayout::Carousel,
        items: mood_tiles,
        more_browse_id: Some("FEmusic_moods_and_genres".into()),
        more_browse_params: None,
    });
    app.recap_report = gt_core::RecapReport {
        period: RecapPeriod::AllTime,
        total_plays: 42,
        total_secs: 9840,
        unique_tracks: 18,
        unique_artists: 7,
        current_streak_days: 5,
        longest_streak_days: 12,
        hour_distribution: [
            0, 0, 1, 0, 0, 0, 0, 2, 4, 6, 5, 3, 2, 4, 5, 3, 2, 1, 2, 1, 1, 0, 0, 0,
        ],
        weekday_distribution: [6, 8, 5, 7, 9, 4, 3],
        top_tracks: vec![gt_core::TopTrackStat {
            video_id: "vid_0000000".into(),
            title: "Tearing Through Me".into(),
            artist: "JamisonParker".into(),
            play_count: 9,
            total_secs: 1782,
        }],
        top_artists: vec![gt_core::TopArtistStat {
            artist: "JamisonParker".into(),
            play_count: 14,
            total_secs: 2800,
        }],
    };
    app.active_track = Some(sample_items[0].clone());
    app.queue.items = sample_items
        .into_iter()
        .enumerate()
        .map(|(idx, item)| QueueItem {
            queue_id: idx as u64 + 1,
            item,
        })
        .collect();
    app.queue.current_index = Some(0);
    app.queue.radio_chips = vec![
        RadioChip {
            label: "All".into(),
            params: None,
            is_selected: true,
        },
        RadioChip {
            label: "Familiar".into(),
            params: Some("fam".into()),
            is_selected: false,
        },
        RadioChip {
            label: "Discover".into(),
            params: Some("disc".into()),
            is_selected: false,
        },
    ];

    let mut ctx = Context::new();
    app.setup(&mut ctx);
    let frame = FrameInfo::default();
    let mut t = 0.0;

    let mut assert_settles = |label: &str, app: &mut GlassTubeApp, ctx: &mut Context| {
        for _ in 0..8 {
            t += 0.016;
            ctx.begin_frame(vec2(1280.0, 820.0), 1.0, t, &[]);
            app.update(ctx, &frame);
            ctx.end_frame();
        }
        assert!(
            !ctx.wants_relayout(),
            "layout failed to settle (would flicker!) on: {label}"
        );
    };

    for nav in NavSection::ALL {
        app.show_queue = false;
        app.show_immersive = false;
        app.show_signal_popover = false;
        app.show_command_palette = false;
        app.navigate_to(nav);
        assert_settles(nav.label(), &mut app, &mut ctx);
    }

    // Now test Up Next Queue drawer open alongside Home!
    app.navigate_to(NavSection::Home);
    app.show_queue = true;
    assert_settles("Home + Up Next Queue Drawer", &mut app, &mut ctx);

    // Test Immersive Now Playing + Queue Drawer!
    app.show_immersive = true;
    assert_settles("Immersive Now Playing + Queue Drawer", &mut app, &mut ctx);
    app.show_queue = false;
    assert_settles("Immersive Now Playing Solo", &mut app, &mut ctx);
    app.show_immersive = false;

    // Test Signal Path Popover & Command Palette!
    app.show_signal_popover = true;
    assert_settles("Signal Path Popover", &mut app, &mut ctx);
    app.show_signal_popover = false;

    app.show_command_palette = true;
    assert_settles("Command Palette", &mut app, &mut ctx);
    app.show_command_palette = false;

    // Stress-test Explore + seamless Liquid Glass Title Bar + extended Player Bar sliders
    // across maximize/restore transitions, both ListDensity modes, and multiple window widths!
    app.window_chrome = gt_platform::WindowChromeHandle::headless_custom_titlebar();
    app.playback.duration_ms = 215_000;
    app.playback.position_ms = 64_000;
    app.navigate_to(NavSection::Explore);
    for density in gt_core::ListDensity::ALL {
        app.config.list_density = density;
        for (w, h) in [
            (1920.0, 1080.0),
            (1220.0, 780.0),
            (1024.0, 700.0),
            (860.0, 560.0),
            (620.0, 780.0),
        ] {
            for show_q in [false, true] {
                app.show_queue = show_q;
                for _ in 0..8 {
                    t += 0.016;
                    ctx.begin_frame(vec2(w, h), 1.0, t, &[]);
                    app.update(&mut ctx, &frame);
                    ctx.end_frame();
                }
                assert!(
                    !ctx.wants_relayout(),
                    "Explore failed to settle at {w}x{h} (queue={show_q}, density={density:?})"
                );
            }
        }
    }
}

#[test]
fn browser_style_back_and_forward_navigation_history() {
    use gt_core::{DetailHeader, DetailPage, MediaKind};

    let (cmd_tx, _cmd_rx) = mpsc::channel::<AppCommand>();
    let (ev_tx, ev_rx) = mpsc::channel::<AppEvent>();
    let waker: SharedWaker = Arc::new(Mutex::new(None));

    let mut app = GlassTubeApp::new(
        AppConfig::default(),
        None,
        AuthStatus::GuestPreview,
        cmd_tx,
        ev_rx,
        waker,
    );
    let mut ctx = Context::new();
    app.setup(&mut ctx);

    assert_eq!(app.active_nav, NavSection::Home);
    assert!(!app.can_go_back());

    // Navigate Home -> Explore -> Open Album Detail -> Open Immersive Now Playing
    app.navigate_to(NavSection::Explore);
    assert_eq!(app.active_nav, NavSection::Explore);
    assert!(app.can_go_back());

    ev_tx
        .send(AppEvent::DetailLoaded {
            page: DetailPage {
                browse_id: "MPREb_test".into(),
                header: DetailHeader {
                    kind: MediaKind::Album,
                    title: "Sony Connect Session".into(),
                    subtitle: "JamisonParker • Album • 2004".into(),
                    second_subtitle: None,
                    description: None,
                    thumbnail_url: None,
                    play_playlist_id: None,
                    channel_id: None,
                    is_subscribed: None,
                    is_editable_playlist: false,
                },
                tracks: Vec::new(),
                shelves: Vec::new(),
                continuation: None,
            },
            append: false,
        })
        .expect("send detail");
    ctx.begin_frame(vec2(1220.0, 780.0), 1.0, 0.016, &[]);
    app.update(&mut ctx, &FrameInfo::default());
    ctx.end_frame();
    assert!(app.has_open_detail());

    app.show_immersive = true;

    // Back #1: closes Immersive overlay
    ev_tx.send(AppEvent::NavigateBack).expect("send back 1");
    ctx.begin_frame(vec2(1220.0, 780.0), 1.0, 0.032, &[]);
    app.update(&mut ctx, &FrameInfo::default());
    ctx.end_frame();
    assert!(!app.show_immersive);
    assert!(app.has_open_detail());

    // Back #2: pops Album Detail back to Explore
    assert!(app.go_back());
    assert!(!app.has_open_detail());
    assert_eq!(app.active_nav, NavSection::Explore);
    assert!(app.can_go_forward());

    // Back #3: navigates back from Explore to Home
    assert!(app.go_back());
    assert_eq!(app.active_nav, NavSection::Home);
    assert!(!app.can_go_back());

    // Forward #1: restores Explore
    assert!(app.go_forward());
    assert_eq!(app.active_nav, NavSection::Explore);

    // Forward #2: restores Album Detail
    assert!(app.go_forward());
    assert!(app.has_open_detail());
    assert_eq!(
        app.active_detail().map(|d| d.browse_id.as_str()),
        Some("MPREb_test")
    );
}

#[test]
fn typing_in_search_bar_never_triggers_single_key_shortcuts() {
    use rust_glass::input::{Event, Key};

    let (cmd_tx, cmd_rx) = mpsc::channel::<AppCommand>();
    let (_ev_tx, ev_rx) = mpsc::channel::<AppEvent>();
    let waker: SharedWaker = Arc::new(Mutex::new(None));

    let mut app = GlassTubeApp::new(
        AppConfig::default(),
        None,
        AuthStatus::GuestPreview,
        cmd_tx,
        ev_rx,
        waker,
    );
    app.navigate_to(NavSection::Search);

    let mut ctx = Context::new();
    app.setup(&mut ctx);
    let frame = FrameInfo::default();

    // Render one frame to lay out the Search TextEdit, then click directly inside it to focus!
    ctx.begin_frame(vec2(1220.0, 780.0), 1.0, 0.016, &[]);
    app.update(&mut ctx, &frame);
    ctx.end_frame();

    // Click inside the Search TextEdit (right of sidebar 228+28+20 = ~276, below heading ~74).
    let click_pt = vec2(360.0, 86.0);
    ctx.begin_frame(
        vec2(1220.0, 780.0),
        1.0,
        0.032,
        &[Event::PointerMoved(click_pt), Event::PointerDown],
    );
    app.update(&mut ctx, &frame);
    ctx.end_frame();
    ctx.begin_frame(vec2(1220.0, 780.0), 1.0, 0.048, &[Event::PointerUp]);
    app.update(&mut ctx, &frame);
    ctx.end_frame();

    // Drain any initial LoadRecentSearches command before typing.
    while cmd_rx.try_recv().is_ok() {}

    // Type every single-key shortcut letter (`f`, `l`, `q`, `n`, `p`, `m`, `s`, `r`, ` `)
    // into the focused Search bar and verify NONE trigger shortcuts!
    let mut t = 0.064;
    for ch in ['f', 'l', 'q', 'n', 'p', 'm', 's', 'r', ' '] {
        let key = if ch == ' ' { Key::Space } else { Key::Char(ch) };
        t += 0.016;
        ctx.begin_frame(
            vec2(1220.0, 780.0),
            1.0,
            t,
            &[Event::Key(key), Event::Text(ch.to_string())],
        );
        app.update(&mut ctx, &frame);
        ctx.end_frame();
    }

    assert_eq!(app.search_query, "flqnpmsr ");
    assert!(
        !app.show_immersive,
        "typing 'f' or 'l' in Search must NOT open Now Playing!"
    );
    assert!(
        !app.show_queue,
        "typing 'q' in Search must NOT toggle Up Next Queue!"
    );
    // Ensure no playback commands (TogglePlayPause/Next/Prev/Mute/Shuffle/Repeat) fired.
    while let Ok(cmd) = cmd_rx.try_recv() {
        assert!(
            matches!(cmd, AppCommand::FetchSearchSuggestions(_)),
            "unexpected command fired while typing in Search: {cmd:?}"
        );
    }
}

#[test]
fn search_prioritizes_official_music_over_youtube_videos() {
    use gt_core::{MediaKind, SearchFilter};
    use gt_innertube::parser::parse_search_page;

    let mock = serde_json::json!({
        "contents": {
            "tabbedSearchResultsRenderer": {
                "tabs": [{
                    "tabRenderer": {
                        "content": {
                            "sectionListRenderer": {
                                "contents": [
                                    {
                                        "musicShelfRenderer": {
                                            "title": { "runs": [{ "text": "Videos" }] },
                                            "contents": [{
                                                "musicResponsiveListItemRenderer": {
                                                    "flexColumns": [
                                                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Instant Crush (Official Video)", "navigationEndpoint": { "watchEndpoint": { "videoId": "a5uQMwRMHcs", "watchEndpointMusicSupportedConfigs": { "watchEndpointMusicConfig": { "musicVideoType": "MUSIC_VIDEO_TYPE_OMV" } } } } }] } } },
                                                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Daft Punk • 650M views" }] } } }
                                                    ]
                                                }
                                            }]
                                        }
                                    },
                                    {
                                        "musicShelfRenderer": {
                                            "title": { "runs": [{ "text": "Songs" }] },
                                            "contents": [{
                                                "musicResponsiveListItemRenderer": {
                                                    "flexColumns": [
                                                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Instant Crush", "navigationEndpoint": { "watchEndpoint": { "videoId": "khnokW3Mw24", "watchEndpointMusicSupportedConfigs": { "watchEndpointMusicConfig": { "musicVideoType": "MUSIC_VIDEO_TYPE_ATV" } } } } }] } } },
                                                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Daft Punk • Random Access Memories" }] } } }
                                                    ]
                                                }
                                            }]
                                        }
                                    }
                                ]
                            }
                        }
                    }
                }]
            }
        }
    });

    let page = parse_search_page("Instant Crush", SearchFilter::All, &mock);
    assert_eq!(page.shelves.len(), 2);
    assert_eq!(page.shelves[0].title, "Songs");
    assert_eq!(page.shelves[0].items[0].kind, MediaKind::Song);
    assert_eq!(page.shelves[1].title, "Videos");
    assert_eq!(page.shelves[1].items[0].kind, MediaKind::Video);
}

#[tokio::test]
#[ignore]
async fn live_probe_diag() {
    use gt_audio::ChunkedHttpSource;
    use gt_core::AudioQuality;
    use gt_resolver::{InnerTubePlayerResolver, StreamResolver};
    use std::sync::atomic::AtomicBool;
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;

    let http = reqwest::Client::new();
    let resolver = InnerTubePlayerResolver::new(http.clone());
    let stream = resolver
        .resolve_audio("khnokW3Mw24", AudioQuality::High, None)
        .await
        .expect("resolve audio");
    println!(
        "RESOLVED: itag={} codec={:?} mime={} len={:?} src={}",
        stream.itag, stream.codec, stream.mime_type, stream.content_length, stream.resolver_source
    );

    let rt = tokio::runtime::Handle::current();
    let stream_clone = stream.clone();
    let res = tokio::task::spawn_blocking(move || {
        let src = ChunkedHttpSource::open(
            http,
            rt,
            stream_clone.url.clone(),
            stream_clone.content_length,
            Arc::new(AtomicBool::new(false)),
        )
        .expect("open http source");
        let mss = MediaSourceStream::new(Box::new(src), Default::default());
        let mut hint = Hint::new();
        hint.with_extension(stream_clone.codec.container_hint());
        symphonia::default::get_probe().format(
            &hint,
            mss,
            &FormatOptions {
                enable_gapless: true,
                ..Default::default()
            },
            &MetadataOptions::default(),
        )
    })
    .await
    .expect("join");

    match res {
        Ok(probed) => println!("PROBE OK! tracks={}", probed.format.tracks().len()),
        Err(err) => panic!("EXACT SYMPHONIA PROBE ERROR: {err:?} -> {err}"),
    }
}
