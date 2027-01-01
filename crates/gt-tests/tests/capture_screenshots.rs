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
            ..Default::default()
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
    let mut bands_64 = [0.0_f32; 64];
    for (i, b) in bands_64.iter_mut().enumerate() {
        *b = bands[i / 2];
    }
    app.audio_telemetry = AudioTelemetry {
        bands,
        bands_64,
        waveform,
        rms_left: 0.56,
        rms_right: 0.52,
        peak_energy: 0.78,
        bass: 0.72,
        mids: 0.58,
        treble: 0.44,
        beat_energy: 0.68,
        estimated_bpm: 124.0,
        ..Default::default()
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
        active_days_count: 24,
        avg_daily_mins: 65,
        peak_hour: Some(16),
        peak_weekday: Some(4),
        discovery_percent: 38,
        listening_persona: "Afternoon Groover · Curator".into(),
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
                share_percent: (8 - i as u8).max(1),
                ..Default::default()
            })
            .collect(),
        top_artists: vec![
            TopArtistStat {
                artist: "Daft Punk".into(),
                play_count: 96,
                total_secs: 23_400,
                unique_tracks: 14,
                share_percent: 25,
                ..Default::default()
            },
            TopArtistStat {
                artist: "Nujabes".into(),
                play_count: 68,
                total_secs: 15_900,
                unique_tracks: 11,
                share_percent: 17,
                ..Default::default()
            },
            TopArtistStat {
                artist: "Tame Impala".into(),
                play_count: 54,
                total_secs: 13_200,
                unique_tracks: 9,
                share_percent: 14,
                ..Default::default()
            },
            TopArtistStat {
                artist: "Khruangbin".into(),
                play_count: 42,
                total_secs: 9_800,
                unique_tracks: 7,
                share_percent: 10,
                ..Default::default()
            },
            TopArtistStat {
                artist: "HOME".into(),
                play_count: 36,
                total_secs: 7_400,
                unique_tracks: 6,
                share_percent: 8,
                ..Default::default()
            },
        ],
        ..Default::default()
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

#[test]
#[ignore = "captures 3 live GPU visualizer screenshots for visual inspection"]
fn capture_visualizer_previews() {
    use std::path::Path;

    use gt_core::{DynamicPalette, MediaItem};

    let out_dir = PathBuf::from(std::env::var("GT_VIZ_OUT_DIR").unwrap_or_else(|_| {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/screenshots")
            .to_string_lossy()
            .into_owned()
    }));
    std::fs::create_dir_all(&out_dir).expect("create output dir");

    let (cmd_tx, _cmd_rx) = mpsc::channel();
    let (_ev_tx, ev_rx) = mpsc::channel();
    let waker: SharedWaker = Arc::new(Mutex::new(None));

    let cfg = AppConfig {
        dynamic_artwork_colors: true,
        glass_tint: 0.28,
        ..Default::default()
    };

    let mut app = GlassTubeApp::new(cfg, None, AuthStatus::GuestPreview, cmd_tx, ev_rx, waker);
    app.window_chrome = gt_platform::WindowChromeHandle::headless_custom_titlebar();
    app.active_track = Some(MediaItem {
        kind: MediaKind::Song,
        title: "Midnight City (Studio Master)".into(),
        subtitle: "M83 • Hurry Up, We're Dreaming".into(),
        video_id: Some("dX3k_QDnzHE".into()),
        duration_text: Some("4:03".into()),
        ..Default::default()
    });
    app.playback.status = PlaybackStatus::Playing;
    app.playback.duration_ms = 243_000;
    app.playback.position_ms = 86_000;
    app.active_palette = Some(DynamicPalette {
        primary: [0.95, 0.24, 0.66],
        secondary: [0.22, 0.68, 0.98],
    });

    let mut host = Headless::new(1440, 900, 1.0).expect("headless GPU host");
    println!("Headless Visualizer GPU: {}", host.describe());
    app.setup(&mut host.ctx);
    app.navigate_to(NavSection::Visualizer);

    let step_musical_frames =
        |host: &mut Headless, app: &mut GlassTubeApp, frames: usize, t0: f32| {
            for i in 0..frames {
                let t = t0 + i as f32 * 0.045;
                let mut bands_64 = [0.0f32; 64];
                let mut bands = [0.0f32; 32];
                let mut waveform = [0.0f32; 64];
                let beat = (t * 2.1).sin().max(0.0).powi(3);
                for b in 0..64 {
                    let f = b as f32 / 64.0;
                    let low_bump = (1.0 - f).powf(1.8) * (0.55 + 0.40 * beat);
                    let harmonic = 0.26 * (f * 14.0 - t * 2.4).sin().abs()
                        + 0.18 * (f * 27.0 + t * 1.7).cos().abs();
                    bands_64[b] = (low_bump + harmonic).clamp(0.08, 0.98);
                    if b < 32 {
                        bands[b] = bands_64[b];
                    }
                    waveform[b] = (f * std::f32::consts::TAU * 2.0 + t * 3.0).sin() * 0.62
                        + (f * std::f32::consts::TAU * 5.0 - t * 4.5).cos() * 0.26 * (0.5 + beat);
                }
                app.audio_telemetry = AudioTelemetry {
                    bands,
                    bands_64,
                    waveform,
                    rms_left: 0.64,
                    rms_right: 0.61,
                    peak_energy: 0.86,
                    bass: 0.72 + 0.24 * beat,
                    mids: 0.60,
                    treble: 0.52,
                    beat_energy: 0.35 + 0.60 * beat,
                    estimated_bpm: 124.0,
                    ..Default::default()
                };
                host.step(app, 1.0 / 60.0, &[]);
            }
        };

    let write_png = |host: &Headless, path: &Path| {
        let pixels = host.pixels();
        let img = image::RgbaImage::from_raw(1440, 900, pixels).expect("rgba buffer");
        img.save(path).expect("save png");
        println!("Saved {}", path.display());
    };

    // Shot 1: Feedback Dream — 3-Pane Visualizer Studio (Presets + Live WGSL Vortex + Controls)
    app.visualizer_studio
        .ensure_engine("feedback_dream")
        .select_preset_by_id("feedback_dream");
    app.set_visualizer_fullscreen(false);
    step_musical_frames(&mut host, &mut app, 45, 0.0);
    write_png(&host, &out_dir.join("viz-01-feedback-dream-studio.png"));

    // Shot 2: Smashing Acid Fractals — True Full-Screen Cinema Mode with Auto-Hiding Glass HUD
    app.visualizer_studio
        .ensure_engine("smashing_acid_fractals")
        .select_preset_by_id("smashing_acid_fractals");
    app.set_visualizer_fullscreen(true);
    app.visualizer_studio.hud_idle_secs = 0.2;
    step_musical_frames(&mut host, &mut app, 45, 2.5);
    app.visualizer_studio.hud_idle_secs = 0.2;
    host.step(&mut app, 1.0 / 60.0, &[]);
    write_png(&host, &out_dir.join("viz-02-acid-fractals-cinema.png"));

    // Shot 3: Vector Echoes — 3-Pane Visualizer Studio (3D Neon Waveform Depth Corridor)
    app.set_visualizer_fullscreen(false);
    app.visualizer_studio
        .ensure_engine("vector_echoes")
        .select_preset_by_id("vector_echoes");
    step_musical_frames(&mut host, &mut app, 45, 5.0);
    write_png(&host, &out_dir.join("viz-03-vector-echoes-studio.png"));
}

#[tokio::test]
#[ignore = "captures live GPU screenshots showcasing all v0.2.0 features into docs/screenshots/"]
async fn capture_v02_feature_screenshots() {
    use gt_core::{
        DynamicPalette, GlassThemePreset, ImportMatchRow, ImportPreviewState, MediaItem,
        RemoteServerStatus, Shelf, ShelfLayout,
    };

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
        std::env::temp_dir().join("glasstube_shot_art_v02"),
    ));

    // Fetch real public album artwork & songs so every card/track uses crisp genuine cover art.
    let search_albums = api
        .search(
            "Daft Punk Random Access Memories",
            SearchFilter::Albums,
            None,
        )
        .await
        .ok();
    let album_browse_id = search_albums.as_ref().and_then(|s| {
        s.shelves
            .iter()
            .flat_map(|sh| sh.items.iter())
            .find_map(|i| {
                i.browse_id
                    .as_ref()
                    .filter(|b| b.starts_with("MPREb_"))
                    .cloned()
            })
    });
    let album_detail = if let Some(bid) = album_browse_id {
        api.browse_detail(&bid, None, None).await.ok()
    } else {
        None
    };

    let hero_track = album_detail
        .as_ref()
        .and_then(|d| d.tracks.get(2).or_else(|| d.tracks.first()).cloned())
        .unwrap_or_else(|| MediaItem {
            kind: MediaKind::Song,
            title: "Giorgio by Moroder".into(),
            subtitle: "Daft Punk • Random Access Memories".into(),
            video_id: Some("zhl-Cs1-sG4".into()),
            duration_text: Some("9:04".into()),
            ..Default::default()
        });

    let mut art_urls: HashSet<String> = HashSet::new();
    if let Some(u) = &hero_track.thumbnail_url {
        art_urls.insert(u.clone());
    }
    if let Some(detail) = &album_detail {
        if let Some(u) = &detail.header.thumbnail_url {
            art_urls.insert(u.clone());
        }
        for t in detail.tracks.iter().take(12) {
            if let Some(u) = &t.thumbnail_url {
                art_urls.insert(u.clone());
            }
        }
    }
    let mut payloads = Vec::new();
    for u in art_urls {
        if let Ok(p) = art_cache.fetch(&u, 512).await {
            payloads.push(p);
        }
    }

    let mut host = Headless::new(WIDTH, HEIGHT, 1.0).expect("GPU headless renderer");
    println!("Rendering v0.2.0 screenshots on {}", host.describe());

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

    let cfg = AppConfig {
        glass_theme: GlassThemePreset::FrostedObsidian,
        dynamic_artwork_colors: true,
        close_to_tray: true,
        remote_enabled: true,
        remote_port: 17990,
        remote_pin: "4242".into(),
        ..Default::default()
    };

    let mut app = GlassTubeApp::new(cfg, None, demo_auth, cmd_tx, ev_rx, waker);
    app.window_chrome = WindowChromeHandle::headless_custom_titlebar();
    app.setup(&mut host.ctx);

    for p in payloads {
        ev_tx.send(AppEvent::ArtworkLoaded(p)).unwrap();
    }

    app.active_track = Some(hero_track.clone());
    app.playback = PlaybackSnapshot {
        status: PlaybackStatus::Playing,
        position_ms: 94_000,
        duration_ms: 256_000,
        muted: false,
        ab_loop_start_ms: Some(64_000),
        ab_loop_end_ms: Some(152_000),
        output_device: Some("Sennheiser HD 660S2 (WASAPI)".into()),
        signal_path: SignalPathInfo {
            codec: "FLAC".into(),
            sample_rate_hz: 96_000,
            bit_depth: Some(24),
            bitrate_kbps: Some(2840),
            bit_perfect_intact: false,
            source_label: "Local Hi-Res Match".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    app.selected_output_device = Some("Sennheiser HD 660S2 (WASAPI)".into());
    app.output_devices = vec![
        "Sennheiser HD 660S2 (WASAPI)".into(),
        "AirPods Pro 2".into(),
        "Studio Monitors".into(),
    ];
    app.mini_player_open = true;
    app.desktop_lyrics_open = true;
    app.remote_status = RemoteServerStatus {
        running: true,
        remote_url: "http://192.168.1.42:17990".into(),
        obs_overlay_url: "http://192.168.1.42:17990/overlay".into(),
        api_url: "http://192.168.1.42:17990/api/now-playing".into(),
        pin_required: true,
        error: None,
    };

    let queue_tracks: Vec<MediaItem> = album_detail
        .as_ref()
        .map(|d| d.tracks.iter().take(8).cloned().collect())
        .unwrap_or_else(|| vec![hero_track.clone()]);
    app.queue.items = queue_tracks
        .iter()
        .enumerate()
        .map(|(i, item)| QueueItem {
            queue_id: i as u64 + 1,
            item: item.clone(),
        })
        .collect();
    app.queue.current_index = Some(2.min(app.queue.items.len().saturating_sub(1)));

    // Musical FFT telemetry for Visualizer Studio & Live EQ indicators.
    let make_telemetry = |t: f32| {
        let mut bands_64 = [0.0f32; 64];
        let mut bands = [0.0f32; 32];
        let mut waveform = [0.0f32; 64];
        let beat = (t * 2.1).sin().max(0.0).powi(3);
        for b in 0..64 {
            let f = b as f32 / 64.0;
            let low_bump = (1.0 - f).powf(1.8) * (0.55 + 0.40 * beat);
            let harmonic =
                0.26 * (f * 14.0 - t * 2.4).sin().abs() + 0.18 * (f * 27.0 + t * 1.7).cos().abs();
            bands_64[b] = (low_bump + harmonic).clamp(0.08, 0.98);
            if b < 32 {
                bands[b] = bands_64[b];
            }
            waveform[b] = (f * std::f32::consts::TAU * 2.0 + t * 3.0).sin() * 0.62
                + (f * std::f32::consts::TAU * 5.0 - t * 4.5).cos() * 0.26 * (0.5 + beat);
        }
        AudioTelemetry {
            bands,
            bands_64,
            waveform,
            rms_left: 0.64,
            rms_right: 0.61,
            peak_energy: 0.86,
            bass: 0.72 + 0.24 * beat,
            mids: 0.60,
            treble: 0.52,
            beat_energy: 0.35 + 0.60 * beat,
            estimated_bpm: 124.0,
            ..Default::default()
        }
    };
    app.audio_telemetry = make_telemetry(1.2);
    app.active_palette = Some(DynamicPalette {
        primary: [0.95, 0.24, 0.66],
        secondary: [0.22, 0.68, 0.98],
    });

    // Shot 07: Visualizer Studio — 3-pane Feedback Dream
    app.navigate_to(NavSection::Visualizer);
    app.visualizer_studio
        .ensure_engine("feedback_dream")
        .select_preset_by_id("feedback_dream");
    app.set_visualizer_fullscreen(false);
    for i in 0..45 {
        app.audio_telemetry = make_telemetry(i as f32 * 0.045);
        host.step(&mut app, 1.0 / 60.0, &[]);
    }
    let pixels = host.pixels();
    image::RgbaImage::from_raw(WIDTH, HEIGHT, pixels)
        .unwrap()
        .save(out_dir.join("07-visualizer-studio.png"))
        .unwrap();
    println!("Saved 07-visualizer-studio.png");

    // Shot 08: Visualizer Cinema Mode — Full-Screen Smashing Acid Fractals with Glass HUD
    app.visualizer_studio
        .ensure_engine("smashing_acid_fractals")
        .select_preset_by_id("smashing_acid_fractals");
    app.set_visualizer_fullscreen(true);
    app.visualizer_studio.hud_idle_secs = 0.2;
    for i in 0..45 {
        app.audio_telemetry = make_telemetry(2.5 + i as f32 * 0.045);
        host.step(&mut app, 1.0 / 60.0, &[]);
    }
    app.visualizer_studio.hud_idle_secs = 0.2;
    host.step(&mut app, 1.0 / 60.0, &[]);
    let pixels = host.pixels();
    image::RgbaImage::from_raw(WIDTH, HEIGHT, pixels)
        .unwrap()
        .save(out_dir.join("08-visualizer-cinema.png"))
        .unwrap();
    println!("Saved 08-visualizer-cinema.png");

    // Exit fullscreen for desktop UI screenshots
    app.set_visualizer_fullscreen(false);

    // Shot 09: Sound Lab v0.2 (Per-Device AutoEq, WSOLA Speed/Pitch, Skip Silence, A-B Loop, Auto-DJ Queue)
    app.sound_lab.eq_enabled = true;
    app.sound_lab.graphic_10_gains = [2.8, 2.2, 0.9, -0.4, 0.3, 1.4, 2.1, 2.5, 1.7, 1.2];
    app.sound_lab.speed = 1.25;
    app.sound_lab.preserve_pitch = true;
    app.sound_lab.pitch_semitones = 2.0;
    app.sound_lab.skip_silence = true;
    app.track_analysis = Some(TrackAnalysis {
        bpm: Some(124.0),
        musical_key: Some("A Minor".into()),
        camelot_key: Some("8A".into()),
        energy: 0.82,
    });
    app.show_queue = true;
    app.navigate_to(NavSection::SoundLab);
    save_shot(&mut host, &mut app, &out_dir.join("09-sound-lab-v02.png"));

    // Shot 10: Library — Spotify / Apple Music Playlist Importer Match Preview
    app.show_queue = false;
    app.navigate_to(NavSection::Library);
    app.library_loading = false;
    app.library_feeds.insert(
        gt_core::LibraryTab::Playlists,
        gt_core::FeedPage {
            chips: Vec::new(),
            shelves: vec![Shelf {
                title: "Your Playlists".into(),
                strapline: None,
                layout: ShelfLayout::Carousel,
                items: queue_tracks.iter().take(4).cloned().collect(),
                more_browse_id: None,
                more_browse_params: None,
            }],
            continuation: None,
        },
    );
    app.show_playlist_importer = true;
    app.import_input_buf = "https://open.spotify.com/playlist/37i9dQZF1DXdLEN7aqioXM".into();
    app.import_preview = Some(ImportPreviewState {
        playlist_title: "Late Night Synthwave & French House".into(),
        source_label: "Spotify".into(),
        rows: vec![
            ImportMatchRow {
                source_title: "Giorgio by Moroder".into(),
                source_artist: "Daft Punk".into(),
                matched: Some(hero_track.clone()),
                confidence: 0.99,
                selected: true,
            },
            ImportMatchRow {
                source_title: "Midnight City".into(),
                source_artist: "M83".into(),
                matched: Some(MediaItem {
                    kind: MediaKind::Song,
                    title: "Midnight City".into(),
                    subtitle: "M83 • Hurry Up, We're Dreaming".into(),
                    video_id: Some("dX3k_QDnzHE".into()),
                    ..Default::default()
                }),
                confidence: 0.97,
                selected: true,
            },
            ImportMatchRow {
                source_title: "Resonance".into(),
                source_artist: "HOME".into(),
                matched: Some(MediaItem {
                    kind: MediaKind::Song,
                    title: "Resonance".into(),
                    subtitle: "HOME • Odyssey".into(),
                    video_id: Some("8GW6sLrK40k".into()),
                    ..Default::default()
                }),
                confidence: 0.95,
                selected: true,
            },
            ImportMatchRow {
                source_title: "Nightcall".into(),
                source_artist: "Kavinsky".into(),
                matched: Some(MediaItem {
                    kind: MediaKind::Song,
                    title: "Nightcall".into(),
                    subtitle: "Kavinsky • OutRun".into(),
                    video_id: Some("MV_3Dpw-BRY".into()),
                    ..Default::default()
                }),
                confidence: 0.98,
                selected: true,
            },
        ],
    });
    app.release_radar_shelf = Some(Shelf {
        title: "New Releases from Your Artists".into(),
        strapline: Some("RELEASE RADAR".into()),
        layout: ShelfLayout::Carousel,
        items: queue_tracks.into_iter().take(6).collect(),
        more_browse_id: None,
        more_browse_params: None,
    });
    save_shot(
        &mut host,
        &mut app,
        &out_dir.join("10-playlist-importer.png"),
    );

    // Shot 11: Settings — Desktop Companions, System Tray & Scannable Phone LAN Remote QR Code + OBS Overlay
    app.show_playlist_importer = false;
    app.navigate_to(NavSection::Settings);
    host.step(&mut app, 1.0 / 60.0, &[]);
    // Scroll down so Desktop Companions + Phone LAN Remote QR Code + OBS Overlay cards fill the viewport cleanly!
    host.step(
        &mut app,
        1.0 / 60.0,
        &[
            rust_glass::input::Event::PointerMoved(rust_glass::vec2(720.0, 450.0)),
            rust_glass::input::Event::Scroll(rust_glass::vec2(0.0, -1160.0)),
        ],
    );
    save_shot(
        &mut host,
        &mut app,
        &out_dir.join("11-companions-remote-qr.png"),
    );
}

#[test]
#[ignore = "captures live GPU screenshots showcasing v0.3.0 Cast, Wake-Up Alarm & Playback Health"]
fn capture_v03_feature_screenshots() {
    use gt_core::{BitPerfectStatus, GlassThemePreset, MediaItem, QueueState, RepeatMode};

    let out_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("docs")
        .join("screenshots");
    std::fs::create_dir_all(&out_dir).expect("create docs/screenshots");

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");

    let (home_feed, album_detail, art_payloads) = rt.block_on(async {
        let http = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(8))
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .expect("reqwest client");
        let api = InnerTubeClient::new(http.clone(), None);
        let home_feed = api.browse_home(None, None).await.unwrap_or_default();
        let album_detail = api
            .browse_detail("MPREb_4pL8gzRtw1p", None, None)
            .await
            .ok();

        let mut urls: Vec<String> = Vec::new();
        for s in &home_feed.shelves {
            for it in s.items.iter().take(8) {
                if let Some(u) = &it.thumbnail_url {
                    urls.push(u.clone());
                }
            }
        }
        if let Some(det) = &album_detail {
            for t in det.tracks.iter().take(6) {
                if let Some(u) = &t.thumbnail_url {
                    urls.push(u.clone());
                }
            }
        }
        urls.sort();
        urls.dedup();
        urls.truncate(18);

        let cache = ArtworkCache::new(
            http,
            std::env::temp_dir().join("glasstube-v03-shots-artwork"),
        );
        let mut payloads = Vec::new();
        for url in urls {
            if let Ok(p) = cache.fetch(&url, 512).await {
                payloads.push(p);
            }
        }
        (home_feed, album_detail, payloads)
    });

    let mut host = Headless::new(WIDTH, HEIGHT, 1.0).expect("GPU headless renderer");
    let (cmd_tx, _cmd_rx) = mpsc::channel::<AppCommand>();
    let (ev_tx, ev_rx) = mpsc::channel::<AppEvent>();
    let waker: SharedWaker = Arc::new(Mutex::new(None));

    let cfg = AppConfig {
        glass_theme: GlassThemePreset::FrostedObsidian,
        dynamic_artwork_colors: true,
        remote_enabled: true,
        remote_port: 17990,
        remote_pin: "482916".into(),
        ..Default::default()
    };

    let mut app = GlassTubeApp::new(cfg, None, AuthStatus::GuestPreview, cmd_tx, ev_rx, waker);
    app.window_chrome = gt_platform::WindowChromeHandle::headless_custom_titlebar();
    app.setup(&mut host.ctx);

    for p in art_payloads {
        let _ = ev_tx.send(AppEvent::ArtworkLoaded(p));
    }
    let _ = ev_tx.send(AppEvent::HomeLoaded {
        page: home_feed,
        append: false,
        chip_params: None,
    });

    let tracks_vec: Vec<MediaItem> = album_detail
        .as_ref()
        .map(|d| d.tracks.clone())
        .unwrap_or_default();
    let hero = tracks_vec
        .get(2)
        .or_else(|| tracks_vec.first())
        .cloned()
        .unwrap_or_else(|| MediaItem {
            kind: MediaKind::Song,
            title: "Giorgio by Moroder".into(),
            subtitle: "Daft Punk • Random Access Memories".into(),
            video_id: Some("zhl-Cs1-sG4".into()),
            ..Default::default()
        });
    let queue_items: Vec<QueueItem> = tracks_vec
        .iter()
        .take(8)
        .enumerate()
        .map(|(i, t)| QueueItem {
            queue_id: i as u64 + 1,
            item: t.clone(),
        })
        .collect();
    let _ = ev_tx.send(AppEvent::QueueUpdated(QueueState {
        items: queue_items,
        current_index: Some(2.min(tracks_vec.len().saturating_sub(1))),
        shuffle: false,
        repeat: RepeatMode::Off,
        autoplay: true,
        radio_chips: Vec::new(),
        active_radio_params: None,
        sleep_timer_remaining_secs: Some(24 * 60 + 15),
    }));
    let _ = ev_tx.send(AppEvent::PlaybackUpdated(PlaybackSnapshot {
        status: PlaybackStatus::Playing,
        position_ms: 94_000,
        duration_ms: 256_000,
        buffered_fraction: 0.9,
        muted: false,
        loudness_db: Some(-1.4),
        output_device: Some("Living Room Nest Audio (Cast)".into()),
        resolver_source: Some("InnerTube/ANDROID_VR".into()),
        bit_perfect_status: BitPerfectStatus::default(),
        signal_path: SignalPathInfo {
            source_label: "YouTube Music".into(),
            codec: "Opus".into(),
            sample_rate_hz: 48_000,
            bit_depth: None,
            bitrate_kbps: Some(160),
            bit_perfect_intact: false,
            ..Default::default()
        },
        ab_loop_start_ms: None,
        ab_loop_end_ms: None,
        last_error: None,
    }));

    // Shot 12: Cast to Speakers & TVs floating Liquid Glass popover (Chromecast + DLNA + AirPlay)
    let cast_devices = vec![
        gt_core::CastDevice {
            id: "chromecast:nest-living".into(),
            name: "Living Room Nest Audio".into(),
            model: Some("Google Nest Audio".into()),
            protocol: gt_core::CastProtocol::Chromecast,
            host: "192.168.1.42".into(),
            port: 8009,
            control_url: None,
            rendering_control_url: None,
        },
        gt_core::CastDevice {
            id: "dlna:denon-avr".into(),
            name: "Denon Home Theater".into(),
            model: Some("AVR-X3800H".into()),
            protocol: gt_core::CastProtocol::Dlna,
            host: "192.168.1.54".into(),
            port: 1400,
            control_url: Some("http://192.168.1.54:1400/AVTransport".into()),
            rendering_control_url: Some("http://192.168.1.54:1400/RenderingControl".into()),
        },
        gt_core::CastDevice {
            id: "airplay:studio-pair".into(),
            name: "Studio Speakers".into(),
            model: Some("AirPlay Receiver".into()),
            protocol: gt_core::CastProtocol::AirPlay,
            host: "192.168.1.68".into(),
            port: 5000,
            control_url: None,
            rendering_control_url: None,
        },
    ];
    let _ = ev_tx.send(AppEvent::CastStateUpdated(gt_core::CastState {
        scanning: false,
        active_device: Some(cast_devices[0].clone()),
        devices: cast_devices,
        is_playing: true,
        position_ms: 94_000,
        duration_ms: 256_000,
        volume: 0.74,
        muted: false,
        status_note: Some(format!(
            "Casting \"{}\" to Living Room Nest Audio",
            hero.title
        )),
    }));

    let _ = ev_tx.send(AppEvent::PlaybackHealthUpdated(
        gt_core::PlaybackHealthReport {
            healthy: true,
            checked_at_utc: "2026-12-31T13:37:00Z".into(),
            probe_video_id: "M7lc1UVf-VE".into(),
            resolver_source: Some("InnerTube/IOS_PRODUCER".into()),
            codec: Some("AAC".into()),
            itag: Some(140),
            bitrate_kbps: Some(129),
            http_status: Some(206),
            bytes_probed: 65536,
            container_valid: true,
            latency_ms: 384,
            summary: "Healthy — resolved AAC (129 kbps, itag 140) and verified 64 KB audio header in 384 ms.".into(),
            error_category: None,
            guidance: None,
        },
    ));
    let _ = ev_tx.send(AppEvent::AlarmsLoaded(vec![
        gt_core::WakeAlarm {
            id: 1,
            label: "Weekday Morning Coffee".into(),
            enabled: true,
            hour: 7,
            minute: 0,
            days_mask: 0b001_1111,
            source_kind: gt_core::AlarmSourceKind::Playlist,
            source_id: "VLPL_MORNING".into(),
            source_title: "Morning Acoustic & Lo-Fi".into(),
            fade_in_secs: 45,
            target_volume: 0.75,
            shuffle: true,
        },
        gt_core::WakeAlarm {
            id: 2,
            label: "Weekend Jazz Vinyl".into(),
            enabled: true,
            hour: 9,
            minute: 15,
            days_mask: 0b110_0000,
            source_kind: gt_core::AlarmSourceKind::SearchRadio,
            source_id: "Sunday Morning Jazz".into(),
            source_title: "Sunday Morning Jazz".into(),
            fade_in_secs: 90,
            target_volume: 0.65,
            shuffle: false,
        },
    ]));
    let _ = ev_tx.send(AppEvent::ActiveAlarmUpdated(Some(
        gt_core::ActiveAlarmState {
            alarm_id: 1,
            label: "Weekday Morning Coffee".into(),
            source_title: "Morning Acoustic & Lo-Fi".into(),
            fade_progress: 0.62,
            snoozed_until_label: None,
        },
    )));

    host.step(&mut app, 1.0 / 60.0, &[]);
    if let Some(url) = hero.thumbnail_url.as_deref() {
        app.active_palette = app.artwork.get_palette(url);
    }

    app.navigate_to(NavSection::Home);
    app.show_cast_popover = true;
    app.show_queue = false;
    save_shot(
        &mut host,
        &mut app,
        &out_dir.join("12-cast-speakers-tvs.png"),
    );

    // Shot 13: Settings — Playback Health Diagnostics & Wake-Up Alarm Scheduler
    app.show_cast_popover = false;
    app.show_alarm_editor = true;
    app.navigate_to(NavSection::Settings);
    host.step(&mut app, 1.0 / 60.0, &[]);
    host.step(
        &mut app,
        1.0 / 60.0,
        &[
            rust_glass::input::Event::PointerMoved(rust_glass::vec2(720.0, 450.0)),
            rust_glass::input::Event::Scroll(rust_glass::vec2(0.0, -2400.0)),
        ],
    );
    save_shot(
        &mut host,
        &mut app,
        &out_dir.join("13-wake-alarm-health-diagnostics.png"),
    );
}

#[tokio::test]
#[ignore = "captures v0.4-v0.5 GPU screenshots (Playlist Intelligence, Discovery Engine, Reworked Recap) into docs/screenshots/"]
async fn generate_v05_screenshots() {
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
        std::env::temp_dir().join("glasstube_shot_art_v05"),
    ));

    // Fetch real YouTube Music tracks & albums for authentic cover art in screenshots
    let search_songs = api
        .search(
            "Daft Punk M83 Tame Impala synthwave",
            SearchFilter::Songs,
            None,
        )
        .await
        .expect("search songs");
    let search_albums = api
        .search("M83 The Midnight Daft Punk", SearchFilter::Albums, None)
        .await
        .expect("search albums");
    let search_artists = api
        .search(
            "The Midnight Kavinsky Porter Robinson",
            SearchFilter::Artists,
            None,
        )
        .await
        .expect("search artists");

    let live_songs: Vec<gt_core::MediaItem> = search_songs
        .shelves
        .into_iter()
        .flat_map(|s| s.items)
        .filter(|i| i.video_id.is_some())
        .take(10)
        .collect();
    let live_albums: Vec<gt_core::MediaItem> = search_albums
        .shelves
        .into_iter()
        .flat_map(|s| s.items)
        .take(8)
        .collect();
    let live_artists: Vec<gt_core::MediaItem> = search_artists
        .shelves
        .into_iter()
        .flat_map(|s| s.items)
        .take(6)
        .collect();

    let (cmd_tx, _cmd_rx) = mpsc::channel::<AppCommand>();
    let (ev_tx, ev_rx) = mpsc::channel::<AppEvent>();
    let waker: SharedWaker = Arc::new(Mutex::new(None));

    let cfg = AppConfig {
        theme_mode: gt_core::ThemeMode::Dark,
        glass_theme: gt_core::GlassThemePreset::FrostedObsidian,
        dynamic_artwork_colors: true,
        ..Default::default()
    };

    let mut app = GlassTubeApp::new(
        cfg,
        None,
        AuthStatus::SignedIn {
            active_account: Some(AccountProfile {
                name: "GlassTube Listener".into(),
                handle: Some("@audiophile".into()),
                email: None,
                avatar_url: None,
                auth_user: "0".into(),
                page_id: None,
                is_brand_account: false,
                is_selected: true,
            }),
            accounts: vec![],
            keyring_backend: "OS Keyring".into(),
        },
        cmd_tx,
        ev_rx,
        waker,
    );
    app.window_chrome = WindowChromeHandle::headless_custom_titlebar();

    let mut host = Headless::new(WIDTH, HEIGHT, 1.0).expect("GPU headless renderer");
    app.setup(&mut host.ctx);

    // Pre-fetch artwork for all items so cards render crisply
    let mut urls: HashSet<String> = HashSet::new();
    for item in live_songs
        .iter()
        .chain(live_albums.iter())
        .chain(live_artists.iter())
    {
        if let Some(u) = item.thumbnail_url.as_deref() {
            urls.insert(u.to_string());
        }
    }
    for url in &urls {
        if let Ok(payload) = art_cache.fetch(url, 512).await {
            let _ = ev_tx.send(AppEvent::ArtworkLoaded(payload));
        }
    }
    if let Some(hero_url) = live_songs.first().and_then(|s| s.thumbnail_url.as_deref())
        && let Ok(payload) = art_cache.fetch(hero_url, 1200).await
    {
        let _ = ev_tx.send(AppEvent::ArtworkLoaded(payload));
    }

    // Build realistic queue + Playlist Intelligence preview
    let bpm_table = [
        98.0_f32, 108.0, 118.0, 124.0, 126.0, 128.0, 122.0, 112.0, 102.0, 94.0,
    ];
    let cam_table = ["8A", "8A", "9A", "9A", "10A", "10B", "9B", "9A", "8A", "7A"];
    let eng_table = [
        0.28_f32, 0.42, 0.60, 0.78, 0.88, 0.91, 0.76, 0.58, 0.44, 0.34,
    ];

    let queue_items: Vec<QueueItem> = live_songs
        .iter()
        .enumerate()
        .map(|(i, it)| QueueItem {
            queue_id: (i + 1) as u64,
            item: it.clone(),
        })
        .collect();

    let inputs: Vec<gt_dsp::IntelligenceTrackInput> = queue_items
        .iter()
        .enumerate()
        .map(|(i, q)| gt_dsp::IntelligenceTrackInput {
            queue_id: q.queue_id,
            video_id: q.item.video_id.clone(),
            title: q.item.title.clone(),
            artist: q.item.subtitle.clone(),
            duration_secs: Some(224),
            analysis: Some(TrackAnalysis {
                bpm: Some(bpm_table[i % bpm_table.len()]),
                camelot_key: Some(cam_table[i % cam_table.len()].into()),
                musical_key: Some(cam_table[i % cam_table.len()].into()),
                energy: eng_table[i % eng_table.len()],
            }),
        })
        .collect();

    let pi_cfg = gt_core::PlaylistIntelligenceConfig {
        curve: gt_core::EnergyCurvePreset::PeakArc,
        ..Default::default()
    };
    let pi_preview = if inputs.len() >= 2 {
        gt_dsp::plan_playlist_intelligence(Some(&inputs[0]), &inputs[1..], pi_cfg)
    } else {
        gt_core::PlaylistIntelligencePreview::default()
    };

    let _ = ev_tx.send(AppEvent::QueueUpdated(gt_core::QueueState {
        items: queue_items,
        current_index: Some(0),
        autoplay: true,
        ..Default::default()
    }));
    let _ = ev_tx.send(AppEvent::PlaybackUpdated(PlaybackSnapshot {
        status: PlaybackStatus::Playing,
        position_ms: 82_000,
        duration_ms: 243_000,
        buffered_fraction: 0.9,
        muted: false,
        loudness_db: Some(-1.2),
        output_device: Some("Studio DAC (48 kHz)".into()),
        resolver_source: Some("InnerTube/IOS_PRODUCER".into()),
        bit_perfect_status: gt_core::BitPerfectStatus::default(),
        signal_path: SignalPathInfo {
            source_label: "YouTube Music".into(),
            codec: "AAC".into(),
            sample_rate_hz: 48_000,
            bit_depth: None,
            bitrate_kbps: Some(256),
            bit_perfect_intact: false,
            ..Default::default()
        },
        ab_loop_start_ms: None,
        ab_loop_end_ms: None,
        last_error: None,
    }));
    let _ = ev_tx.send(AppEvent::TrackAnalysisLoaded {
        video_id: live_songs
            .first()
            .and_then(|s| s.video_id.clone())
            .unwrap_or_default(),
        analysis: TrackAnalysis {
            bpm: Some(124.0),
            camelot_key: Some("9A".into()),
            musical_key: Some("E Min".into()),
            energy: 0.78,
        },
    });
    let _ = ev_tx.send(AppEvent::PlaylistIntelligencePreviewReady(pi_preview));

    // Shot 14: Sound Lab — Advanced Playlist Intelligence Studio (scroll straight to the card!)
    app.navigate_to(NavSection::SoundLab);
    host.step(&mut app, 1.0 / 60.0, &[]);
    if let Some(hero_url) = live_songs.first().and_then(|s| s.thumbnail_url.as_deref()) {
        app.active_palette = app.artwork.get_palette(hero_url);
    }
    host.step(
        &mut app,
        1.0 / 60.0,
        &[
            rust_glass::input::Event::PointerMoved(rust_glass::vec2(720.0, 450.0)),
            rust_glass::input::Event::Scroll(rust_glass::vec2(0.0, -2100.0)),
        ],
    );
    save_shot(
        &mut host,
        &mut app,
        &out_dir.join("14-playlist-intelligence.png"),
    );

    // Shot 15: Explore — Local-First Music Discovery Engine
    let forgotten: Vec<gt_core::DiscoveryTrack> = live_songs
        .iter()
        .take(5)
        .enumerate()
        .map(|(i, it)| gt_core::DiscoveryTrack {
            item: it.clone(),
            reason: format!("Last played {} months ago · {} plays", i + 2, 16 - i * 2),
            play_count: (16 - i * 2) as u64,
            days_since_played: Some(((i + 2) * 30) as u64),
            is_local_first: true,
        })
        .collect();
    let unheard: Vec<gt_core::DiscoveryTrack> = live_songs
        .iter()
        .skip(3)
        .take(5)
        .enumerate()
        .map(|(i, it)| gt_core::DiscoveryTrack {
            item: it.clone(),
            reason: if i == 0 {
                "Haven't heard in 2 years".into()
            } else if i == 1 {
                "Unplayed Local Hi-Res · 96.0 kHz".into()
            } else {
                format!("Haven't heard in over a year · {} plays", i + 1)
            },
            play_count: (i + 1) as u64,
            days_since_played: Some(420 + (i as u64) * 90),
            is_local_first: true,
        })
        .collect();
    let history_recs: Vec<gt_core::DiscoveryTrack> = live_songs
        .iter()
        .skip(2)
        .take(6)
        .map(|it| gt_core::DiscoveryTrack {
            item: it.clone(),
            reason: "Because you listen to Midnight City".into(),
            play_count: 0,
            days_since_played: None,
            is_local_first: false,
        })
        .collect();
    let similar_artists: Vec<gt_core::SimilarArtistPick> = live_artists
        .iter()
        .take(6)
        .enumerate()
        .map(|(i, a)| {
            let base = if i % 2 == 0 { "M83" } else { "Daft Punk" };
            gt_core::SimilarArtistPick {
                artist: a.clone(),
                based_on_artist: base.into(),
                similarity_note: format!("Similar to {base}"),
            }
        })
        .collect();
    let discovery_playlists = vec![
        gt_core::DiscoveryPlaylist {
            id: "local_ff".into(),
            title: "Forgotten Favorites".into(),
            subtitle: "14 beloved tracks waiting for a comeback".into(),
            badge: "Local SQLite".into(),
            is_local_first: true,
            tracks: live_songs.clone(),
        },
        gt_core::DiscoveryPlaylist {
            id: "local_tc".into(),
            title: "Time Capsule Mix".into(),
            subtitle: "12 long-unheard gems & unplayed local Hi-Res files".into(),
            badge: "Time Capsule".into(),
            is_local_first: true,
            tracks: live_songs.clone(),
        },
        gt_core::DiscoveryPlaylist {
            id: "local_deep".into(),
            title: "Deep Cuts Rediscovery".into(),
            subtitle: "18 under-played tracks across 15 artists".into(),
            badge: "Local SQLite".into(),
            is_local_first: true,
            tracks: live_songs.clone(),
        },
        gt_core::DiscoveryPlaylist {
            id: "hybrid_radar".into(),
            title: "Listening-History Radar".into(),
            subtitle: "20 fresh picks seeded from your SQLite taste profile".into(),
            badge: "Hybrid Radio".into(),
            is_local_first: false,
            tracks: live_songs.clone(),
        },
    ];

    let hub = gt_core::DiscoveryHubData {
        local_profile: gt_core::LocalDiscoveryProfile {
            total_history_plays: 486,
            unique_artists_count: 74,
            unique_tracks_count: 218,
            local_library_count: 64,
            favorite_artists: vec!["M83".into(), "Daft Punk".into(), "Tame Impala".into()],
            seed_tracks: vec![],
            forgotten_favorites: forgotten,
            unheard_in_years: unheard,
            local_playlists: discovery_playlists.iter().take(3).cloned().collect(),
        },
        similar_artists,
        recent_albums: live_albums.clone(),
        history_recommendations: history_recs,
        discovery_playlists,
        online_enriched: true,
        last_updated_label: "13:45".into(),
    };
    let _ = ev_tx.send(AppEvent::DiscoveryHubLoaded(Box::new(hub)));
    app.discovery_tab = gt_ui::DiscoveryTab::Overview;
    app.navigate_to(NavSection::Explore);
    host.step(
        &mut app,
        1.0 / 60.0,
        &[
            rust_glass::input::Event::PointerMoved(rust_glass::vec2(720.0, 450.0)),
            rust_glass::input::Event::Scroll(rust_glass::vec2(0.0, 6000.0)),
        ],
    );
    save_shot(
        &mut host,
        &mut app,
        &out_dir.join("15-discovery-engine.png"),
    );

    // Shot 06 (Refreshed): Reworked Interactive Recap Studio
    let top_tracks: Vec<TopTrackStat> = live_songs
        .iter()
        .take(6)
        .enumerate()
        .map(|(i, s)| TopTrackStat {
            video_id: s.video_id.clone().unwrap_or_default(),
            title: s.title.clone(),
            artist: s.subtitle.clone(),
            play_count: (32 - i * 4) as u64,
            total_secs: ((32 - i * 4) * 230) as u64,
            last_played_at: Some("2027-01-01T18:30:00Z".into()),
            share_percent: (28 - i * 4).max(6) as u8,
        })
        .collect();
    let top_artists: Vec<TopArtistStat> = live_songs
        .iter()
        .take(5)
        .enumerate()
        .map(|(i, s)| TopArtistStat {
            artist: s
                .subtitle
                .split(['•', '·'])
                .next()
                .unwrap_or(&s.subtitle)
                .trim()
                .to_string(),
            play_count: (58 - i * 9) as u64,
            total_secs: ((58 - i * 9) * 225) as u64,
            unique_tracks: (14 - i * 2) as u64,
            top_track_video_id: s.video_id.clone(),
            top_track_title: Some(s.title.clone()),
            share_percent: (32 - i * 5).max(8) as u8,
        })
        .collect();
    let recent_plays: Vec<gt_core::RecentPlayStat> = live_songs
        .iter()
        .take(5)
        .map(|s| gt_core::RecentPlayStat {
            video_id: s.video_id.clone().unwrap_or_default(),
            title: s.title.clone(),
            artist: s.subtitle.clone(),
            played_at: "2027-01-01T18:30:00Z".into(),
            duration_secs: 232,
        })
        .collect();
    let recap = RecapReport {
        period: RecapPeriod::Last30Days,
        total_plays: 486,
        total_secs: 109_800,
        unique_tracks: 218,
        unique_artists: 74,
        current_streak_days: 14,
        longest_streak_days: 29,
        active_days_count: 26,
        avg_daily_mins: 70,
        peak_hour: Some(21),
        peak_weekday: Some(4),
        discovery_percent: 64,
        listening_persona: "Golden-Hour Listener · Curator".into(),
        top_artists,
        top_tracks,
        recent_plays,
        hour_distribution: [
            4, 2, 1, 0, 0, 2, 5, 9, 14, 18, 22, 26, 30, 28, 32, 36, 42, 48, 54, 62, 68, 74, 52, 24,
        ],
        weekday_distribution: [58, 64, 70, 76, 94, 82, 42],
    };
    let _ = ev_tx.send(AppEvent::RecapLoaded(recap));
    app.navigate_to(NavSection::Recap);
    host.step(
        &mut app,
        1.0 / 60.0,
        &[
            rust_glass::input::Event::PointerMoved(rust_glass::vec2(720.0, 450.0)),
            rust_glass::input::Event::Scroll(rust_glass::vec2(0.0, 6000.0)),
        ],
    );
    save_shot(&mut host, &mut app, &out_dir.join("06-recap.png"));
}
