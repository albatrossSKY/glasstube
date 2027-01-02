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
        active_days_count: 9,
        avg_daily_mins: 18,
        peak_hour: Some(9),
        peak_weekday: Some(4),
        discovery_percent: 43,
        listening_persona: "Morning Ritualist · Curator".into(),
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
            share_percent: 21,
            ..Default::default()
        }],
        top_artists: vec![gt_core::TopArtistStat {
            artist: "JamisonParker".into(),
            play_count: 14,
            total_secs: 2800,
            unique_tracks: 4,
            top_track_video_id: Some("vid_0000000".into()),
            top_track_title: Some("Tearing Through Me".into()),
            share_percent: 28,
        }],
        recent_plays: vec![gt_core::RecentPlayStat {
            video_id: "vid_0000000".into(),
            title: "Tearing Through Me".into(),
            artist: "JamisonParker".into(),
            played_at: "2027-01-01T12:00:00Z".into(),
            duration_secs: 198,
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

#[test]
fn milestone9_queue_drag_drop_context_menu_and_glass_studio_e2e() {
    use gt_core::{GlassThemePreset, MediaItem, MediaKind, QueueItem, Shelf, ShelfLayout};
    use rust_glass::input::Event as GlassEvent;

    let (cmd_tx, cmd_rx) = mpsc::channel();
    let (_event_tx, event_rx) = mpsc::channel();
    let waker: SharedWaker = Arc::new(Mutex::new(None));
    let mut app = GlassTubeApp::new(
        AppConfig::default(),
        None,
        AuthStatus::GuestPreview,
        cmd_tx,
        event_rx,
        waker,
    );

    let items: Vec<MediaItem> = (0..4)
        .map(|i| MediaItem {
            kind: MediaKind::Song,
            title: format!("Track {i}"),
            subtitle: format!("Artist {i} • Album {i}"),
            video_id: Some(format!("vid_{i:07}")),
            artist_browse_id: Some(format!("UC_artist_{i}")),
            album_browse_id: Some(format!("MPREb_album_{i}")),
            ..Default::default()
        })
        .collect();

    app.home_feed.shelves = vec![Shelf {
        title: "Quick picks".into(),
        strapline: None,
        layout: ShelfLayout::List,
        items: items.clone(),
        more_browse_id: None,
        more_browse_params: None,
    }];
    app.active_track = Some(items[0].clone());
    app.queue.current_index = Some(0);
    app.queue.items = items
        .iter()
        .enumerate()
        .map(|(i, item)| QueueItem {
            queue_id: i as u64 + 1,
            item: item.clone(),
        })
        .collect();
    app.show_queue = true;

    let mut ctx = Context::new();
    app.setup(&mut ctx);
    let frame = FrameInfo::default();
    let mut t = 0.0;

    // Warm up layout
    for _ in 0..4 {
        t += 0.016;
        ctx.begin_frame(vec2(1280.0, 820.0), 1.0, t, &[]);
        app.update(&mut ctx, &frame);
        ctx.end_frame();
    }

    // 1. Simulate dragging queue item 0 down toward item 2 and releasing -> emits QueueMove
    app.queue_drag_from = Some(0);
    app.queue_drag_hover = Some(2);
    t += 0.016;
    // Pointer released (down == false) commits QueueMove { from: 0, to: 2 }
    ctx.begin_frame(vec2(1280.0, 820.0), 1.0, t, &[GlassEvent::PointerUp]);
    app.update(&mut ctx, &frame);
    ctx.end_frame();

    let mut moved = false;
    while let Ok(cmd) = cmd_rx.try_recv() {
        if matches!(cmd, AppCommand::QueueMove { from: 0, to: 2 }) {
            moved = true;
        }
    }
    assert!(moved, "releasing dragged queue item must emit QueueMove");
    assert!(app.queue_drag_from.is_none());

    // 2. Context menu settles cleanly with zero layout flicker and dismisses on outside click
    app.open_context_menu(items[0].clone(), vec2(420.0, 300.0), Some(1));
    for _ in 0..6 {
        t += 0.016;
        ctx.begin_frame(vec2(1280.0, 820.0), 1.0, t, &[]);
        app.update(&mut ctx, &frame);
        ctx.end_frame();
    }
    assert!(app.context_menu.is_some());
    assert!(
        !ctx.wants_relayout(),
        "open context menu must settle with zero flicker"
    );

    // Click far outside the context menu -> dismisses immediately
    t += 0.016;
    ctx.begin_frame(
        vec2(1280.0, 820.0),
        1.0,
        t,
        &[
            GlassEvent::PointerMoved(vec2(20.0, 20.0)),
            GlassEvent::PointerDown,
        ],
    );
    app.update(&mut ctx, &frame);
    ctx.end_frame();
    assert!(
        app.context_menu.is_none(),
        "clicking outside context menu must dismiss it"
    );

    // 3. All 5 Glass Studio presets settle cleanly on Settings with zero flicker
    app.show_queue = false;
    app.navigate_to(NavSection::Settings);
    for preset in GlassThemePreset::ALL {
        app.set_glass_theme(preset);
        for _ in 0..8 {
            t += 0.016;
            ctx.begin_frame(vec2(1280.0, 820.0), 1.0, t, &[]);
            app.update(&mut ctx, &frame);
            ctx.end_frame();
        }
        assert!(
            !ctx.wants_relayout(),
            "Settings + Glass Studio preset {:?} must settle with zero flicker",
            preset
        );
    }
}

#[test]
fn milestone10_visualizer_studio_cinema_and_immersive_modes_e2e() {
    use gt_core::{MediaItem, MediaKind, PlaybackStatus, VisualizerMode};
    use rust_glass::input::{Event as GlassEvent, Key};

    let (cmd_tx, _cmd_rx) = mpsc::channel();
    let (_event_tx, event_rx) = mpsc::channel();
    let waker: SharedWaker = Arc::new(Mutex::new(None));
    let mut app = GlassTubeApp::new(
        AppConfig::default(),
        None,
        AuthStatus::GuestPreview,
        cmd_tx,
        event_rx,
        waker,
    );
    app.visualizer_studio.prefer_cpu = true;
    app.active_track = Some(MediaItem {
        kind: MediaKind::Song,
        title: "Feedback Dream".into(),
        subtitle: "GlassTube Live • 128 BPM".into(),
        video_id: Some("viz_test_01".into()),
        ..Default::default()
    });
    app.playback.status = PlaybackStatus::Playing;
    app.audio_telemetry.bands = [0.6; 32];
    app.audio_telemetry.bands_64 = [0.6; 64];
    app.audio_telemetry.bass = 0.78;
    app.audio_telemetry.mids = 0.62;
    app.audio_telemetry.treble = 0.51;
    app.audio_telemetry.beat_energy = 0.85;
    app.audio_telemetry.estimated_bpm = 128.0;

    let mut ctx = Context::new();
    app.setup(&mut ctx);
    let frame = FrameInfo::default();
    let mut t = 0.0;

    // 1. Open Visualizer Studio (3-pane view) and confirm thumbnails, live frame, and zero relayout flicker
    app.navigate_to(NavSection::Visualizer);
    for _ in 0..8 {
        t += 0.016;
        ctx.begin_frame(vec2(1280.0, 820.0), 1.0, t, &[]);
        app.update(&mut ctx, &frame);
        ctx.end_frame();
    }
    assert!(
        app.visualizer_studio.frame_image_id.is_some(),
        "Visualizer Studio must upload a live rendered RGBA frame"
    );
    assert!(
        app.visualizer_studio
            .thumb_ids
            .iter()
            .all(|id| id.is_some()),
        "All 10 preset preview thumbnails must be generated and uploaded"
    );
    assert!(
        !ctx.wants_relayout(),
        "Visualizer Studio 3-pane layout must settle with zero flicker"
    );

    // 2. Enter Full-Screen Cinema Mode, verify HUD auto-hides after idle, and Escape exits cleanly
    app.set_visualizer_fullscreen(true);
    assert!(app.visualizer_studio.cinema_fullscreen);
    for _ in 0..4 {
        t += 0.016;
        ctx.begin_frame(vec2(1280.0, 820.0), 1.0, t, &[]);
        app.update(&mut ctx, &frame);
        ctx.end_frame();
    }
    assert!(app.visualizer_studio.cinema_fullscreen);

    // Simulate 4s idle -> HUD hides cleanly without panic or flicker
    app.visualizer_studio.hud_idle_secs = 4.0;
    t += 0.016;
    ctx.begin_frame(vec2(1280.0, 820.0), 1.0, t, &[]);
    app.update(&mut ctx, &frame);
    ctx.end_frame();

    // Press Escape -> exits Cinema Fullscreen cleanly
    t += 0.016;
    ctx.begin_frame(vec2(1280.0, 820.0), 1.0, t, &[GlassEvent::Key(Key::Escape)]);
    app.update(&mut ctx, &frame);
    ctx.end_frame();
    assert!(
        !app.visualizer_studio.cinema_fullscreen,
        "Escape must exit Full-Screen Cinema Mode"
    );

    // 3. Verify all 6 Immersive Now Playing visualizer modes (including CircularHalo & AuroraRibbons)
    app.show_immersive = true;
    for mode in VisualizerMode::ALL {
        app.visualizer_mode = mode;
        for _ in 0..6 {
            t += 0.016;
            ctx.begin_frame(vec2(1280.0, 820.0), 1.0, t, &[]);
            app.update(&mut ctx, &frame);
            ctx.end_frame();
        }
        assert!(
            !ctx.wants_relayout(),
            "Immersive Now Playing visualizer mode {:?} must settle cleanly",
            mode
        );
    }
}

#[test]
fn milestone11_ab_loop_autodj_time_pitch_silence_and_device_profiles_e2e() {
    use gt_core::{MediaItem, MediaKind, PlaybackStatus};
    use rust_glass::input::{Event as GlassEvent, Key};

    let (cmd_tx, cmd_rx) = mpsc::channel();
    let (_event_tx, event_rx) = mpsc::channel();
    let waker: SharedWaker = Arc::new(Mutex::new(None));
    let mut app = GlassTubeApp::new(
        AppConfig::default(),
        None,
        AuthStatus::GuestPreview,
        cmd_tx,
        event_rx,
        waker,
    );
    app.active_track = Some(MediaItem {
        kind: MediaKind::Song,
        title: "Deep House Live Set (1 Hour)".into(),
        subtitle: "DJ GlassTube • Club Mix".into(),
        video_id: Some("dj_mix_001".into()),
        ..Default::default()
    });
    app.playback.status = PlaybackStatus::Playing;
    app.playback.duration_ms = 3_600_000; // 60 min long-form DJ mix -> shows speed pill!
    app.playback.position_ms = 60_000;

    let mut ctx = Context::new();
    app.setup(&mut ctx);
    let frame = FrameInfo::default();
    let mut t = 0.0;

    // 1. Pressing '[' sets A marker at current position (60_000 ms)
    t += 0.016;
    ctx.begin_frame(
        vec2(1280.0, 820.0),
        1.0,
        t,
        &[GlassEvent::Key(Key::Char('['))],
    );
    app.update(&mut ctx, &frame);
    ctx.end_frame();

    let mut saw_a = false;
    while let Ok(cmd) = cmd_rx.try_recv() {
        if matches!(
            cmd,
            AppCommand::SetAbLoop {
                start_ms: Some(60_000),
                end_ms: None
            }
        ) {
            saw_a = true;
        }
    }
    assert!(saw_a, "pressing '[' must emit SetAbLoop start marker");

    // 2. Apply active A-B markers, WSOLA tempo/pitch, Skip Silence, and verify zero flicker on Sound Lab + Queue!
    app.playback.ab_loop_start_ms = Some(60_000);
    app.playback.ab_loop_end_ms = Some(120_000);
    app.sound_lab.speed = 1.25;
    app.sound_lab.preserve_pitch = true;
    app.sound_lab.pitch_semitones = -2.0;
    app.sound_lab.skip_silence = true;
    app.show_queue = true;
    app.navigate_to(NavSection::SoundLab);

    for _ in 0..8 {
        t += 0.016;
        ctx.begin_frame(vec2(1280.0, 820.0), 1.0, t, &[]);
        app.update(&mut ctx, &frame);
        ctx.end_frame();
    }
    assert!(
        !ctx.wants_relayout(),
        "Sound Lab + A-B Loop markers + Queue Auto-DJ button must settle with zero flicker"
    );
}

#[test]
fn milestone12_playlist_importer_and_release_radar_e2e() {
    use gt_core::{ImportMatchRow, ImportPreviewState, MediaItem, MediaKind, Shelf, ShelfLayout};

    let (cmd_tx, _cmd_rx) = mpsc::channel();
    let (event_tx, event_rx) = mpsc::channel();
    let waker: SharedWaker = Arc::new(Mutex::new(None));
    let mut app = GlassTubeApp::new(
        AppConfig::default(),
        None,
        AuthStatus::GuestPreview,
        cmd_tx,
        event_rx,
        waker,
    );

    let matched_track = MediaItem {
        kind: MediaKind::Song,
        title: "Digital Love".into(),
        subtitle: "Daft Punk • Discovery".into(),
        video_id: Some("4whD6uAryMs".into()),
        ..Default::default()
    };

    // 1. Deliver Release Radar shelf and confirm zero-flicker rendering on Home & Explore
    event_tx
        .send(AppEvent::ReleaseRadarLoaded(Some(Shelf {
            title: "New Releases from Your Artists".into(),
            strapline: Some("RELEASE RADAR".into()),
            layout: ShelfLayout::Carousel,
            items: vec![MediaItem {
                kind: MediaKind::Album,
                title: "Random Access Memories (10th Anniversary)".into(),
                subtitle: "Daft Punk • Album • 2023".into(),
                browse_id: Some("MPREb_ram10".into()),
                ..Default::default()
            }],
            more_browse_id: None,
            more_browse_params: None,
        })))
        .expect("send radar");

    // 2. Deliver Playlist Importer preview with matched & unmatched rows
    event_tx
        .send(AppEvent::ImportPreviewReady(ImportPreviewState {
            playlist_title: "Late Night Synth".into(),
            source_label: "Spotify".into(),
            rows: vec![
                ImportMatchRow {
                    source_title: "Digital Love".into(),
                    source_artist: "Daft Punk".into(),
                    matched: Some(matched_track),
                    confidence: 0.96,
                    selected: true,
                },
                ImportMatchRow {
                    source_title: "Obscure Demo Track".into(),
                    source_artist: "Unknown".into(),
                    matched: None,
                    confidence: 0.0,
                    selected: false,
                },
            ],
        }))
        .expect("send import preview");

    let mut ctx = Context::new();
    app.setup(&mut ctx);
    let frame = FrameInfo::default();
    let mut t = 0.0;

    for nav in [NavSection::Home, NavSection::Explore, NavSection::Library] {
        app.navigate_to(nav);
        app.show_playlist_importer = nav == NavSection::Library;
        for _ in 0..8 {
            t += 0.016;
            ctx.begin_frame(vec2(1280.0, 820.0), 1.0, t, &[]);
            app.update(&mut ctx, &frame);
            ctx.end_frame();
        }
        assert!(
            !ctx.wants_relayout(),
            "Milestone 12 view {:?} must settle with zero layout flicker",
            nav
        );
    }
    assert!(app.release_radar_shelf.is_some());
    assert!(app.import_preview.is_some());
}

#[test]
fn milestone13_tray_companion_controls_and_settings_e2e() {
    // 1. Verify procedural Liquid Glass tray/window icon generates valid RGBA pixels.
    let (w, h, rgba) = gt_platform::glasstube_icon_rgba(32);
    assert_eq!((w, h), (32, 32));
    assert_eq!(rgba.len(), 32 * 32 * 4);
    let center = (16 * 32 + 16) * 4;
    assert_eq!(rgba[center + 3], 255, "center pixel must be fully opaque");

    // 2. Verify Settings Desktop Companions card, Player Bar pills, and zero layout flicker.
    let (cmd_tx, _cmd_rx) = mpsc::channel();
    let (event_tx, event_rx) = mpsc::channel();
    let waker = Arc::new(parking_lot::Mutex::new(None));
    let cfg = AppConfig {
        close_to_tray: true,
        ..Default::default()
    };
    let mut app = GlassTubeApp::new(cfg, None, AuthStatus::GuestPreview, cmd_tx, event_rx, waker);

    event_tx
        .send(AppEvent::CompanionStatusChanged {
            mini_player_open: true,
            desktop_lyrics_open: true,
            lyrics_click_through: false,
        })
        .expect("send companion event");

    let mut ctx = Context::new();
    app.setup(&mut ctx);
    let frame = FrameInfo::default();
    let mut t = 0.0;

    app.navigate_to(NavSection::Settings);
    for _ in 0..8 {
        t += 0.016;
        ctx.begin_frame(vec2(1280.0, 820.0), 1.0, t, &[]);
        app.update(&mut ctx, &frame);
        ctx.end_frame();
    }
    assert!(
        !ctx.wants_relayout(),
        "Settings Desktop Companions & System Tray section must settle cleanly"
    );
    assert!(app.mini_player_open);
    assert!(app.desktop_lyrics_open);
    assert!(app.config.close_to_tray);
}

#[test]
fn milestone14_lan_remote_qr_code_and_obs_overlay_settings_e2e() {
    let (cmd_tx, _cmd_rx) = mpsc::channel();
    let (event_tx, event_rx) = mpsc::channel();
    let waker = Arc::new(parking_lot::Mutex::new(None));
    let cfg = AppConfig {
        remote_enabled: true,
        remote_port: 17990,
        remote_pin: "4242".into(),
        ..Default::default()
    };
    let mut app = GlassTubeApp::new(cfg, None, AuthStatus::GuestPreview, cmd_tx, event_rx, waker);

    event_tx
        .send(AppEvent::RemoteServerUpdated(gt_core::RemoteServerStatus {
            running: true,
            remote_url: "http://192.168.1.42:17990".into(),
            obs_overlay_url: "http://192.168.1.42:17990/overlay".into(),
            api_url: "http://192.168.1.42:17990/api/now-playing".into(),
            pin_required: true,
            error: None,
        }))
        .expect("send remote status");

    let mut ctx = Context::new();
    app.setup(&mut ctx);
    let frame = FrameInfo::default();
    let mut t = 0.0;

    app.navigate_to(NavSection::Settings);
    for _ in 0..8 {
        t += 0.016;
        ctx.begin_frame(vec2(1280.0, 820.0), 1.0, t, &[]);
        app.update(&mut ctx, &frame);
        ctx.end_frame();
    }
    assert!(
        !ctx.wants_relayout(),
        "Settings Phone LAN Remote + QR Code section must settle with zero flicker"
    );
    assert!(app.remote_status.running);
    assert!(app.remote_status.pin_required);
}

#[test]
fn milestone17_playback_health_banner_and_diagnostics_e2e() {
    let (cmd_tx, _cmd_rx) = mpsc::channel::<AppCommand>();
    let (event_tx, event_rx) = mpsc::channel::<AppEvent>();
    let waker: SharedWaker = Arc::new(Mutex::new(None));

    let mut app = GlassTubeApp::new(
        AppConfig::default(),
        None,
        AuthStatus::GuestPreview,
        cmd_tx,
        event_rx,
        waker,
    );

    event_tx
        .send(AppEvent::PlaybackUpdated(gt_core::PlaybackSnapshot {
            last_error: Some(
                "HTTP 403 Forbidden on https://rr1.googlevideo.com/videoplayback?sig=TOPSECRET"
                    .into(),
            ),
            ..Default::default()
        }))
        .expect("send error snapshot");
    event_tx
        .send(AppEvent::PlaybackHealthUpdated(
            gt_core::PlaybackHealthReport {
                healthy: true,
                checked_at_utc: "2026-12-31T12:00:00Z".into(),
                probe_video_id: "M7lc1UVf-VE".into(),
                resolver_source: Some("InnerTube/ANDROID_VR".into()),
                codec: Some("Opus".into()),
                itag: Some(251),
                bitrate_kbps: Some(128),
                http_status: Some(206),
                bytes_probed: 65536,
                container_valid: true,
                latency_ms: 412,
                summary: "Healthy — resolved Opus (128 kbps, itag 251) and verified 64 KB audio header in 412 ms.".into(),
                error_category: None,
                guidance: None,
            },
        ))
        .expect("send health report");

    let mut ctx = Context::new();
    app.setup(&mut ctx);
    let frame = FrameInfo::default();
    let mut t = 0.0;

    // Render Home with actionable error banner, then Settings with Playback Health & Diagnostics.
    for nav in [NavSection::Home, NavSection::Settings] {
        app.navigate_to(nav);
        for _ in 0..8 {
            t += 0.016;
            ctx.begin_frame(vec2(1280.0, 820.0), 1.0, t, &[]);
            app.update(&mut ctx, &frame);
            ctx.end_frame();
        }
        assert!(
            !ctx.wants_relayout(),
            "{nav:?} with Playback Health / error banner must settle with zero flicker"
        );
    }

    assert!(app.playback_health.as_ref().is_some_and(|h| h.healthy));
    assert!(app.last_playback_error.is_some());
}

#[test]
fn milestone18_wake_up_alarm_editor_and_banner_e2e() {
    let (cmd_tx, _cmd_rx) = mpsc::channel::<AppCommand>();
    let (event_tx, event_rx) = mpsc::channel::<AppEvent>();
    let waker: SharedWaker = Arc::new(Mutex::new(None));

    let mut app = GlassTubeApp::new(
        AppConfig::default(),
        None,
        AuthStatus::GuestPreview,
        cmd_tx,
        event_rx,
        waker,
    );

    event_tx
        .send(AppEvent::AlarmsLoaded(vec![gt_core::WakeAlarm {
            id: 1,
            label: "Morning Jazz".into(),
            enabled: true,
            hour: 7,
            minute: 15,
            days_mask: 0b001_1111,
            source_kind: gt_core::AlarmSourceKind::SearchRadio,
            source_id: "Morning Jazz Coffee".into(),
            source_title: "Morning Jazz Coffee".into(),
            fade_in_secs: 45,
            target_volume: 0.78,
            shuffle: true,
        }]))
        .expect("send alarms");
    event_tx
        .send(AppEvent::ActiveAlarmUpdated(Some(
            gt_core::ActiveAlarmState {
                alarm_id: 1,
                label: "Morning Jazz".into(),
                source_title: "Morning Jazz Coffee".into(),
                fade_progress: 0.45,
                snoozed_until_label: None,
            },
        )))
        .expect("send active alarm");

    let mut ctx = Context::new();
    app.setup(&mut ctx);
    let frame = FrameInfo::default();
    let mut t = 0.0;

    app.show_queue = true;
    app.show_alarm_editor = true;
    app.navigate_to(NavSection::Settings);
    for _ in 0..8 {
        t += 0.016;
        ctx.begin_frame(vec2(1280.0, 820.0), 1.0, t, &[]);
        app.update(&mut ctx, &frame);
        ctx.end_frame();
    }
    assert!(
        !ctx.wants_relayout(),
        "Settings Wake-Up Alarm editor + active alarm banner + Queue partner strip must settle with zero flicker"
    );
    assert_eq!(app.alarms.len(), 1);
    assert!(app.active_alarm.is_some());
}

#[test]
fn milestone19_cast_popover_and_controls_e2e() {
    let (cmd_tx, _cmd_rx) = mpsc::channel::<AppCommand>();
    let (event_tx, event_rx) = mpsc::channel::<AppEvent>();
    let waker: SharedWaker = Arc::new(Mutex::new(None));

    let mut app = GlassTubeApp::new(
        AppConfig::default(),
        None,
        AuthStatus::GuestPreview,
        cmd_tx,
        event_rx,
        waker,
    );

    let devices = vec![
        gt_core::CastDevice {
            id: "chromecast:nest-1".into(),
            name: "Living Room Nest Audio".into(),
            model: Some("Google Nest Audio".into()),
            protocol: gt_core::CastProtocol::Chromecast,
            host: "192.168.1.40".into(),
            port: 8009,
            control_url: None,
            rendering_control_url: None,
        },
        gt_core::CastDevice {
            id: "dlna:avr-1".into(),
            name: "Denon Home Theater".into(),
            model: Some("AVR-X3800H".into()),
            protocol: gt_core::CastProtocol::Dlna,
            host: "192.168.1.50".into(),
            port: 1400,
            control_url: Some("http://192.168.1.50:1400/AVTransport".into()),
            rendering_control_url: Some("http://192.168.1.50:1400/RenderingControl".into()),
        },
        gt_core::CastDevice {
            id: "airplay:hp-1".into(),
            name: "Studio Speakers".into(),
            model: Some("AirPlay Receiver".into()),
            protocol: gt_core::CastProtocol::AirPlay,
            host: "192.168.1.60".into(),
            port: 5000,
            control_url: None,
            rendering_control_url: None,
        },
    ];
    event_tx
        .send(AppEvent::CastStateUpdated(gt_core::CastState {
            scanning: false,
            active_device: Some(devices[0].clone()),
            devices,
            is_playing: true,
            position_ms: 42_000,
            duration_ms: 215_000,
            volume: 0.72,
            muted: false,
            status_note: Some("Casting \"Digital Love\" to Living Room Nest Audio".into()),
        }))
        .expect("send cast state");

    let mut ctx = Context::new();
    app.setup(&mut ctx);
    let frame = FrameInfo::default();
    let mut t = 0.0;

    app.show_cast_popover = true;
    for _ in 0..8 {
        t += 0.016;
        ctx.begin_frame(vec2(1280.0, 820.0), 1.0, t, &[]);
        app.update(&mut ctx, &frame);
        ctx.end_frame();
    }
    assert!(
        !ctx.wants_relayout(),
        "Cast to Speakers & TVs popover must settle with zero flicker"
    );
    assert_eq!(app.cast_state.devices.len(), 3);
    assert!(app.cast_state.active_device.is_some());
}

#[test]
fn offline_cache_shows_full_titles_and_local_links_with_zero_flicker() {
    let (cmd_tx, _cmd_rx) = mpsc::channel();
    let (event_tx, event_rx) = mpsc::channel();
    let waker = Arc::new(Mutex::new(None));

    let mut app = GlassTubeApp::new(
        AppConfig::default(),
        None,
        AuthStatus::GuestPreview,
        cmd_tx,
        event_rx,
        waker,
    );
    app.navigate_to(NavSection::Library);
    app.library_section = gt_ui::LibrarySection::OfflineCache;

    event_tx
        .send(AppEvent::OfflineCacheLoaded {
            entries: vec![
                gt_core::OfflineCacheEntry {
                    video_id: "vid_audiotree_1".into(),
                    title: "Fast Forward, Rewind - Audiotree Version (Full Unabridged Title)".into(),
                    artist: "Silent Engineer & Audiotree · 1.2M plays · 04:18".into(),
                    file_path: r"C:\Users\listener\AppData\Roaming\glasstube\GlassTube\data\offline_cache\vid_audiotree_1.opus".into(),
                    codec: AudioCodec::Opus,
                    sample_rate_hz: 48_000,
                    bitrate_bps: 160_000,
                    size_bytes: 3_880_000,
                    pinned: true,
                    last_accessed_at: "2027-01-01T00:00:00Z".into(),
                },
                gt_core::OfflineCacheEntry {
                    video_id: "vid_weatherman_2".into(),
                    title: "Weatherman".into(),
                    artist: "+44 · When Your Heart Stops Beating".into(),
                    file_path: r"C:\Users\listener\AppData\Roaming\glasstube\GlassTube\data\offline_cache\vid_weatherman_2.m4a".into(),
                    codec: AudioCodec::Aac,
                    sample_rate_hz: 44_100,
                    bitrate_bps: 256_000,
                    size_bytes: 4_400_000,
                    pinned: false,
                    last_accessed_at: "2027-01-01T00:00:00Z".into(),
                },
            ],
            stats: gt_core::OfflineCacheStats {
                total_entries: 2,
                pinned_entries: 1,
                total_bytes: 8_280_000,
                quota_bytes: 2 * 1024 * 1024 * 1024,
            },
        })
        .unwrap();

    for (w, h) in [(1440.0, 900.0), (860.0, 560.0)] {
        let mut ctx = Context::new();
        app.setup(&mut ctx);
        let frame = FrameInfo::default();
        let mut t = 0.0_f64;
        for _ in 0..8 {
            t += 0.016;
            ctx.begin_frame(vec2(w, h), 1.0, t, &[]);
            app.update(&mut ctx, &frame);
            ctx.end_frame();
        }
        assert!(
            !ctx.wants_relayout(),
            "Offline Cache view failed to settle at {w}x{h}"
        );
    }
}

#[tokio::test]
#[ignore = "live YouTube network probe run by scheduled playback-health workflow"]
async fn playback_health_live_probe() {
    let http = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(25))
        .build()
        .expect("reqwest client");
    let resolver = gt_resolver::CompositeResolver::new(http.clone());
    let report = gt_resolver::run_playback_health_check(&http, &resolver, None, None).await;
    println!("Live Playback Health Report: {report:#?}");
    assert!(
        report.healthy,
        "Live YouTube playback health probe failed: {}",
        report.summary
    );
    assert!(report.container_valid);
    assert!(report.bytes_probed >= 1024);
}

#[tokio::test]
#[ignore = "live YouTube offline download check"]
async fn live_offline_download_probe() {
    let http = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(5))
        .timeout(std::time::Duration::from_secs(18))
        .pool_max_idle_per_host(16)
        .tcp_nodelay(true)
        .build()
        .expect("reqwest client");
    let resolver = gt_resolver::CompositeResolver::new(http.clone());
    let stream = resolver
        .resolve("dQw4w9WgXcQ", gt_core::AudioQuality::High, None, false)
        .await
        .expect("resolve live stream");
    let temp_dir = std::env::temp_dir().join(format!(
        "gt_live_offline_probe_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let db = gt_db::Database::open_in_memory().await.unwrap();
    let mgr = gt_local::OfflineCacheManager::new(http, temp_dir.clone(), 256);
    let entry = mgr
        .cache_stream_with_artwork(
            &db,
            &stream,
            "Never Gonna Give You Up",
            "Rick Astley · Whenever You Need Somebody · 3:33",
            Some("https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg"),
            true,
        )
        .await
        .expect("live chunked offline download should succeed");
    println!(
        "Live offline download succeeded: {} bytes at {}",
        entry.size_bytes, entry.file_path
    );
    assert!(entry.size_bytes > 500_000);
    assert!(
        entry
            .file_path
            .ends_with("Rick Astley - Never Gonna Give You Up.m4a")
            || entry
                .file_path
                .ends_with("Rick Astley - Never Gonna Give You Up.webm"),
        "expected clean filename, got {}",
        entry.file_path
    );
    if entry.file_path.ends_with(".m4a") {
        let raw = std::fs::read(&entry.file_path).unwrap();
        assert!(
            !gt_local::is_fragmented_mp4(&raw),
            "saved m4a must not be fMP4"
        );
        assert_eq!(
            &raw[8..12],
            b"M4A ",
            "saved m4a must have standard M4A brand"
        );
        let probed = gt_local::probe_local_file(std::path::Path::new(&entry.file_path))
            .expect("lofty must parse remuxed M4A tags and audio properties");
        println!("Lofty probed live M4A: {probed:#?}");
        assert_eq!(probed.title, "Never Gonna Give You Up");
        assert_eq!(probed.artist, "Rick Astley");
        assert_eq!(probed.album.as_deref(), Some("Whenever You Need Somebody"));
        assert!(probed.duration_ms > 180_000);

        #[cfg(target_os = "windows")]
        {
            let ps_script = format!(
                "$s = New-Object -ComObject Shell.Application; $p = '{}'; $d = Split-Path $p; $f = Split-Path $p -Leaf; $ns = $s.Namespace($d); $it = $ns.ParseName($f); Write-Output ('TITLE=' + $ns.GetDetailsOf($it, 21)); Write-Output ('ARTIST=' + $ns.GetDetailsOf($it, 13)); Write-Output ('ALBUM=' + $ns.GetDetailsOf($it, 14)); Write-Output ('LENGTH=' + $ns.GetDetailsOf($it, 27))",
                entry.file_path.replace('\'', "''")
            );
            let out = std::process::Command::new("powershell")
                .args(["-NoProfile", "-Command", &ps_script])
                .output()
                .expect("run powershell shell check");
            let stdout = String::from_utf8_lossy(&out.stdout);
            println!("Windows Explorer Shell Properties:\n{stdout}");
            assert!(stdout.contains("TITLE=Never Gonna Give You Up"));
            assert!(stdout.contains("ARTIST=Rick Astley"));
            assert!(stdout.contains("ALBUM=Whenever You Need Somebody"));
        }
    }
    let _ = tokio::fs::remove_dir_all(&temp_dir).await;
}

#[test]
fn milestone20_playlist_intelligence_studio_settles() {
    use gt_core::{MediaItem, MediaKind};
    let (cmd_tx, _cmd_rx) = mpsc::channel();
    let (event_tx, event_rx) = mpsc::channel();
    let waker = Arc::new(Mutex::new(None));
    let mut app = GlassTubeApp::new(
        AppConfig::default(),
        None,
        AuthStatus::GuestPreview,
        cmd_tx,
        event_rx,
        waker,
    );
    app.active_nav = NavSection::SoundLab;

    let queue_items = vec![
        gt_core::QueueItem {
            queue_id: 1,
            item: MediaItem {
                kind: MediaKind::Song,
                title: "Opener (Ambient)".into(),
                subtitle: "Artist One".into(),
                video_id: Some("vid_pi_1".into()),
                ..Default::default()
            },
        },
        gt_core::QueueItem {
            queue_id: 2,
            item: MediaItem {
                kind: MediaKind::Song,
                title: "Peak Anthem".into(),
                subtitle: "Artist Two".into(),
                video_id: Some("vid_pi_2".into()),
                ..Default::default()
            },
        },
        gt_core::QueueItem {
            queue_id: 3,
            item: MediaItem {
                kind: MediaKind::Song,
                title: "Peak Anthem (Official Audio)".into(),
                subtitle: "Artist Two".into(),
                video_id: Some("vid_pi_dup".into()),
                ..Default::default()
            },
        },
        gt_core::QueueItem {
            queue_id: 4,
            item: MediaItem {
                kind: MediaKind::Song,
                title: "Smooth Cooldown".into(),
                subtitle: "Artist Three".into(),
                video_id: Some("vid_pi_4".into()),
                ..Default::default()
            },
        },
    ];

    let inputs: Vec<gt_dsp::IntelligenceTrackInput> = queue_items
        .iter()
        .enumerate()
        .map(|(i, q)| gt_dsp::IntelligenceTrackInput {
            queue_id: q.queue_id,
            video_id: q.item.video_id.clone(),
            title: q.item.title.clone(),
            artist: q.item.subtitle.clone(),
            duration_secs: Some(210),
            analysis: Some(gt_core::TrackAnalysis {
                bpm: Some(102.0 + (i as f32) * 8.0),
                camelot_key: Some(format!("{}A", 8 + (i % 3))),
                musical_key: Some("A Min".into()),
                energy: 0.25 + (i as f32) * 0.2,
            }),
        })
        .collect();
    let preview = gt_dsp::plan_playlist_intelligence(
        Some(&inputs[0]),
        &inputs[1..],
        gt_core::PlaylistIntelligenceConfig::default(),
    );
    assert_eq!(preview.removed_duplicate_queue_ids, vec![3]);
    assert_eq!(preview.tracks.len(), 3);

    event_tx
        .send(AppEvent::QueueUpdated(gt_core::QueueState {
            items: queue_items,
            current_index: Some(0),
            ..Default::default()
        }))
        .unwrap();
    event_tx
        .send(AppEvent::PlaylistIntelligencePreviewReady(preview))
        .unwrap();

    for (w, h) in [(1440.0, 900.0), (860.0, 560.0)] {
        let mut ctx = Context::new();
        app.setup(&mut ctx);
        let frame = FrameInfo::default();
        let mut t = 0.0_f64;
        for _ in 0..8 {
            t += 0.016;
            ctx.begin_frame(vec2(w, h), 1.0, t, &[]);
            app.update(&mut ctx, &frame);
            ctx.end_frame();
        }
        assert!(
            !ctx.wants_relayout(),
            "Sound Lab Playlist Intelligence Studio failed to settle at {w}x{h}"
        );
    }
}

#[test]
fn milestone21_discovery_engine_hub_settles() {
    use gt_core::{MediaItem, MediaKind};
    let (cmd_tx, _cmd_rx) = mpsc::channel();
    let (event_tx, event_rx) = mpsc::channel();
    let waker = Arc::new(Mutex::new(None));
    let mut app = GlassTubeApp::new(
        AppConfig::default(),
        None,
        AuthStatus::GuestPreview,
        cmd_tx,
        event_rx,
        waker,
    );
    app.active_nav = NavSection::Explore;

    let sample_song = MediaItem {
        kind: MediaKind::Song,
        title: "Midnight City".into(),
        subtitle: "M83".into(),
        video_id: Some("vid_disc_1".into()),
        ..Default::default()
    };
    let sample_album = MediaItem {
        kind: MediaKind::Album,
        title: "Fantasy".into(),
        subtitle: "M83 • Album • 2026".into(),
        browse_id: Some("MPREb_fantasy".into()),
        ..Default::default()
    };
    let sample_artist = MediaItem {
        kind: MediaKind::Artist,
        title: "The Midnight".into(),
        subtitle: "Artist".into(),
        browse_id: Some("UC_the_midnight".into()),
        ..Default::default()
    };

    let hub = gt_core::DiscoveryHubData {
        local_profile: gt_core::LocalDiscoveryProfile {
            total_history_plays: 142,
            unique_artists_count: 28,
            unique_tracks_count: 64,
            local_library_count: 12,
            favorite_artists: vec!["M83".into(), "Daft Punk".into()],
            seed_tracks: vec![],
            forgotten_favorites: vec![gt_core::DiscoveryTrack {
                item: sample_song.clone(),
                reason: "Last played 3 months ago · 14 plays".into(),
                play_count: 14,
                days_since_played: Some(92),
                is_local_first: true,
            }],
            unheard_in_years: vec![gt_core::DiscoveryTrack {
                item: sample_song.clone(),
                reason: "Haven't heard in 2 years".into(),
                play_count: 3,
                days_since_played: Some(740),
                is_local_first: true,
            }],
            local_playlists: vec![gt_core::DiscoveryPlaylist {
                id: "local_ff".into(),
                title: "Forgotten Favorites".into(),
                subtitle: "12 beloved tracks waiting for a comeback".into(),
                badge: "Local SQLite".into(),
                is_local_first: true,
                tracks: vec![sample_song.clone()],
            }],
        },
        similar_artists: vec![gt_core::SimilarArtistPick {
            artist: sample_artist,
            based_on_artist: "M83".into(),
            similarity_note: "Similar to M83".into(),
        }],
        recent_albums: vec![sample_album.clone()],
        history_recommendations: vec![gt_core::DiscoveryTrack {
            item: sample_song.clone(),
            reason: "Because you listen to Midnight City".into(),
            play_count: 0,
            days_since_played: None,
            is_local_first: false,
        }],
        discovery_playlists: vec![gt_core::DiscoveryPlaylist {
            id: "local_ff".into(),
            title: "Forgotten Favorites".into(),
            subtitle: "12 beloved tracks waiting for a comeback".into(),
            badge: "Local SQLite".into(),
            is_local_first: true,
            tracks: vec![sample_song.clone()],
        }],
        online_enriched: true,
        last_updated_label: "13:30".into(),
    };

    event_tx
        .send(AppEvent::DiscoveryHubLoaded(Box::new(hub)))
        .unwrap();
    event_tx
        .send(AppEvent::GenreExplorationLoaded(
            gt_core::GenreExplorationResult {
                genre: "Synthwave".into(),
                albums: vec![sample_album],
                tracks: vec![sample_song],
            },
        ))
        .unwrap();

    for tab in gt_ui::DiscoveryTab::ALL {
        app.discovery_tab = tab;
        for (w, h) in [(1440.0, 900.0), (860.0, 560.0)] {
            let mut ctx = Context::new();
            app.setup(&mut ctx);
            let frame = FrameInfo::default();
            let mut t = 0.0_f64;
            for _ in 0..8 {
                t += 0.016;
                ctx.begin_frame(vec2(w, h), 1.0, t, &[]);
                app.update(&mut ctx, &frame);
                ctx.end_frame();
            }
            assert!(
                !ctx.wants_relayout(),
                "Discovery Engine tab {tab:?} failed to settle at {w}x{h}"
            );
        }
    }
}

#[tokio::test]
async fn milestone23_multi_account_persistence_interrupted_save_and_logout_cleanup() {
    use std::collections::{BTreeMap, HashMap};

    use gt_auth::{
        AuthError, ChunkedSessionStore, KeyringKvBackend, SessionStore, merge_discovered_accounts,
    };
    use gt_core::{AccountProfile, AuthSession};

    #[derive(Default)]
    struct TestKv {
        entries: Mutex<HashMap<String, String>>,
        fail_on: Mutex<Option<usize>>,
        writes: Mutex<usize>,
    }

    impl KeyringKvBackend for TestKv {
        fn backend_name(&self) -> &'static str {
            "Milestone23 Test Keyring"
        }
        fn get(&self, key: &str) -> Result<Option<String>, AuthError> {
            Ok(self.entries.lock().get(key).cloned())
        }
        fn set(&self, key: &str, value: &str) -> Result<(), AuthError> {
            let mut w = self.writes.lock();
            *w += 1;
            if *self.fail_on.lock() == Some(*w) {
                return Err(AuthError::Keyring("simulated mid-save crash".into()));
            }
            self.entries
                .lock()
                .insert(key.to_string(), value.to_string());
            Ok(())
        }
        fn delete(&self, key: &str) -> Result<(), AuthError> {
            self.entries.lock().remove(key);
            Ok(())
        }
    }

    let store = ChunkedSessionStore::new(TestKv::default());
    let db = gt_db::Database::open_in_memory().await.unwrap();
    let temp_profile = std::env::temp_dir().join(format!(
        "gt_m23_auth_profile_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&temp_profile).unwrap();
    std::fs::write(temp_profile.join("Cookies"), b"webview_session_bytes").unwrap();

    // 1. Sign in with 2 accounts (Personal + Brand Account), big cookies forcing multi-chunk storage
    let mut cookies = BTreeMap::new();
    cookies.insert("SAPISID".into(), "sapisid_m23".into());
    cookies.insert("__Secure-3PAPISID".into(), "sapisid_m23".into());
    cookies.insert("__Secure-1PSID".into(), "a".repeat(800));
    cookies.insert("__Secure-3PSID".into(), "b".repeat(800));
    cookies.insert("LOGIN_INFO".into(), "c".repeat(700));
    let mut session = AuthSession::from_cookies(cookies);
    session.auth_user = "0".into();
    session.page_id = None;
    let personal = AccountProfile {
        name: "Personal Profile".into(),
        handle: Some("@personal".into()),
        email: Some("me@example.com".into()),
        avatar_url: Some("https://yt3.ggpht.com/p.jpg".into()),
        auth_user: "0".into(),
        page_id: None,
        is_brand_account: false,
        is_selected: true,
    };
    let brand = AccountProfile {
        name: "DJ Brand Channel".into(),
        handle: Some("@djbrand".into()),
        email: None,
        avatar_url: Some("https://yt3.ggpht.com/b.jpg".into()),
        auth_user: "0".into(),
        page_id: Some("9988776655".into()),
        is_brand_account: true,
        is_selected: false,
    };
    session.accounts = vec![personal.clone(), brand.clone()];

    store.save(&session).expect("initial multi-account save");
    db.save_accounts(&session.accounts).await.unwrap();

    // 2. Switch active account to Brand Account & simulate a partial single-account save to SQLite
    session.page_id = Some("9988776655".into());
    let mut brand_only_header = brand.clone();
    brand_only_header.is_selected = true;
    let merged = merge_discovered_accounts(
        &session.accounts,
        &[brand_only_header.clone()],
        &session.auth_user,
        session.page_id.as_deref(),
    );
    session.accounts = merged.clone();
    // Even if SQLite receives just the single active account, upsert preserves the personal profile!
    db.save_accounts(&[brand_only_header]).await.unwrap();
    let db_accounts = db.list_accounts().await.unwrap();
    assert_eq!(
        db_accounts.len(),
        2,
        "SQLite upsert must preserve both accounts"
    );
    assert_eq!(db_accounts[0].name, "DJ Brand Channel");
    assert!(db_accounts[0].is_selected);
    assert_eq!(db_accounts[1].name, "Personal Profile");
    assert!(!db_accounts[1].is_selected);

    // 3. Simulate an interrupted keyring save during cookie rotation -> old generation survives!
    *store.backend().writes.lock() = 0;
    *store.backend().fail_on.lock() = Some(2);
    let mut rotated = session.clone();
    rotated
        .cookies
        .insert("__Secure-1PSIDTS".into(), "rotated_token_fail".into());
    assert!(store.save(&rotated).is_err());

    // Simulate app restart after crash: load from keyring + merge with SQLite!
    let recovered = store
        .load()
        .unwrap()
        .expect("previous session must survive crash");
    assert_eq!(recovered.accounts.len(), 2);
    assert_eq!(recovered.primary_sapisid(), Some("sapisid_m23"));

    // 4. Now commit rotated + Brand Account selection cleanly and simulate restart!
    *store.backend().fail_on.lock() = None;
    rotated
        .cookies
        .insert("__Secure-1PSIDTS".into(), "rotated_token_ok".into());
    store.save(&rotated).expect("clean save succeeds");
    db.save_accounts(&rotated.accounts).await.unwrap();

    let restarted = store.load().unwrap().expect("reload after restart");
    let db_after_restart = db.list_accounts().await.unwrap();
    let hydrated = merge_discovered_accounts(
        &restarted.accounts,
        &db_after_restart,
        &restarted.auth_user,
        restarted.page_id.as_deref(),
    );
    assert_eq!(hydrated.len(), 2);
    assert_eq!(restarted.page_id.as_deref(), Some("9988776655"));
    assert_eq!(
        restarted
            .cookies
            .get("__Secure-1PSIDTS")
            .map(String::as_str),
        Some("rotated_token_ok")
    );
    assert_eq!(hydrated[0].name, "DJ Brand Channel");
    assert!(hydrated[0].is_selected);
    assert_eq!(
        hydrated[0].avatar_url.as_deref(),
        Some("https://yt3.ggpht.com/b.jpg")
    );
    assert_eq!(hydrated[1].name, "Personal Profile");
    assert_eq!(hydrated[1].email.as_deref(), Some("me@example.com"));

    // 5. Simulate Sign Out: scrub keyring, SQLite caches, InnerTubeClient, and WebView auth_profile!
    let innertube = gt_innertube::InnerTubeClient::new(reqwest::Client::new(), Some(restarted));
    assert!(innertube.is_authenticated());
    innertube.set_session(None);
    store.clear().expect("clear keyring");
    db.clear_user_caches().await.expect("clear user caches");
    std::fs::remove_dir_all(&temp_profile).expect("remove auth_profile");

    assert!(!innertube.is_authenticated());
    assert_eq!(store.backend().entries.lock().len(), 0);
    assert!(store.load().unwrap().is_none());
    assert!(db.list_accounts().await.unwrap().is_empty());
    assert!(!temp_profile.exists());
}

#[tokio::test]
async fn milestone24_bit_perfect_signal_path_and_offline_db_recovery_e2e() {
    // 1. Backwards-compatible SignalPathInfo deserialization (old JSON missing M24 fields).
    let legacy_json = r#"{
        "source_label": "YouTube Music",
        "codec": "Opus",
        "sample_rate_hz": 48000,
        "bit_depth": null,
        "bitrate_kbps": 160,
        "bit_perfect_intact": true
    }"#;
    let parsed: gt_core::SignalPathInfo =
        serde_json::from_str(legacy_json).expect("legacy SignalPathInfo JSON must deserialize");
    assert_eq!(parsed.sample_rate_hz, 48_000);
    assert!(parsed.bit_perfect_intact);
    assert_eq!(parsed.output_sample_rate_hz, None);
    assert!(!parsed.resampling_active);

    // 2. Verify Bit-Perfect evaluation across sample rates, DSP bypass, rate mismatch, and mono.
    let intact = gt_output::evaluate_bit_perfect_status(
        true,
        true,
        true,
        96_000,
        Some(96_000),
        2,
        "Reference DAC",
    );
    assert!(intact.intact);
    assert!(intact.reason.contains("96.0 kHz"));
    assert!(intact.reason.contains("Sound Lab bypassed"));

    let mono_broken = gt_output::evaluate_bit_perfect_status(
        true,
        true,
        false,
        48_000,
        Some(48_000),
        1,
        "Bluetooth HFP",
    );
    assert!(!mono_broken.intact);
    assert!(mono_broken.reason.contains("mono"));

    // 3. Combined Offline Library + SQLite corruption recovery E2E:
    //    Write valid offline cache file + DB record -> hot backup -> corrupt primary SQLite DB ->
    //    open_with_recovery -> audit_and_repair_cache verifies recovered entry against disk!
    let temp_dir = std::env::temp_dir().join(format!(
        "gt_m24_e2e_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let cache_dir = temp_dir.join("offline_cache");
    std::fs::create_dir_all(&cache_dir).unwrap();
    let source_db_path = temp_dir.join("source.db");
    let db_path = temp_dir.join("glasstube.db");
    let bak_path = temp_dir.join("glasstube.db.bak");

    let (db, recovered) = gt_db::Database::open_with_recovery(&source_db_path)
        .await
        .expect("open db");
    assert!(!recovered);

    let audio_path = cache_dir.join("Tycho - Awake.webm");
    let mut audio_bytes = vec![0x42u8; 8192];
    audio_bytes[0..4].copy_from_slice(&[0x1A, 0x45, 0xDF, 0xA3]); // WebM EBML magic
    std::fs::write(&audio_path, &audio_bytes).unwrap();

    db.upsert_offline_entry(&gt_core::OfflineCacheEntry {
        video_id: "vid_tycho_awake".into(),
        title: "Awake".into(),
        artist: "Tycho".into(),
        file_path: audio_path.to_string_lossy().into_owned(),
        codec: gt_core::AudioCodec::Opus,
        sample_rate_hz: 48_000,
        bitrate_bps: 160_000,
        size_bytes: audio_bytes.len() as u64,
        pinned: true,
        last_accessed_at: String::new(),
    })
    .await
    .unwrap();

    db.backup_to(&bak_path).await.expect("create hot backup");
    db.pool().close().await;
    drop(db);

    // Simulate power-loss corruption of primary DB + leftover `.part` download file.
    std::fs::write(&db_path, vec![0xFFu8; 4096]).unwrap();
    let stale_part = cache_dir.join(".interrupted.part");
    std::fs::write(&stale_part, b"half-written-stream").unwrap();

    let (recovered_db, was_recovered) = gt_db::Database::open_with_recovery(&db_path)
        .await
        .expect("auto-recover corrupted sqlite db");
    assert!(was_recovered);
    assert!(recovered_db.verify_integrity().await.unwrap().integrity_ok);

    let mgr = gt_local::OfflineCacheManager::new(reqwest::Client::new(), cache_dir.clone(), 256);
    let audit = mgr
        .audit_and_repair_cache(&recovered_db)
        .await
        .expect("audit recovered offline library");
    assert_eq!(audit.cleaned_part_files, 1);
    assert_eq!(audit.verified_ok_entries, 1);
    assert_eq!(audit.quarantined_corrupt_entries, 0);
    assert!(!stale_part.exists());

    let entries = recovered_db.list_offline_entries().await.unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].video_id, "vid_tycho_awake");
    recovered_db.pool().close().await;

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn milestone26_diagnostic_dashboard_renders_all_subsystems_and_settles() {
    let (cmd_tx, cmd_rx) = mpsc::channel::<AppCommand>();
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
    let frame = FrameInfo::default();

    // Navigating to Settings automatically triggers AppCommand::RefreshDiagnostics.
    app.navigate_to(NavSection::Settings);
    let mut requested_refresh = false;
    while let Ok(cmd) = cmd_rx.try_recv() {
        if matches!(cmd, AppCommand::RefreshDiagnostics) {
            requested_refresh = true;
        }
    }
    assert!(
        requested_refresh,
        "Settings navigation should automatically trigger RefreshDiagnostics"
    );

    // Feed a populated 6-subsystem SystemDiagnosticsSnapshot from the backend.
    let snap = gt_core::SystemDiagnosticsSnapshot {
        captured_at_utc: "2027-01-01T18:00:00Z".into(),
        playback_status: "Playing".into(),
        source_codec: "FLAC".into(),
        source_sample_rate_hz: 96_000,
        source_bitrate_kbps: Some(2840),
        output_sample_rate_hz: Some(96_000),
        output_sample_format: Some("F32".into()),
        output_channels: Some(2),
        resampling_active: false,
        dsp_bypassed: true,
        bit_perfect_requested: true,
        bit_perfect_intact: true,
        bit_perfect_reason: "Intact — 96.0 kHz unity gain (WASAPI Direct)".into(),
        active_output_device: "Reference USB DAC".into(),
        available_output_devices: vec!["Reference USB DAC".into(), "Studio Monitors".into()],
        active_resolver_source: Some("InnerTube/IOS_PRODUCER".into()),
        resolver_cached_entries: 6,
        resolver_cache_hits: 14,
        resolver_cache_misses: 4,
        resolver_visitor_data_present: true,
        resolver_clients: vec![
            gt_core::ResolverClientDiag {
                client_name: "IOS_PRODUCER".into(),
                attempts: 4,
                successes: 4,
                failures: 0,
                consecutive_failures: 0,
                cooldown_remaining_secs: 0,
            },
            gt_core::ResolverClientDiag {
                client_name: "ANDROID_VR".into(),
                attempts: 2,
                successes: 1,
                failures: 1,
                consecutive_failures: 0,
                cooldown_remaining_secs: 0,
            },
        ],
        cast_connected_device: Some("Living Room Nest Audio".into()),
        cast_discovered_count: 3,
        cast_proxy_running: true,
        cast_proxy_port: Some(41234),
        cast_proxy_active_connections: 1,
        cast_proxy_total_requests: 28,
        cast_proxy_rejected_over_limit: 0,
        cast_proxy_upstream_errors: 0,
        gpu_quality_mode: String::new(),
        visualizer_backend: String::new(),
        visualizer_gpu_accelerated: false,
        artwork_texture_count: 0,
        artwork_texture_bytes: 0,
        db_integrity_ok: true,
        db_foreign_key_violations: 0,
        offline_cached_tracks: 18,
        offline_pinned_tracks: 12,
        offline_bytes_used: 256 * 1024 * 1024,
        offline_quota_bytes: 2048 * 1024 * 1024,
        auth_state: "Signed In (2 account(s))".into(),
        keyring_backend: "Windows Credential Manager".into(),
    };
    ev_tx
        .send(AppEvent::DiagnosticsSnapshot(Box::new(snap)))
        .unwrap();

    // Render and confirm layout settles cleanly at both desktop and narrow sizes!
    for (w, h) in [(1360.0, 860.0), (860.0, 560.0)] {
        let mut t = 0.0_f64;
        for _ in 0..8 {
            t += 0.016;
            ctx.begin_frame(vec2(w, h), 1.0, t, &[]);
            app.update(&mut ctx, &frame);
            ctx.end_frame();
        }
        assert!(
            !ctx.wants_relayout(),
            "Diagnostic Dashboard failed to settle at {w}x{h}"
        );
    }

    let stored = app
        .system_diagnostics
        .as_ref()
        .expect("system diagnostics stored");
    assert!(!stored.gpu_quality_mode.is_empty());
    assert!(!stored.visualizer_backend.is_empty());
}
