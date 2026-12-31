//! GPU headless screenshot capture harness for GlassTube documentation & GitHub README.
//! Run manually with:
//! `cargo test -p gt-tests --test capture_screenshots -- --ignored --nocapture`

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};

use gt_artwork::ArtworkCache;
use gt_config::AppConfig;
use gt_core::{
    AccountProfile, AppCommand, AppEvent, AudioTelemetry, AuthStatus, DetailPage, DislikeStats,
    LyricLine, LyricsDocument, MediaKind, NavSection, PlaybackSnapshot, PlaybackStatus, QueueItem,
    RadioChip, RecapPeriod, RecapReport, SearchFilter, SignalPathInfo, TopArtistStat, TopTrackStat,
    TrackAnalysis, VisualizerMode,
};
use gt_innertube::InnerTubeClient;
use gt_platform::WindowChromeHandle;
use gt_ui::{GlassTubeApp, SharedWaker};
use image::{ImageBuffer, Rgba};
use parking_lot::Mutex;
use rust_glass::App;
use rust_glass::headless::Headless;

const WIDTH: u32 = 1440;
const HEIGHT: u32 = 900;

fn save_shot(host: &mut Headless, app: &mut GlassTubeApp, path: &PathBuf) {
    host.settle(app, 0.8);
    // Render one extra clean full frame for crisp optical glass capture.
    host.step(app, 1.0 / 60.0, &[]);
    let pixels = host.pixels();
    let img: ImageBuffer<Rgba<u8>, Vec<u8>> =
        ImageBuffer::from_raw(WIDTH, HEIGHT, pixels).expect("valid RGBA dimensions");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    img.save(path).expect("save screenshot PNG");
    println!("Saved {}", path.display());
}

#[tokio::test]
#[ignore = "captures live GPU screenshots into docs/screenshots/"]
async fn generate_six_readme_screenshots() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..");
    let out_dir = repo_root.join("docs").join("screenshots");
    std::fs::create_dir_all(&out_dir).expect("create docs/screenshots");

    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .expect("http client");
    let api = InnerTubeClient::new(http.clone(), None);
    let art_cache = Arc::new(ArtworkCache::new(
        http.clone(),
        std::env::temp_dir().join("glasstube_shot_art"),
    ));

    // Fetch live public YouTube Music Home, Explore, and a real Album detail page.
    let mut home_page = api.browse_home(None, None).await.expect("browse home");
    if let Some(cont) = home_page.continuation.clone()
        && let Ok(more) = api.browse_home(None, Some(&cont)).await
    {
        home_page.shelves.extend(more.shelves);
        home_page.continuation = more.continuation;
    }

    let explore_page = api.browse_explore(None).await.expect("browse explore");

    // Find a rich album to showcase in Album Detail & Now Playing (e.g. Daft Punk - Random Access Memories).
    let search_albums = api
        .search(
            "Daft Punk Random Access Memories",
            SearchFilter::Albums,
            None,
        )
        .await
        .expect("search album");
    let album_browse_id = search_albums
        .shelves
        .iter()
        .flat_map(|s| s.items.iter())
        .find_map(|i| {
            i.browse_id
                .as_ref()
                .filter(|b| b.starts_with("MPREb_"))
                .cloned()
        })
        .or_else(|| {
            explore_page
                .shelves
                .iter()
                .flat_map(|s| s.items.iter())
                .find_map(|i| {
                    i.browse_id
                        .as_ref()
                        .filter(|b| b.starts_with("MPREb_"))
                        .cloned()
                })
        })
        .expect("found an album browse ID");

    let album_detail: DetailPage = api
        .browse_detail(&album_browse_id, None, None)
        .await
        .expect("browse album detail");

    // Pick a crisp hero track from the album (e.g. track 3 or track 1).
    let hero_track = album_detail
        .tracks
        .get(2)
        .or_else(|| album_detail.tracks.first())
        .cloned()
        .expect("album has tracks");

    // Collect artwork URLs from Home, Explore, and Album Detail so every single image is loaded!
    let mut low_urls: HashSet<String> = HashSet::new();
    let mut high_urls: HashSet<String> = HashSet::new();
    if let Some(u) = hero_track.thumbnail_url.clone() {
        high_urls.insert(u);
    }
    if let Some(u) = album_detail.header.thumbnail_url.clone() {
        high_urls.insert(u);
    }
    for shelf in home_page
        .shelves
        .iter()
        .take(5)
        .chain(explore_page.shelves.iter().take(5))
    {
        for item in shelf.items.iter().take(12) {
            if let Some(u) = &item.thumbnail_url {
                low_urls.insert(u.clone());
            }
        }
    }
    for t in album_detail.tracks.iter().take(15) {
        if let Some(u) = &t.thumbnail_url {
            low_urls.insert(u.clone());
        }
    }

    let mut payloads = Vec::new();
    let mut tasks = Vec::new();
    for u in high_urls {
        low_urls.remove(&u);
        let c = Arc::clone(&art_cache);
        tasks.push(tokio::spawn(async move { c.fetch(&u, 1024).await.ok() }));
    }
    for u in low_urls {
        let c = Arc::clone(&art_cache);
        tasks.push(tokio::spawn(async move { c.fetch(&u, 320).await.ok() }));
    }
    for handle in tasks {
        if let Ok(Some(payload)) = handle.await {
            payloads.push(payload);
        }
    }
    println!("Preloaded {} real artwork covers", payloads.len());

    // Set up headless GPU renderer + GlassTubeApp.
    let mut host = Headless::new(WIDTH, HEIGHT, 1.0).expect("GPU headless renderer");
    println!("Rendering screenshots on {}", host.describe());

    let (cmd_tx, _cmd_rx) = mpsc::channel::<AppCommand>();
    let (ev_tx, ev_rx) = mpsc::channel::<AppEvent>();
    let waker: SharedWaker = Arc::new(Mutex::new(None));

    let demo_auth = AuthStatus::SignedIn {
        active_account: Some(AccountProfile {
            name: "GlassTube Listener".into(),
            handle: Some("@glasstube".into()),
            email: None,
            avatar_url: None,
            auth_user: "0".into(),
            page_id: None,
            is_brand_account: false,
            is_selected: true,
        }),
        accounts: Vec::new(),
        keyring_backend: "Windows Credential Manager".into(),
    };

    let mut app = GlassTubeApp::new(AppConfig::default(), None, demo_auth, cmd_tx, ev_rx, waker);
    app.window_chrome = WindowChromeHandle::headless_custom_titlebar();
    app.setup(&mut host.ctx);

    // Inject feeds, album detail, and all preloaded real artwork.
    ev_tx
        .send(AppEvent::HomeLoaded {
            page: home_page,
            append: false,
            chip_params: None,
        })
        .unwrap();
    ev_tx
        .send(AppEvent::ExploreLoaded {
            page: explore_page,
            append: false,
        })
        .unwrap();
    for p in payloads {
        ev_tx.send(AppEvent::ArtworkLoaded(p)).unwrap();
    }

    // Configure realistic active playback, Up Next queue, visualizer telemetry, synced lyrics, EQ, and Recap.
    app.active_track = Some(hero_track.clone());
    app.playback = PlaybackSnapshot {
        status: PlaybackStatus::Playing,
        position_ms: 94_000,
        duration_ms: 256_000,
        muted: false,
        output_device: Some("Default Output".into()),
        signal_path: SignalPathInfo {
            codec: "AAC".into(),
            sample_rate_hz: 48_000,
            bit_depth: None,
            bitrate_kbps: Some(256),
            bit_perfect_intact: false,
            source_label: "YouTube Music".into(),
        },
        ..Default::default()
    };
    app.config.volume = 0.78;

    app.queue.items = album_detail
        .tracks
        .iter()
        .take(10)
        .enumerate()
        .map(|(i, item)| QueueItem {
            queue_id: i as u64 + 1,
            item: item.clone(),
        })
        .collect();
    app.queue.current_index = Some(2.min(app.queue.items.len().saturating_sub(1)));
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
        RadioChip {
            label: "Deep cuts".into(),
            params: Some("deep".into()),
            is_selected: false,
        },
    ];

    // Live audio visualizer bands + smooth waveform for Now Playing screenshot.
    let mut bands = [0.0_f32; 32];
    for (i, b) in bands.iter_mut().enumerate() {
        let t = i as f32 / 31.0;
        let shape = (1.0 - t * 0.55) * (0.45 + 0.45 * (t * 9.5).sin().abs());
        *b = shape.clamp(0.12, 0.96);
    }
    let mut waveform = [0.0_f32; 64];
    for (i, w) in waveform.iter_mut().enumerate() {
        let t = i as f32 / 63.0 * std::f32::consts::TAU * 2.0;
        *w = (t.sin() * 0.6 + (t * 2.5).cos() * 0.25).clamp(-0.95, 0.95);
    }
    app.audio_telemetry = AudioTelemetry {
        bands,
        waveform,
        rms_left: 0.56,
        rms_right: 0.52,
        peak_energy: 0.78,
    };
    app.viz_smoothed = bands;
    app.viz_peaks = bands.map(|v| (v + 0.08).min(0.98));
    app.visualizer_mode = VisualizerMode::SpectrumBars;

    app.dislike_stats = Some(DislikeStats {
        likes: 1_842_000,
        dislikes: 18_400,
        rating: 4.9,
        view_count: 98_500_000,
    });
    let mk_line = |start_ms: u64, text: &str| LyricLine {
        start_ms,
        end_ms: None,
        text: text.into(),
        romanized: None,
        translated: None,
        words: Vec::new(),
    };
    app.lyrics = Some(LyricsDocument {
        video_id: hero_track.video_id.clone().unwrap_or_default(),
        source: "LRCLIB".into(),
        synced: true,
        is_instrumental: false,
        raw_lrc: None,
        lines: vec![
            mk_line(
                68_000,
                "My name is Giovanni Giorgio, but everybody calls me Giorgio",
            ),
            mk_line(82_000, "Once you free your mind about a concept of harmony"),
            mk_line(
                91_000,
                "And of music being correct, you can do whatever you want",
            ),
            mk_line(
                102_000,
                "So nobody told me what to do, and there was no preconception",
            ),
            mk_line(
                114_000,
                "We put a click on the 24-track which then was synced to the Moog modular",
            ),
            mk_line(126_000, "I knew that could be a sound of the future"),
            mk_line(138_000, "But I didn't realize how much impact it would be"),
        ],
    });

    // Studio Sound Lab EQ curve + BPM/Key analysis.
    app.sound_lab.eq_enabled = true;
    app.sound_lab.graphic_10_gains = [3.2, 2.4, 1.0, -0.5, 0.2, 1.2, 2.0, 2.6, 1.8, 1.4];
    app.sound_lab.bass_boost_db = 2.5;
    app.track_analysis = Some(TrackAnalysis {
        bpm: Some(113.0),
        musical_key: Some("A Minor".into()),
        camelot_key: Some("8A".into()),
        energy: 0.78,
    });

    // Rich Always-On Local Recap stats.
    app.recap_report = RecapReport {
        period: RecapPeriod::Last30Days,
        total_plays: 428,
        total_secs: 94_320,
        unique_tracks: 164,
        unique_artists: 52,
        current_streak_days: 19,
        longest_streak_days: 34,
        hour_distribution: [
            4, 2, 1, 0, 0, 1, 5, 14, 22, 31, 28, 24, 19, 26, 34, 38, 41, 35, 29, 24, 21, 16, 10, 7,
        ],
        weekday_distribution: [58, 64, 52, 71, 86, 54, 43],
        top_tracks: album_detail
            .tracks
            .iter()
            .take(5)
            .enumerate()
            .map(|(i, t)| TopTrackStat {
                video_id: t.video_id.clone().unwrap_or_default(),
                title: t.title.clone(),
                artist: t.split_artist_and_meta().0,
                play_count: 32 - i as u64 * 5,
                total_secs: (32 - i as u64 * 5) * 245,
            })
            .collect(),
        top_artists: vec![
            TopArtistStat {
                artist: "Daft Punk".into(),
                play_count: 96,
                total_secs: 23_400,
            },
            TopArtistStat {
                artist: "Nujabes".into(),
                play_count: 68,
                total_secs: 15_900,
            },
            TopArtistStat {
                artist: "Tame Impala".into(),
                play_count: 54,
                total_secs: 13_200,
            },
            TopArtistStat {
                artist: "Khruangbin".into(),
                play_count: 42,
                total_secs: 9_800,
            },
            TopArtistStat {
                artist: "HOME".into(),
                play_count: 36,
                total_secs: 7_400,
            },
        ],
    };

    // Drain all events & extract dynamic palette from the hero artwork.
    host.step(&mut app, 1.0 / 60.0, &[]);
    if let Some(url) = hero_track.thumbnail_url.as_deref() {
        app.active_palette = app.artwork.get_palette(url);
    }

    // 1. Home + 3-column Frosted Track Grid + Up Next Queue Drawer
    app.navigate_to(NavSection::Home);
    app.show_queue = true;
    app.show_immersive = false;
    save_shot(&mut host, &mut app, &out_dir.join("01-home.png"));

    // 2. Immersive Now Playing (Large High-Res Album Art + Spectrum Visualizer + Synced Lyrics)
    app.show_queue = false;
    app.show_immersive = true;
    save_shot(&mut host, &mut app, &out_dir.join("02-now-playing.png"));

    // 3. Album Detail Page (Crisp Cover Header + Frosted Tracklist + Dynamic Palette)
    app.show_immersive = false;
    ev_tx
        .send(AppEvent::DetailLoaded {
            page: album_detail,
            append: false,
        })
        .unwrap();
    host.step(&mut app, 1.0 / 60.0, &[]);
    save_shot(&mut host, &mut app, &out_dir.join("03-album-detail.png"));

    // 4. Explore Discovery (Moods & Genres + New Releases + Charts)
    app.navigate_to(NavSection::Explore);
    save_shot(&mut host, &mut app, &out_dir.join("04-explore.png"));

    // 5. Studio Sound Lab (scroll down slightly so Live Effects + Studio EQ Frequency Response Graph are centered!)
    app.navigate_to(NavSection::SoundLab);
    host.step(&mut app, 1.0 / 60.0, &[]);
    host.step(
        &mut app,
        1.0 / 60.0,
        &[
            rust_glass::input::Event::PointerMoved(rust_glass::vec2(720.0, 450.0)),
            rust_glass::input::Event::Scroll(rust_glass::vec2(0.0, -380.0)),
        ],
    );
    save_shot(&mut host, &mut app, &out_dir.join("05-sound-lab.png"));

    // Reset main scroll back to top for Recap
    host.step(
        &mut app,
        1.0 / 60.0,
        &[
            rust_glass::input::Event::PointerMoved(rust_glass::vec2(720.0, 450.0)),
            rust_glass::input::Event::Scroll(rust_glass::vec2(0.0, 600.0)),
        ],
    );
    // 6. Always-On Local Recap & Listen Together
    app.navigate_to(NavSection::Recap);
    save_shot(&mut host, &mut app, &out_dir.join("06-recap.png"));

    // Ensure MediaKind is used so no unused warnings if needed.
    let _ = MediaKind::Song;
}
