use gt_core::{AppCommand, DeepLinkAction, GlassThemePreset, NavSection, SearchFilter};
use gt_dsp::STUDIO_GRAPHIC_PRESETS;
use gt_platform::parse_deep_link;
use gt_visualizer::BUILTIN_PRESETS;
use rust_glass::context::Order;
use rust_glass::input::Key;
use rust_glass::prelude::*;

use crate::GlassTubeApp;
use crate::media::truncate_str;

#[derive(Clone)]
enum PaletteAction {
    OpenDeepLink(String),
    Navigate(NavSection),
    Command(Box<AppCommand>),
    ToggleImmersive,
    ToggleQueue,
    ToggleBitPerfect,
    ApplyEqPreset(String),
    ApplyGlassTheme(GlassThemePreset),
    OpenVisualizerPreset(String, bool),
    SelectOutputDevice(Option<String>),
    SearchYtm(String),
}

struct PaletteEntry {
    category: &'static str,
    title: String,
    subtitle: String,
    score: i32,
    action: PaletteAction,
}

/// Renders the floating optical Liquid Glass Command Palette (`Ctrl+K` / `Cmd+K`).
pub fn show_command_palette(app: &mut GlassTubeApp, ctx: &mut Context) {
    let screen = ctx.screen;
    let pw = 620.0_f32.min(screen.width() - 32.0);
    let ph = 460.0_f32.min(screen.height() - 80.0);
    let pal_rect = rect(
        screen.center().x - pw * 0.5,
        (screen.min.y + 68.0).min(screen.max.y - ph - 20.0),
        pw,
        ph,
    );

    // Dim backdrop subtly behind the floating palette.
    let bg_color = if ctx.theme.dark {
        Color::rgba(0.02, 0.02, 0.04, 0.45)
    } else {
        Color::rgba(0.08, 0.09, 0.14, 0.28)
    };
    ctx.painter(3, screen).fill(screen, 0.0, bg_color);

    let entries = build_palette_entries(app);
    let count = entries.len();
    if count > 0 {
        app.palette_selected = app.palette_selected.min(count - 1);
    } else {
        app.palette_selected = 0;
    }

    // Keyboard navigation inside the palette.
    if ctx.input.take_key(Key::Escape) {
        app.show_command_palette = false;
        return;
    }
    if ctx.input.take_key(Key::Down) && count > 0 {
        app.palette_selected = (app.palette_selected + 1) % count;
    } else if ctx.input.take_key(Key::Up) && count > 0 {
        app.palette_selected = (app.palette_selected + count - 1) % count;
    } else if ctx.input.take_key(Key::Enter) && count > 0 {
        let act = entries[app.palette_selected].action.clone();
        execute_action(app, act);
        app.show_command_palette = false;
        return;
    }

    let mut chosen: Option<PaletteAction> = None;
    let mut close_now = false;

    Panel::new("command_palette", pal_rect)
        .order(Order::Modal)
        .corner(Corner::Radius(20.0))
        .padding(16.0)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.strong("Command Palette");
                ui.spacer();
                ui.caption("↑↓ navigate • Enter run • Esc close");
                ui.space(6.0);
                if ui.button("✕").clicked() {
                    close_now = true;
                }
            });
            ui.space(8.0);

            let input_r = ui.add(TextEdit::new(&mut app.palette_query).hint(
                "Type a command, EQ preset, audio device, local song, or paste any YouTube URL…",
            ));
            if input_r.changed {
                app.palette_selected = 0;
            }
            ui.space(10.0);

            ScrollArea::new()
                .id("command_palette_results")
                .show(ui, |ui| {
                    if entries.is_empty() {
                        ui.caption("No matching commands or tracks.");
                        return;
                    }
                    for (idx, entry) in entries.iter().enumerate() {
                        let is_sel = idx == app.palette_selected;
                        ui.horizontal(|ui| {
                            let label = format!(
                                "[{}] {} — {}",
                                entry.category,
                                truncate_str(&entry.title, 36),
                                truncate_str(&entry.subtitle, 28)
                            );
                            let resp = if is_sel {
                                ui.prominent_button(&label)
                            } else {
                                ui.button(&label)
                            };
                            if resp.clicked() {
                                chosen = Some(entry.action.clone());
                            }
                        });
                        ui.space(4.0);
                    }
                });
        });

    if close_now {
        app.show_command_palette = false;
    }
    if let Some(act) = chosen {
        execute_action(app, act);
        app.show_command_palette = false;
    }
}

fn build_palette_entries(app: &GlassTubeApp) -> Vec<PaletteEntry> {
    let q = app.palette_query.trim();
    let mut out: Vec<PaletteEntry> = Vec::new();

    // 1. Direct YouTube / YouTube Music / glasstube:// URL detection (highest priority!)
    if let Some(action) = parse_deep_link(q) {
        let (title, subtitle) = match &action {
            DeepLinkAction::PlayVideo { video_id, .. } => (
                format!("▶ Play YouTube Track ({video_id})"),
                "Instant playback from pasted URL".to_string(),
            ),
            DeepLinkAction::OpenBrowse { browse_id } => (
                format!("Open Playlist / Album / Artist ({browse_id})"),
                "Open directly in GlassTube".to_string(),
            ),
            DeepLinkAction::Search { query } => (
                format!("Search \"{query}\""),
                "Deep-link search".to_string(),
            ),
            DeepLinkAction::JoinJam {
                server_url,
                room_code,
            } => (format!("Join Jam Room {room_code}"), server_url.clone()),
        };
        out.push(PaletteEntry {
            category: "URL",
            title,
            subtitle,
            score: 10_000,
            action: PaletteAction::OpenDeepLink(q.to_string()),
        });
    }

    // 2. Playback & Quick Actions
    let actions: &[(&str, &str, PaletteAction)] = &[
        (
            "Play / Pause",
            "Toggle current playback",
            PaletteAction::Command(Box::new(AppCommand::TogglePlayPause)),
        ),
        (
            "Next Track",
            "Skip to next item in queue",
            PaletteAction::Command(Box::new(AppCommand::NextTrack)),
        ),
        (
            "Previous Track",
            "Return to previous track",
            PaletteAction::Command(Box::new(AppCommand::PrevTrack)),
        ),
        (
            "Toggle Immersive Lyrics & Video",
            "Full-screen overlay (L)",
            PaletteAction::ToggleImmersive,
        ),
        (
            "Toggle Floating Mini-Player",
            "Always-on-top compact Liquid Glass pill window",
            PaletteAction::Command(Box::new(AppCommand::ToggleMiniPlayer)),
        ),
        (
            "Toggle Desktop Floating Lyrics",
            "Always-on-top synced karaoke subtitle overlay",
            PaletteAction::Command(Box::new(AppCommand::ToggleDesktopLyrics)),
        ),
        (
            "Toggle Floating Lyrics Click-Through",
            "Lock or unlock mouse pass-through on floating lyrics",
            PaletteAction::Command(Box::new(AppCommand::ToggleLyricsClickThrough)),
        ),
        (
            "Toggle Up Next Queue",
            "Open/close queue drawer (Q)",
            PaletteAction::ToggleQueue,
        ),
        (
            "Toggle Shuffle",
            "Shuffle queue playback",
            PaletteAction::Command(Box::new(AppCommand::ToggleShuffle)),
        ),
        (
            "Cycle Repeat Mode",
            "Off / All / One",
            PaletteAction::Command(Box::new(AppCommand::CycleRepeat)),
        ),
        (
            "Toggle Bit-Perfect Output",
            "Bypass DSP & lock native sample rate",
            PaletteAction::ToggleBitPerfect,
        ),
        (
            "Scan Local Hi-Res Library",
            "Index FLAC/ALAC/WAV folders",
            PaletteAction::Command(Box::new(AppCommand::ScanLocalFolders(
                app.config.local_folders.clone(),
            ))),
        ),
        (
            "Flush Offline Scrobble Queue",
            "Retry pending Last.fm / ListenBrainz plays",
            PaletteAction::Command(Box::new(AppCommand::FlushScrobbleQueue)),
        ),
        (
            "Register glasstube:// URL Scheme",
            "Enable browser deep links",
            PaletteAction::Command(Box::new(AppCommand::RegisterUrlScheme)),
        ),
    ];

    for (title, sub, act) in actions {
        if let Some(s) = fuzzy_score(q, title, sub) {
            out.push(PaletteEntry {
                category: "Action",
                title: (*title).to_string(),
                subtitle: (*sub).to_string(),
                score: s + 80,
                action: act.clone(),
            });
        }
    }

    // 3. Navigation destinations
    for nav in NavSection::ALL {
        let title = format!("Go to {}", nav.label());
        if let Some(s) = fuzzy_score(q, &title, "Navigation") {
            out.push(PaletteEntry {
                category: "Nav",
                title,
                subtitle: "Switch section".to_string(),
                score: s + 60,
                action: PaletteAction::Navigate(nav),
            });
        }
    }

    // 4. Audio Output Devices
    if let Some(s) = fuzzy_score(q, "System Default Audio Output", "Output device") {
        out.push(PaletteEntry {
            category: "Device",
            title: "Output: System Default".to_string(),
            subtitle: "Switch active DAC / output".to_string(),
            score: s + 40,
            action: PaletteAction::SelectOutputDevice(None),
        });
    }
    for dev in &app.output_devices {
        if let Some(s) = fuzzy_score(q, dev, "Audio output device") {
            out.push(PaletteEntry {
                category: "Device",
                title: format!("Output: {dev}"),
                subtitle: "Switch active DAC / output".to_string(),
                score: s + 45,
                action: PaletteAction::SelectOutputDevice(Some(dev.clone())),
            });
        }
    }

    // 5. Studio 10-band EQ Presets
    for preset in STUDIO_GRAPHIC_PRESETS {
        if let Some(s) = fuzzy_score(q, preset.name, "EQ Preset Sound Lab") {
            out.push(PaletteEntry {
                category: "EQ",
                title: format!("EQ Preset: {}", preset.name),
                subtitle: "Apply 10-band Studio EQ".to_string(),
                score: s + 35,
                action: PaletteAction::ApplyEqPreset(preset.name.to_string()),
            });
        }
    }

    // 5b. Glass Studio Visual Theme Presets
    for theme in GlassThemePreset::ALL {
        if let Some(s) = fuzzy_score(q, theme.label(), "Theme Glass Studio Appearance") {
            out.push(PaletteEntry {
                category: "Theme",
                title: format!("Glass Theme: {}", theme.label()),
                subtitle: theme.description().to_string(),
                score: s + 42,
                action: PaletteAction::ApplyGlassTheme(theme),
            });
        }
    }

    // 5c. Generative Visualizer Studio Presets
    if let Some(s) = fuzzy_score(q, "Full Screen Visualizer Cinema", "Visualizer F11") {
        out.push(PaletteEntry {
            category: "Visualizer",
            title: "Full-Screen Visualizer Cinema Mode".to_string(),
            subtitle: "Launch full-screen 60fps generative audio visuals (F11)".to_string(),
            score: s + 55,
            action: PaletteAction::OpenVisualizerPreset(
                app.config.last_visualizer_preset.clone(),
                true,
            ),
        });
    }
    for preset in BUILTIN_PRESETS {
        if let Some(s) = fuzzy_score(q, preset.name, "Visualizer Shader Preset") {
            out.push(PaletteEntry {
                category: "Visualizer",
                title: format!("Visualizer: {}", preset.name),
                subtitle: preset.subtitle.to_string(),
                score: s + 44,
                action: PaletteAction::OpenVisualizerPreset(preset.id.to_string(), false),
            });
        }
    }

    // 6. Local Hi-Res Tracks (up to 8 matches)
    let mut local_added = 0usize;
    for track in &app.local_tracks {
        if let Some(s) = fuzzy_score(q, &track.title, &track.artist) {
            out.push(PaletteEntry {
                category: "Hi-Res",
                title: track.title.clone(),
                subtitle: format!(
                    "{} • {} {:.1}kHz",
                    track.artist,
                    track.codec.label(),
                    track.sample_rate_hz as f32 / 1000.0
                ),
                score: s + 50,
                action: PaletteAction::Command(Box::new(AppCommand::PlayTrack(
                    track.to_media_item(),
                ))),
            });
            local_added += 1;
            if local_added >= 8 {
                break;
            }
        }
    }

    // 7. Queue tracks
    for (idx, q_item) in app.queue.items.iter().enumerate() {
        if let Some(s) = fuzzy_score(q, &q_item.item.title, &q_item.item.subtitle) {
            out.push(PaletteEntry {
                category: "Queue",
                title: q_item.item.title.clone(),
                subtitle: format!("Jump to #{} • {}", idx + 1, q_item.item.subtitle),
                score: s + 48,
                action: PaletteAction::Command(Box::new(AppCommand::QueueJump(idx))),
            });
        }
    }

    // 8. Always offer direct YouTube Music search when user typed text
    if !q.is_empty() {
        out.push(PaletteEntry {
            category: "Search",
            title: format!("Search YouTube Music for \"{q}\""),
            subtitle: "Search songs, albums, artists & playlists".to_string(),
            score: 10,
            action: PaletteAction::SearchYtm(q.to_string()),
        });
    }

    out.sort_by_key(|b| std::cmp::Reverse(b.score));
    out.truncate(18);
    out
}

fn execute_action(app: &mut GlassTubeApp, action: PaletteAction) {
    match action {
        PaletteAction::OpenDeepLink(url) => {
            app.send_command(AppCommand::OpenDeepLink(url));
        }
        PaletteAction::Navigate(nav) => {
            app.navigate_to(nav);
        }
        PaletteAction::Command(cmd) => {
            app.send_command(*cmd);
        }
        PaletteAction::ToggleImmersive => {
            app.show_immersive = !app.show_immersive;
        }
        PaletteAction::ToggleQueue => {
            app.show_queue = !app.show_queue;
        }
        PaletteAction::ToggleBitPerfect => {
            app.sound_lab.bit_perfect = !app.sound_lab.bit_perfect;
            app.config.bit_perfect = app.sound_lab.bit_perfect;
            app.mark_config_dirty();
            app.send_command(AppCommand::UpdateSoundLab(app.sound_lab.clone()));
        }
        PaletteAction::ApplyEqPreset(name) => {
            if let Some(p) = STUDIO_GRAPHIC_PRESETS.iter().find(|p| p.name == name) {
                app.sound_lab.bit_perfect = false;
                app.config.bit_perfect = false;
                app.mark_config_dirty();
                app.sound_lab.eq_enabled = true;
                app.sound_lab.use_parametric = false;
                app.sound_lab.active_eq_preset = Some(p.name.to_string());
                app.sound_lab.graphic_10_gains = p.gains;
                app.send_command(AppCommand::UpdateSoundLab(app.sound_lab.clone()));
            }
        }
        PaletteAction::ApplyGlassTheme(preset) => {
            app.set_glass_theme(preset);
        }
        PaletteAction::OpenVisualizerPreset(preset_id, fullscreen) => {
            app.show_immersive = false;
            app.config.last_visualizer_preset = preset_id.clone();
            app.mark_config_dirty();
            app.visualizer_studio
                .ensure_engine(&preset_id)
                .select_preset_by_id(&preset_id);
            app.navigate_to(NavSection::Visualizer);
            if fullscreen {
                app.set_visualizer_fullscreen(true);
            }
        }
        PaletteAction::SelectOutputDevice(dev) => {
            app.selected_output_device = dev.clone();
            app.send_command(AppCommand::SelectOutputDevice(dev));
        }
        PaletteAction::SearchYtm(query) => {
            app.clear_detail_stack();
            app.active_nav = NavSection::Search;
            app.search_query = query.clone();
            app.search_loading = true;
            app.send_command(AppCommand::Search {
                query,
                filter: SearchFilter::All,
                continuation: None,
            });
        }
    }
}

/// Lightweight case-insensitive fuzzy subsequence scorer.
pub fn fuzzy_score(query: &str, title: &str, subtitle: &str) -> Option<i32> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Some(100);
    }
    let title_lc = title.to_ascii_lowercase();
    let sub_lc = subtitle.to_ascii_lowercase();

    if title_lc == q {
        return Some(500);
    }
    if title_lc.starts_with(&q) {
        return Some(400);
    }
    if title_lc.contains(&q) {
        return Some(300);
    }
    if sub_lc.contains(&q) {
        return Some(200);
    }

    // Subsequence match on combined string.
    let hay = format!("{title_lc} {sub_lc}");
    let mut hay_chars = hay.chars();
    let mut matched = 0i32;
    for qc in q.chars() {
        if qc.is_whitespace() {
            continue;
        }
        if hay_chars.any(|hc| hc == qc) {
            matched += 15;
        } else {
            return None;
        }
    }
    Some(100 + matched)
}
