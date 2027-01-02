use gt_core::{
    AccentPreset, AlarmSourceKind, AppCommand, AudioQuality, AuthStatus, GlassThemePreset,
    GpuQualityMode, Language, LibraryTab, ListDensity, ThemeMode, WakeAlarm,
};
use rust_glass::prelude::*;

use crate::GlassTubeApp;

pub(crate) fn show_settings_page(app: &mut GlassTubeApp, ui: &mut Ui) {
    let lang = app.config.language;
    ui.heading(lang.str_settings_title());
    ui.secondary("Appearance, scaling, audio preferences, integrations, and account security.");
    ui.space(14.0);

    section(ui, lang.str_appearance(), |ui| {
        ui.horizontal(|ui| {
            ui.label("Theme");
            ui.spacer();
            let dark_btn = match app.config.theme_mode {
                ThemeMode::Dark => ui.prominent_button("Dark"),
                ThemeMode::Light => ui.button("Dark"),
            };
            if dark_btn.clicked() {
                app.set_theme(ThemeMode::Dark);
            }
            let light_btn = match app.config.theme_mode {
                ThemeMode::Light => ui.prominent_button("Light"),
                ThemeMode::Dark => ui.button("Light"),
            };
            if light_btn.clicked() {
                app.set_theme(ThemeMode::Light);
            }
        });

        ui.space(10.0);
        ui.strong("Glass Studio — Visual Theme Presets");
        ui.caption(app.config.glass_theme.description());
        ui.space(6.0);
        ScrollArea::horizontal()
            .id("glass_studio_presets")
            .height(44.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for preset in GlassThemePreset::ALL {
                        let selected = app.config.glass_theme == preset;
                        let clicked = if selected {
                            ui.prominent_button(preset.label()).clicked()
                        } else {
                            ui.button(preset.label()).clicked()
                        };
                        if clicked {
                            app.set_glass_theme(preset);
                            ui.ctx.request_relayout();
                        }
                    }
                });
            });

        ui.space(8.0);
        if ui
            .toggle(
                &mut app.config.dynamic_artwork_colors,
                "Dynamic Artwork Colors (tint glass from active album/track)",
            )
            .changed
        {
            app.mark_config_dirty();
        }

        ui.space(8.0);
        ui.label("Fallback Accent Preset");
        ui.horizontal(|ui| {
            for preset in AccentPreset::ALL {
                let clicked = if app.config.accent == preset {
                    ui.prominent_button(preset.label()).clicked()
                } else {
                    ui.button(preset.label()).clicked()
                };
                if clicked {
                    app.set_accent(preset);
                }
            }
        });

        ui.space(8.0);
        ui.horizontal(|ui| {
            ui.label("Track List Density");
            ui.spacer();
            for density in ListDensity::ALL {
                let clicked = if app.config.list_density == density {
                    ui.prominent_button(density.label()).clicked()
                } else {
                    ui.button(density.label()).clicked()
                };
                if clicked && app.config.list_density != density {
                    app.config.list_density = density;
                    app.mark_config_dirty();
                    ui.ctx.request_relayout();
                }
            }
        });

        ui.space(8.0);
        ui.horizontal(|ui| {
            ui.label(&format!("UI Scale ({:.0}%)", app.config.ui_scale * 100.0));
            ui.spacer();
            if ui.button("Reset 100%").clicked() {
                app.config.ui_scale = 1.0;
                app.mark_config_dirty();
            }
        });
        let scale_r = ui.slider(
            &mut app.config.ui_scale,
            gt_config::AppConfig::MIN_SCALE..=gt_config::AppConfig::MAX_SCALE,
        );
        ui.ctx.access_label(scale_r.id, "UI Scale");
        if scale_r.changed {
            app.mark_config_dirty();
        }

        ui.space(6.0);
        ui.label(&format!(
            "Glass Tint ({:.0}%)",
            app.config.glass_tint * 100.0
        ));
        let tint_r = ui.slider(&mut app.config.glass_tint, 0.0..=1.0);
        ui.ctx.access_label(tint_r.id, "Glass Tint");
        if tint_r.changed {
            app.mark_config_dirty();
        }

        ui.space(6.0);
        ui.horizontal(|ui| {
            ui.label(&format!(
                "Backdrop Intensity ({:.0}%)",
                app.config.backdrop_intensity * 100.0
            ));
            ui.spacer();
            if (app.config.backdrop_intensity - 1.0).abs() > 0.02
                && ui.add(Button::new("Reset").small().clear()).clicked()
            {
                app.config.backdrop_intensity = 1.0;
                app.mark_config_dirty();
            }
        });
        let bg_int_r = ui.slider(&mut app.config.backdrop_intensity, 0.0..=1.5);
        ui.ctx.access_label(bg_int_r.id, "Backdrop Intensity");
        if bg_int_r.changed {
            app.mark_config_dirty();
        }

        ui.space(6.0);
        ui.horizontal(|ui| {
            ui.label(&format!(
                "Specular Rim Glow ({:.0}%)",
                app.config.rim_glow * 100.0
            ));
            ui.spacer();
            if (app.config.rim_glow - 1.0).abs() > 0.02
                && ui.add(Button::new("Reset").small().clear()).clicked()
            {
                app.config.rim_glow = 1.0;
                app.mark_config_dirty();
            }
        });
        let rim_r = ui.slider(&mut app.config.rim_glow, 0.0..=1.8);
        ui.ctx.access_label(rim_r.id, "Specular Rim Glow");
        if rim_r.changed {
            app.mark_config_dirty();
        }

        ui.space(6.0);
        if ui
            .toggle(&mut app.config.reduce_transparency, "Reduce Transparency")
            .changed
        {
            app.mark_config_dirty();
        }
        if ui
            .toggle(&mut app.config.reduce_motion, "Reduce Motion")
            .changed
        {
            app.mark_config_dirty();
        }
    });

    ui.space(14.0);

    section(ui, "Streaming Quality", |ui| {
        ui.horizontal(|ui| {
            for q in [AudioQuality::High, AudioQuality::Medium, AudioQuality::Low] {
                let clicked = if app.config.audio_quality == q {
                    ui.prominent_button(q.label()).clicked()
                } else {
                    ui.button(q.label()).clicked()
                };
                if clicked {
                    app.config.audio_quality = q;
                    app.mark_config_dirty();
                    app.send_command(AppCommand::SetAudioQuality(q));
                }
            }
        });
    });

    ui.space(14.0);

    section(ui, "Account & Session Security", |ui| {
        let status_clone = app.auth_status.clone();
        match status_clone {
            AuthStatus::SignedIn {
                active_account,
                accounts,
                keyring_backend,
            } => {
                ui.caption(&format!("Credential Store: {keyring_backend}"));
                if let Some(active) = &active_account {
                    ui.strong(&format!("Active: {} ({})", active.name, active.subtitle()));
                }
                ui.space(8.0);

                if accounts.len() > 1 {
                    ui.label("Switch Profile / Brand Account");
                    for acc in &accounts {
                        let is_active = active_account
                            .as_ref()
                            .is_some_and(|cur| cur.stable_id() == acc.stable_id());
                        let label = if is_active {
                            format!("✓ {} — {}", acc.name, acc.subtitle())
                        } else {
                            format!("{} — {}", acc.name, acc.subtitle())
                        };
                        if ui.button(&label).clicked() && !is_active {
                            app.send_command(AppCommand::SwitchAccount {
                                auth_user: acc.auth_user.clone(),
                                page_id: acc.page_id.clone(),
                            });
                        }
                    }
                    ui.space(8.0);
                }

                ui.horizontal(|ui| {
                    if ui.button("Re-verify Session").clicked() {
                        app.send_command(AppCommand::VerifySession);
                    }
                    if ui.button("Re-authenticate with Google").clicked() {
                        app.send_command(AppCommand::StartWebViewSignIn);
                    }
                    ui.spacer();
                    if ui.button("Sign Out").clicked() {
                        app.send_command(AppCommand::SignOut);
                    }
                });
            }
            AuthStatus::GuestPreview => {
                ui.label("Currently in Guest Preview mode (no credentials stored).");
                ui.space(8.0);
                if ui.prominent_button("Sign in with Google").clicked() {
                    app.send_command(AppCommand::SignOut);
                }
            }
            _ => {
                ui.label("Not signed in.");
            }
        }
    });

    ui.space(14.0);

    section(ui, "Desktop Companions & System Tray", |ui| {
        let mut close_to_tray = app.config.close_to_tray;
        if ui
            .toggle(
                &mut close_to_tray,
                "Close window to System Tray (keep music playing in background)",
            )
            .changed
        {
            app.set_close_to_tray(close_to_tray);
        }
        ui.space(8.0);
        ui.horizontal(|ui| {
            let mini_label = if app.mini_player_open {
                "Close Floating Mini-Player"
            } else {
                "Launch Floating Mini-Player"
            };
            let mini_clicked = if app.mini_player_open {
                ui.prominent_button(mini_label).clicked()
            } else {
                ui.button(mini_label).clicked()
            };
            if mini_clicked {
                app.send_command(AppCommand::ToggleMiniPlayer);
            }

            let lyr_label = if app.desktop_lyrics_open {
                "Close Desktop Floating Lyrics"
            } else {
                "Launch Desktop Floating Lyrics"
            };
            let lyr_clicked = if app.desktop_lyrics_open {
                ui.prominent_button(lyr_label).clicked()
            } else {
                ui.button(lyr_label).clicked()
            };
            if lyr_clicked {
                app.send_command(AppCommand::ToggleDesktopLyrics);
            }

            if app.desktop_lyrics_open {
                let lock_label = if app.lyrics_click_through {
                    "Unlock Lyrics Click-Through"
                } else {
                    "Lock Lyrics Click-Through"
                };
                let lock_clicked = if app.lyrics_click_through {
                    ui.prominent_button(lock_label).clicked()
                } else {
                    ui.button(lock_label).clicked()
                };
                if lock_clicked {
                    app.send_command(AppCommand::ToggleLyricsClickThrough);
                }
            }
        });
        ui.space(6.0);
        ui.caption(
            "Tip: Right-click the GlassTube System Tray icon anytime to control playback, launch companions, unlock click-through lyrics, or quit.",
        );
    });

    ui.space(14.0);

    section(
        ui,
        "Phone LAN Web Remote & OBS / Twitch Streamer Overlay",
        |ui| {
            let mut remote_on = app.config.remote_enabled;
            if ui
                .toggle(
                    &mut remote_on,
                    "Enable Local Wi-Fi Phone Remote & OBS Browser Source Server",
                )
                .changed
            {
                app.config.remote_enabled = remote_on;
                app.mark_config_dirty();
                let port = app.config.remote_port;
                let pin = app.config.remote_pin.clone();
                app.send_command(AppCommand::SetRemoteServer {
                    enabled: remote_on,
                    port,
                    pin,
                });
            }
            ui.space(8.0);
            ui.horizontal(|ui| {
                ui.caption("Port");
                Fill::new().min(72.0).max(96.0).show(ui, |ui| {
                    ui.add(TextEdit::new(&mut app.remote_port_buf).hint("17990"));
                });
                ui.space(6.0);
                ui.caption("Pairing PIN");
                Fill::new().min(90.0).max(128.0).show(ui, |ui| {
                    ui.add(TextEdit::new(&mut app.config.remote_pin).hint("6-digit PIN"));
                });
                ui.space(6.0);
                if ui.button("Regenerate PIN").clicked() {
                    app.config.remote_pin = gt_config::generate_remote_pin();
                    app.mark_config_dirty();
                    if app.config.remote_enabled {
                        let port = app.config.remote_port;
                        let pin = app.config.remote_pin.clone();
                        app.send_command(AppCommand::SetRemoteServer {
                            enabled: true,
                            port,
                            pin,
                        });
                    }
                    ui.ctx.toast(
                        Some(Icon::Check),
                        "Generated a new 6-digit Phone Remote pairing PIN.",
                    );
                }
                if ui.button("Apply & Restart").clicked() {
                    if let Ok(parsed) = app.remote_port_buf.trim().parse::<u16>()
                        && parsed >= 1024
                    {
                        app.config.remote_port = parsed;
                    }
                    app.remote_port_buf = app.config.remote_port.to_string();
                    app.config.remote_pin = app.config.remote_pin.trim().chars().take(12).collect();
                    if app.config.remote_pin.len() < 4 {
                        app.config.remote_pin = gt_config::generate_remote_pin();
                        ui.ctx.toast(
                            Some(Icon::Info),
                            "PIN must be at least 4 characters — generated a fresh 6-digit PIN.",
                        );
                    }
                    app.mark_config_dirty();
                    let enabled = app.config.remote_enabled;
                    let port = app.config.remote_port;
                    let pin = app.config.remote_pin.clone();
                    app.send_command(AppCommand::SetRemoteServer { enabled, port, pin });
                }
            });
            ui.space(4.0);
            ui.caption(
                "Security: Auto-generated pairing PIN is always required for playback control, cross-site browser Origins are rejected, and wrong PIN guesses are rate-limited (5 tries / 60s lockout).",
            );

            if let Some(err) = &app.remote_status.error {
                ui.space(6.0);
                ui.caption(&format!("Server error: {err}"));
            }

            if app.remote_status.running {
                let remote_url = app.remote_status.remote_url.clone();
                let obs_url = app.remote_status.obs_overlay_url.clone();
                let api_url = app.remote_status.api_url.clone();
                let qr_url = if app.config.remote_pin.trim().is_empty() {
                    remote_url.clone()
                } else {
                    format!("{remote_url}?pin={}", app.config.remote_pin.trim())
                };

                ui.space(10.0);
                ui.horizontal(|ui| {
                    paint_qr_code(ui, &qr_url, 132.0);
                    ui.space(14.0);
                    Fill::new().min(200.0).show(ui, |ui| {
                        ui.strong("Scan with your phone camera (same Wi-Fi)");
                        ui.caption(&format!("Phone Remote:  {remote_url}"));
                        ui.caption(&format!("OBS Browser Source (600×140):  {obs_url}"));
                        ui.caption(&format!("Live JSON API:  {api_url}"));
                        ui.space(8.0);
                        ui.horizontal(|ui| {
                            if ui.prominent_button("Copy Phone URL").clicked() {
                                ui.ctx.copy_text(&qr_url);
                                ui.ctx.toast(
                                    Some(Icon::Check),
                                    "Copied Phone LAN Remote URL to clipboard.",
                                );
                            }
                            if ui.button("Copy OBS Overlay URL").clicked() {
                                ui.ctx.copy_text(&obs_url);
                                ui.ctx.toast(
                                    Some(Icon::Check),
                                    "Copied OBS Browser Source URL to clipboard.",
                                );
                            }
                            if ui.button("Copy JSON API").clicked() {
                                ui.ctx.copy_text(&api_url);
                                ui.ctx.toast(
                                    Some(Icon::Check),
                                    "Copied /api/now-playing URL to clipboard.",
                                );
                            }
                        });
                        ui.space(4.0);
                        ui.caption(
                            "OBS tips: Add ?theme=light, ?theme=neon, ?compact=1, or ?always=1 to the overlay URL.",
                        );
                    });
                });
            } else {
                ui.space(6.0);
                ui.caption(
                    "Turn on to control GlassTube from any phone/tablet on your local Wi-Fi via QR code or add a transparent Liquid Glass Now Playing widget to OBS / Twitch.",
                );
            }
        },
    );

    ui.space(14.0);

    section(ui, "OS Integration, Discord RPC & Scrobbling", |ui| {
        let st = app.integration_status.clone();
        ui.caption(&format!(
            "OS Media Controls: {}  •  Discord: {}  •  Pending Offline Scrobbles: {}",
            if st.os_media_backend.is_empty() {
                "Initializing"
            } else {
                &st.os_media_backend
            },
            if st.discord_status.is_empty() {
                "Idle"
            } else {
                &st.discord_status
            },
            st.pending_scrobbles
        ));
        if let Some(note) = &st.last_scrobble_note {
            ui.caption(note);
        }
        ui.space(8.0);

        let mut changed = false;
        if ui
            .toggle(
                &mut app.config.integrations.discord_rpc_enabled,
                "Discord Rich Presence (Listening status + artwork + YTM button)",
            )
            .changed
        {
            changed = true;
        }
        ui.space(6.0);

        if ui
            .toggle(
                &mut app.config.integrations.lastfm_enabled,
                "Last.fm Scrobbling",
            )
            .changed
        {
            changed = true;
        }
        if app.config.integrations.lastfm_enabled {
            ui.horizontal(|ui| {
                Fill::new().min(120.0).max(200.0).show(ui, |ui| {
                    if ui
                        .add(
                            TextEdit::new(&mut app.config.integrations.lastfm_api_key)
                                .hint("Last.fm API Key"),
                        )
                        .changed
                    {
                        changed = true;
                    }
                });
                Fill::new().min(120.0).max(200.0).show(ui, |ui| {
                    if ui
                        .add(
                            TextEdit::new(&mut app.config.integrations.lastfm_api_secret)
                                .hint("API Secret"),
                        )
                        .changed
                    {
                        changed = true;
                    }
                });
                Fill::new().min(120.0).max(200.0).show(ui, |ui| {
                    if ui
                        .add(
                            TextEdit::new(&mut app.config.integrations.lastfm_session_key)
                                .hint("Session Key (sk)"),
                        )
                        .changed
                    {
                        changed = true;
                    }
                });
            });
            if ui
                .toggle(
                    &mut app.config.integrations.lastfm_love_sync,
                    "Two-Way Like / Love Sync with Last.fm",
                )
                .changed
            {
                changed = true;
            }
        }

        ui.space(6.0);
        if ui
            .toggle(
                &mut app.config.integrations.listenbrainz_enabled,
                "ListenBrainz Scrobbling",
            )
            .changed
        {
            changed = true;
        }
        if app.config.integrations.listenbrainz_enabled {
            Fill::new().min(180.0).max(360.0).show(ui, |ui| {
                if ui
                    .add(
                        TextEdit::new(&mut app.config.integrations.listenbrainz_token)
                            .hint("ListenBrainz User Token"),
                    )
                    .changed
                {
                    changed = true;
                }
            });
        }

        ui.space(6.0);
        if ui
            .toggle(
                &mut app.config.integrations.maloja_enabled,
                "Maloja Self-Hosted Scrobbling",
            )
            .changed
        {
            changed = true;
        }
        if app.config.integrations.maloja_enabled {
            ui.horizontal(|ui| {
                Fill::new().min(160.0).max(260.0).show(ui, |ui| {
                    if ui
                        .add(
                            TextEdit::new(&mut app.config.integrations.maloja_url)
                                .hint("https://maloja.example.com"),
                        )
                        .changed
                    {
                        changed = true;
                    }
                });
                Fill::new().min(120.0).max(200.0).show(ui, |ui| {
                    if ui
                        .add(
                            TextEdit::new(&mut app.config.integrations.maloja_api_key)
                                .hint("API Key"),
                        )
                        .changed
                    {
                        changed = true;
                    }
                });
            });
        }

        if changed {
            app.mark_config_dirty();
            app.send_command(AppCommand::UpdateIntegrations(
                app.config.integrations.clone(),
            ));
        }

        ui.space(10.0);
        ui.horizontal(|ui| {
            if ui.button("Flush Offline Scrobble Queue").clicked() {
                app.send_command(AppCommand::FlushScrobbleQueue);
            }
            ui.space(8.0);
            if ui.button("Register glasstube:// URL Scheme").clicked() {
                app.send_command(AppCommand::RegisterUrlScheme);
            }
        });
    });

    ui.space(14.0);

    let lang = app.config.language;
    section(ui, "Performance, Language & Updates", |ui| {
        ui.label("Adaptive GPU Quality (Liquid Glass Shaders)");
        ui.horizontal(|ui| {
            for mode in GpuQualityMode::ALL {
                let clicked = if app.config.gpu_quality == mode {
                    ui.prominent_button(mode.label()).clicked()
                } else {
                    ui.button(mode.label()).clicked()
                };
                if clicked {
                    app.config.gpu_quality = mode;
                    app.mark_config_dirty();
                }
            }
        });
        let tex_mb = app.artwork.cached_texture_bytes() as f64 / (1024.0 * 1024.0);
        ui.caption(&format!(
            "Artwork GPU Cache: {} textures ({tex_mb:.1} MB, bounded LRU cap) • Keyboard: Alt+1..7 sections, Ctrl+K palette",
            app.artwork.cached_texture_count()
        ));

        ui.space(10.0);
        ui.label(&format!("Display Language ({})", lang.native_name()));
        ui.horizontal(|ui| {
            for candidate in Language::ALL {
                let clicked = if app.config.language == candidate {
                    ui.prominent_button(candidate.native_name()).clicked()
                } else {
                    ui.button(candidate.native_name()).clicked()
                };
                if clicked {
                    app.config.language = candidate;
                    app.mark_config_dirty();
                }
            }
        });

        ui.space(10.0);
        if ui
            .toggle(
                &mut app.config.check_updates_on_startup,
                "Opt-in: Check GitHub Releases for updates on startup",
            )
            .changed
        {
            app.mark_config_dirty();
        }
        ui.space(6.0);
        ui.horizontal(|ui| {
            if ui.button("Check for Updates Now").clicked() {
                app.send_command(AppCommand::CheckForUpdates);
            }
            ui.space(8.0);
            if let Some(info) = &app.update_info {
                ui.caption(&info.summary);
            } else {
                ui.caption(&format!("GlassTube v{}", env!("CARGO_PKG_VERSION")));
            }
        });
    });

    ui.space(14.0);

    section(ui, "Diagnostic Dashboard & System Health", |ui| {
        ui.caption(
            "Real-time telemetry across Audio Signal Path, Output Devices, YouTube Resolver, Casting HTTP Proxy, GPU/Visualizer, and SQLite/Auth Storage.",
        );
        ui.space(8.0);
        ui.horizontal(|ui| {
            if app.diagnostics_loading {
                ui.spinner();
                ui.space(6.0);
                ui.caption("Collecting system diagnostics…");
            } else if ui.button("Refresh Dashboard").clicked() {
                app.diagnostics_loading = true;
                app.send_command(AppCommand::RefreshDiagnostics);
            }
            ui.space(8.0);
            if app.playback_health_loading {
                ui.spinner();
                ui.space(6.0);
                ui.caption("Probing YouTube stream…");
            } else if ui.prominent_button("Run Playback Health Check").clicked() {
                app.playback_health_loading = true;
                app.send_command(AppCommand::RunPlaybackHealthCheck);
            }
            ui.space(8.0);
            if ui.button("Copy Diagnostics").clicked() {
                let diag = app.build_anonymized_diagnostics();
                ui.ctx.copy_text(&diag);
                ui.ctx.toast(
                    Some(Icon::Check),
                    "Copied anonymized diagnostics (no cookies, PINs, or URLs).",
                );
            }
        });

        if let Some(snap) = app.system_diagnostics.clone() {
            ui.space(10.0);

            // 1. Audio & Bit-Perfect Signal Path
            ui.card(|ui| {
                ui.strong("Audio Engine & Bit-Perfect Signal Path");
                let out_sr = snap
                    .output_sample_rate_hz
                    .map(|hz| format!("{:.1} kHz", hz as f32 / 1000.0))
                    .unwrap_or_else(|| "n/a".into());
                let out_fmt = snap.output_sample_format.as_deref().unwrap_or("n/a");
                let out_ch = snap
                    .output_channels
                    .map(|c| format!("{c} ch"))
                    .unwrap_or_else(|| "n/a".into());
                ui.caption(&format!(
                    "State: {}  •  Source: {} ({:.1} kHz)  →  DAC: {out_sr} ({out_fmt}, {out_ch})",
                    snap.playback_status,
                    snap.source_codec,
                    snap.source_sample_rate_hz as f32 / 1000.0,
                ));
                ui.caption(&format!(
                    "Bit-Perfect: {}  •  Resampling: {}  •  DSP Bypassed: {}",
                    if snap.bit_perfect_intact {
                        "Intact"
                    } else if snap.bit_perfect_requested {
                        "Not Intact"
                    } else {
                        "Off"
                    },
                    if snap.resampling_active {
                        "Active"
                    } else {
                        "Bypassed (1:1)"
                    },
                    if snap.dsp_bypassed { "Yes" } else { "No" },
                ));
                if !snap.bit_perfect_reason.is_empty() {
                    ui.caption(&snap.bit_perfect_reason);
                }
            });

            ui.space(8.0);

            // 2. Audio Output Devices
            ui.card(|ui| {
                ui.strong("Audio Output Devices");
                ui.caption(&format!(
                    "Active: {}  •  Detected OS Endpoints: {}",
                    snap.active_output_device,
                    snap.available_output_devices.len()
                ));
                if !snap.available_output_devices.is_empty() {
                    let preview: Vec<&str> = snap
                        .available_output_devices
                        .iter()
                        .take(4)
                        .map(String::as_str)
                        .collect();
                    let extra = snap.available_output_devices.len().saturating_sub(4);
                    let suffix = if extra > 0 {
                        format!(" (+{extra} more)")
                    } else {
                        String::new()
                    };
                    ui.caption(&format!("Endpoints: {}{suffix}", preview.join("  ·  ")));
                }
            });

            ui.space(8.0);

            // 3. YouTube Resolver Health Matrix
            ui.card(|ui| {
                ui.strong("YouTube Resolver & Fallback Chain");
                ui.caption(&format!(
                    "Active Client: {}  •  Cache: {} entries ({} hits / {} misses)  •  visitorData: {}",
                    snap.active_resolver_source.as_deref().unwrap_or("Idle"),
                    snap.resolver_cached_entries,
                    snap.resolver_cache_hits,
                    snap.resolver_cache_misses,
                    if snap.resolver_visitor_data_present {
                        "Cached"
                    } else {
                        "Not yet fetched"
                    },
                ));
                if !snap.resolver_clients.is_empty() {
                    let summary: Vec<String> = snap
                        .resolver_clients
                        .iter()
                        .map(|c| {
                            if c.cooldown_remaining_secs > 0 {
                                format!("{} ({}✓/{}✗ cooldown)", c.client_name, c.successes, c.failures)
                            } else {
                                format!("{} ({}✓/{}✗)", c.client_name, c.successes, c.failures)
                            }
                        })
                        .collect();
                    ui.caption(&summary.join("  ·  "));
                }
            });

            ui.space(8.0);

            // 4. Casting & hyper 1.x HTTP Proxy
            ui.card(|ui| {
                ui.strong("Casting & Local HTTP Media Proxy");
                ui.caption(&format!(
                    "Active Target: {}  •  Discovered Speakers/TVs: {}  •  Proxy: {}",
                    snap.cast_connected_device.as_deref().unwrap_or("None"),
                    snap.cast_discovered_count,
                    if snap.cast_proxy_running {
                        snap.cast_proxy_port
                            .map(|p| format!("Running (port {p})"))
                            .unwrap_or_else(|| "Running".into())
                    } else {
                        "Stopped".into()
                    },
                ));
                ui.caption(&format!(
                    "Active Conns: {}  •  Total Requests: {}  •  Over-Limit 503s: {}  •  Upstream Errors: {}",
                    snap.cast_proxy_active_connections,
                    snap.cast_proxy_total_requests,
                    snap.cast_proxy_rejected_over_limit,
                    snap.cast_proxy_upstream_errors,
                ));
            });

            ui.space(8.0);

            // 5. GPU & Visualizer Rendering
            ui.card(|ui| {
                ui.strong("GPU, Liquid Glass & Visualizer");
                let tex_mb = snap.artwork_texture_bytes as f64 / (1024.0 * 1024.0);
                ui.caption(&format!(
                    "Liquid Glass Profile: {}  •  Visualizer: {} ({})",
                    snap.gpu_quality_mode,
                    snap.visualizer_backend,
                    if snap.visualizer_gpu_accelerated {
                        "Hardware / wgpu"
                    } else {
                        "CPU Fallback"
                    },
                ));
                ui.caption(&format!(
                    "Artwork Texture Cache: {} textures ({tex_mb:.1} MB, bounded LRU)",
                    snap.artwork_texture_count
                ));
            });

            ui.space(8.0);

            // 6. Storage, SQLite & Auth Security
            ui.card(|ui| {
                ui.strong("SQLite Storage, Offline Cache & Auth Security");
                let used_mb = snap.offline_bytes_used as f64 / (1024.0 * 1024.0);
                let quota_mb = snap.offline_quota_bytes as f64 / (1024.0 * 1024.0);
                ui.caption(&format!(
                    "SQLite Integrity: {} ({} FK issues)  •  Offline Cache: {} tracks ({} pinned, {used_mb:.1}/{quota_mb:.0} MB)",
                    if snap.db_integrity_ok {
                        "Verified OK"
                    } else {
                        "Degraded / Unavailable"
                    },
                    snap.db_foreign_key_violations,
                    snap.offline_cached_tracks,
                    snap.offline_pinned_tracks,
                ));
                ui.caption(&format!(
                    "Auth: {}  •  Credential Store: {}  •  Snapshot: {}",
                    snap.auth_state, snap.keyring_backend, snap.captured_at_utc,
                ));
            });
        }

        if let Some(report) = &app.playback_health {
            ui.space(8.0);
            let status_prefix = if report.healthy {
                "Live Probe Status: Healthy"
            } else {
                "Live Probe Status: Degraded / Action Needed"
            };
            ui.strong(&format!("{status_prefix} ({} ms)", report.latency_ms));
            ui.caption(&report.summary);
            if let Some(cat) = &report.error_category {
                ui.caption(&format!("Category: {cat}"));
            }
            if let Some(guide) = &report.guidance {
                ui.caption(guide);
            }
            ui.caption(&format!(
                "Probe: {}  •  Resolver: {}  •  Codec: {} (itag {})  •  HTTP {}  •  {} KB verified",
                report.probe_video_id,
                report.resolver_source.as_deref().unwrap_or("none"),
                report.codec.as_deref().unwrap_or("n/a"),
                report
                    .itag
                    .map(|i| i.to_string())
                    .unwrap_or_else(|| "n/a".into()),
                report
                    .http_status
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "n/a".into()),
                report.bytes_probed / 1024,
            ));
        } else {
            ui.space(6.0);
            ui.caption(
                "Privacy guarantee: Copy Diagnostics automatically strips cookies, auth tokens, pairing PINs, LAN IPs, and signed stream URLs.",
            );
        }
    });

    ui.space(14.0);
    show_wake_alarms_section(app, ui);
}

fn show_wake_alarms_section(app: &mut GlassTubeApp, ui: &mut Ui) {
    section(ui, "Wake-Up Alarms (Partner to Sleep Timer)", |ui| {
        ui.caption(
            "Automatically start a playlist or station at a set local time with a smooth volume fade-in (works while minimized to System Tray).",
        );
        ui.space(6.0);
        if ui
            .prominent_button(if app.show_alarm_editor {
                "Close Editor"
            } else {
                "+ New Alarm"
            })
            .clicked()
        {
            if !app.show_alarm_editor {
                app.alarm_draft = WakeAlarm::default();
            }
            app.show_alarm_editor = !app.show_alarm_editor;
        }

        if app.alarms.is_empty() && !app.show_alarm_editor {
            ui.space(6.0);
            ui.caption("No Wake-Up Alarms scheduled yet. Click \"+ New Alarm\" to create one.");
        } else {
            let alarms = app.alarms.clone();
            for alarm in alarms {
                ui.space(8.0);
                ui.card(|ui| {
                    let mut enabled = alarm.enabled;
                    if ui
                        .toggle(
                            &mut enabled,
                            &format!("{}  ·  {}", alarm.time_string(), alarm.label),
                        )
                        .changed
                    {
                        app.send_command(AppCommand::ToggleAlarm {
                            id: alarm.id,
                            enabled,
                        });
                    }
                    let src_desc = if alarm.source_title.trim().is_empty() {
                        alarm.source_kind.label().to_string()
                    } else {
                        format!("{}: {}", alarm.source_kind.label(), alarm.source_title)
                    };
                    ui.caption(&format!(
                        "{}  •  {}  •  Fade-in {}s → {:.0}%{}",
                        alarm.days_summary(),
                        src_desc,
                        alarm.fade_in_secs,
                        alarm.target_volume * 100.0,
                        if alarm.shuffle { "  •  Shuffle" } else { "" },
                    ));
                    ui.space(4.0);
                    ui.horizontal(|ui| {
                        if ui.button("Test Fade-In").clicked() {
                            app.send_command(AppCommand::TestAlarm(alarm.id));
                        }
                        if ui.button("Edit").clicked() {
                            app.alarm_draft = alarm.clone();
                            app.show_alarm_editor = true;
                        }
                        if ui.button("Delete").clicked() {
                            app.send_command(AppCommand::DeleteAlarm(alarm.id));
                        }
                    });
                });
            }
        }

        if app.show_alarm_editor {
            ui.space(10.0);
            ui.card(|ui| {
                ui.strong(if app.alarm_draft.id == 0 {
                    "New Wake-Up Alarm"
                } else {
                    "Edit Wake-Up Alarm"
                });
                ui.space(6.0);

                ui.horizontal(|ui| {
                    ui.caption("Label");
                    Fill::new().min(140.0).max(280.0).show(ui, |ui| {
                        ui.add(TextEdit::new(&mut app.alarm_draft.label).hint("Morning Wake-Up"));
                    });
                });

                ui.space(6.0);
                ui.horizontal(|ui| {
                    ui.caption("Time");
                    ui.strong(&app.alarm_draft.time_string());
                    if ui.button("-1h").clicked() {
                        app.alarm_draft.hour = (app.alarm_draft.hour + 23) % 24;
                    }
                    if ui.button("+1h").clicked() {
                        app.alarm_draft.hour = (app.alarm_draft.hour + 1) % 24;
                    }
                    if ui.button("-5m").clicked() {
                        app.alarm_draft.minute = (app.alarm_draft.minute + 55) % 60;
                    }
                    if ui.button("+5m").clicked() {
                        app.alarm_draft.minute = (app.alarm_draft.minute + 5) % 60;
                    }
                    if ui.button("+1m").clicked() {
                        app.alarm_draft.minute = (app.alarm_draft.minute + 1) % 60;
                    }
                });

                ui.space(6.0);
                ui.horizontal(|ui| {
                    ui.caption("Repeat");
                    const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
                    for (idx, day) in DAYS.iter().enumerate() {
                        let bit = 1u8 << idx;
                        let active = (app.alarm_draft.days_mask & bit) != 0;
                        let clicked = if active {
                            ui.prominent_button(day).clicked()
                        } else {
                            ui.button(day).clicked()
                        };
                        if clicked {
                            app.alarm_draft.days_mask ^= bit;
                        }
                    }
                });
                ui.space(4.0);
                ui.horizontal(|ui| {
                    ui.caption("Presets");
                    if ui.button("Weekdays").clicked() {
                        app.alarm_draft.days_mask = 0b001_1111;
                    }
                    if ui.button("Every Day").clicked() {
                        app.alarm_draft.days_mask = 0x7F;
                    }
                    if ui.button("Once").clicked() {
                        app.alarm_draft.days_mask = 0;
                    }
                });

                ui.space(6.0);
                ui.horizontal(|ui| {
                    ui.caption("Source");
                    for kind in AlarmSourceKind::ALL {
                        let clicked = if app.alarm_draft.source_kind == kind {
                            ui.prominent_button(kind.label()).clicked()
                        } else {
                            ui.button(kind.label()).clicked()
                        };
                        if clicked {
                            app.alarm_draft.source_kind = kind;
                        }
                    }
                });

                if app.alarm_draft.source_kind == AlarmSourceKind::Playlist {
                    ui.space(6.0);
                    let playlists: Vec<(String, String)> = app
                        .library_feeds
                        .get(&LibraryTab::Playlists)
                        .map(|f| {
                            f.shelves
                                .iter()
                                .flat_map(|s| s.items.iter())
                                .filter_map(|it| {
                                    it.browse_id.clone().map(|bid| (bid, it.title.clone()))
                                })
                                .take(8)
                                .collect()
                        })
                        .unwrap_or_default();
                    if !playlists.is_empty() {
                        ScrollArea::horizontal()
                            .id("alarm_playlist_picks")
                            .height(40.0)
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    for (bid, title) in &playlists {
                                        let sel = app.alarm_draft.source_id == *bid;
                                        let clicked = if sel {
                                            ui.prominent_button(title).clicked()
                                        } else {
                                            ui.button(title).clicked()
                                        };
                                        if clicked {
                                            app.alarm_draft.source_id = bid.clone();
                                            app.alarm_draft.source_title = title.clone();
                                        }
                                    }
                                });
                            });
                    }
                    Fill::new().min(200.0).max(420.0).show(ui, |ui| {
                        let r = ui.add(
                            TextEdit::new(&mut app.alarm_draft.source_id)
                                .hint("Playlist Browse ID (e.g. VLPL...)"),
                        );
                        if r.changed && app.alarm_draft.source_title.is_empty() {
                            app.alarm_draft.source_title = app.alarm_draft.source_id.clone();
                        }
                    });
                } else if app.alarm_draft.source_kind == AlarmSourceKind::SearchRadio {
                    ui.space(6.0);
                    Fill::new().min(200.0).max(420.0).show(ui, |ui| {
                        let r = ui.add(
                            TextEdit::new(&mut app.alarm_draft.source_id)
                                .hint("Song, artist, or mood query (e.g. Morning Chill Acoustic)"),
                        );
                        if r.changed {
                            app.alarm_draft.source_title = app.alarm_draft.source_id.clone();
                        }
                    });
                }

                ui.space(6.0);
                ui.horizontal(|ui| {
                    ui.caption("Fade-In");
                    for secs in [15u16, 30, 45, 90, 180] {
                        let lbl = format!("{secs}s");
                        let clicked = if app.alarm_draft.fade_in_secs == secs {
                            ui.prominent_button(&lbl).clicked()
                        } else {
                            ui.button(&lbl).clicked()
                        };
                        if clicked {
                            app.alarm_draft.fade_in_secs = secs;
                        }
                    }
                });
                ui.space(6.0);
                ui.horizontal(|ui| {
                    ui.caption(&format!(
                        "Target Volume ({:.0}%)",
                        app.alarm_draft.target_volume * 100.0
                    ));
                    ui.add(
                        Slider::new(&mut app.alarm_draft.target_volume, 0.15..=1.0).width(160.0),
                    );
                });

                ui.space(6.0);
                ui.horizontal(|ui| {
                    ui.toggle(&mut app.alarm_draft.shuffle, "Shuffle playlist");
                    ui.spacer();
                    if ui.button("Cancel").clicked() {
                        app.show_alarm_editor = false;
                    }
                    if ui.prominent_button("Save Alarm").clicked() {
                        let mut to_save = app.alarm_draft.clone();
                        if to_save.source_kind == AlarmSourceKind::CurrentQueue {
                            to_save.source_title = "Current Queue".into();
                        } else if to_save.source_title.trim().is_empty() {
                            to_save.source_title = to_save.source_id.clone();
                        }
                        app.send_command(AppCommand::SaveAlarm(to_save));
                        app.show_alarm_editor = false;
                    }
                });
            });
        }
    });
}

/// Paints a crisp, scannable vector QR code with a white rounded quiet-zone frame.
fn paint_qr_code(ui: &mut Ui, data: &str, size_px: f32) {
    let r = ui.allocate(vec2(size_px, size_px));
    let mut p = ui.painter();
    p.fill(r, Corner::Radius(12.0), Color::WHITE);
    p.stroke(
        r,
        Corner::Radius(12.0),
        1.0,
        Color::rgba(0.0, 0.0, 0.0, 0.14),
    );

    let Ok(code) = qrcode::QrCode::new(data.as_bytes()) else {
        return;
    };
    let side = code.width();
    if side == 0 {
        return;
    }
    let quiet = 10.0;
    let inner = (size_px - quiet * 2.0).max(16.0);
    let cell = inner / side as f32;
    let dark = Color::rgb(0.06, 0.07, 0.10);

    let colors = code.into_colors();
    for row in 0..side {
        for col in 0..side {
            if colors[row * side + col] == qrcode::Color::Dark {
                let x = r.min.x + quiet + col as f32 * cell;
                let y = r.min.y + quiet + row as f32 * cell;
                p.fill(
                    rect(x, y, cell + 0.35, cell + 0.35),
                    Corner::Radius(0.0),
                    dark,
                );
            }
        }
    }
}
