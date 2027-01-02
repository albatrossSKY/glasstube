use std::time::Duration;

use gt_core::{AppCommand, PlaybackStatus, SavedVisualizerPreset, VisualizerColorMode};
use gt_visualizer::{BUILTIN_PRESETS, PresetCategory, VisualizerEngine};
use rust_glass::context::{Cursor, Order};
use rust_glass::input::Key;
use rust_glass::prelude::*;

use crate::GlassTubeApp;
use crate::artwork::draw_artwork;
use crate::media::{show_full_text_tooltip, truncate_str};

const LEFT_PANE_W: f32 = 256.0;
const RIGHT_PANE_W: f32 = 278.0;

/// UI state and lazily-initialized GPU/CPU engine for the Full-Screen Visualizer Studio.
pub struct VisualizerStudioState {
    engine: Option<VisualizerEngine>,
    pub frame_image_id: Option<ImageId>,
    pub thumb_ids: Vec<Option<ImageId>>,
    pub search_query: String,
    pub category: PresetCategory,
    pub show_left_pane: bool,
    pub show_right_pane: bool,
    pub cinema_fullscreen: bool,
    pub hud_idle_secs: f32,
    pub last_pointer: Option<Vec2>,
    pub save_name_buf: String,
    pub show_save_box: bool,
    pub prefer_cpu: bool,
}

impl Default for VisualizerStudioState {
    fn default() -> Self {
        Self {
            engine: None,
            frame_image_id: None,
            thumb_ids: vec![None; BUILTIN_PRESETS.len()],
            search_query: String::new(),
            category: PresetCategory::All,
            show_left_pane: true,
            show_right_pane: true,
            cinema_fullscreen: false,
            hud_idle_secs: 0.0,
            last_pointer: None,
            save_name_buf: String::new(),
            show_save_box: false,
            prefer_cpu: false,
        }
    }
}

impl VisualizerStudioState {
    /// Returns `(backend_label, is_gpu_accelerated)` for the System Diagnostic Dashboard.
    pub fn backend_diagnostics(&self) -> (String, bool) {
        if let Some(eng) = &self.engine {
            (eng.backend_label().to_string(), eng.is_gpu_backend())
        } else if self.prefer_cpu {
            ("CPU Fallback (forced)".to_string(), false)
        } else {
            (
                "Auto GPU/Software (lazy until Visualizer opened)".to_string(),
                true,
            )
        }
    }

    /// Releases cached `rust-glass` GPU texture handles after a graphics device reset.
    pub fn on_images_lost(&mut self) {
        self.frame_image_id = None;
        self.thumb_ids.fill(None);
    }

    pub fn ensure_engine(&mut self, initial_preset_id: &str) -> &mut VisualizerEngine {
        if self.engine.is_none() {
            let mut eng = if self.prefer_cpu {
                VisualizerEngine::new_cpu()
            } else {
                VisualizerEngine::new()
            };
            eng.select_preset_by_id(initial_preset_id);
            self.engine = Some(eng);
        }
        self.engine.as_mut().expect("engine initialized")
    }

    pub fn ensure_thumbnails(&mut self, ctx: &mut Context, initial_preset_id: &str) {
        if self.thumb_ids.len() != BUILTIN_PRESETS.len() {
            self.thumb_ids.resize(BUILTIN_PRESETS.len(), None);
        }
        let missing_any = self.thumb_ids.iter().any(|t| t.is_none());
        if !missing_any {
            return;
        }
        self.ensure_engine(initial_preset_id);
        for idx in 0..BUILTIN_PRESETS.len() {
            if self.thumb_ids[idx].is_none() {
                let (w, h, rgba) = self
                    .engine
                    .as_mut()
                    .expect("engine initialized")
                    .render_preset_thumbnail(idx);
                self.thumb_ids[idx] = Some(ctx.add_image(w, h, rgba));
            }
        }
    }

    /// Renders one live frame from `gt-visualizer` and uploads it cleanly to `rust-glass`.
    pub fn step_and_upload(
        &mut self,
        ctx: &mut Context,
        initial_preset_id: &str,
        size: (u32, u32),
        telemetry: &gt_core::AudioTelemetry,
        palette: Option<gt_core::DynamicPalette>,
        reduce_motion: bool,
    ) -> ImageId {
        let (target_w, target_h) = size;
        let dt = if reduce_motion {
            0.008
        } else {
            ctx.dt.clamp(0.008, 0.05)
        };
        let eng = self.ensure_engine(initial_preset_id);
        let rgba = eng
            .render_frame(target_w, target_h, dt, telemetry, palette)
            .to_vec();

        if let Some(old_id) = self.frame_image_id.take() {
            ctx.remove_image(old_id);
        }
        let id = ctx.add_image(target_w, target_h, rgba);
        self.frame_image_id = Some(id);
        id
    }
}

/// Renders the Full-Screen Cinema Visualizer covering 100% of the screen with an auto-hiding
/// Liquid Glass transport & preset HUD.
pub fn show_visualizer_cinema(app: &mut GlassTubeApp, ctx: &mut Context) {
    let screen = ctx.screen;

    // Escape exits Full-Screen Cinema mode cleanly.
    if ctx.input.take_key(Key::Escape) {
        app.set_visualizer_fullscreen(false);
        return;
    }

    // Track pointer activity for auto-hiding HUD (fades cleanly after 3 seconds idle).
    if ctx.input.pointer != app.visualizer_studio.last_pointer || ctx.input.pressed {
        app.visualizer_studio.last_pointer = ctx.input.pointer;
        app.visualizer_studio.hud_idle_secs = 0.0;
    } else {
        app.visualizer_studio.hud_idle_secs =
            (app.visualizer_studio.hud_idle_secs + ctx.dt.clamp(0.0, 0.1)).min(10.0);
    }

    // Quick preset cycling with '[' / ']' while in Cinema Mode.
    if ctx.ime_area.is_none() {
        if ctx.input.take_key(Key::Char('[')) {
            let init_id = app.config.last_visualizer_preset.clone();
            let eng = app.visualizer_studio.ensure_engine(&init_id);
            eng.prev_preset();
            app.config.last_visualizer_preset = eng.active_preset().id.to_string();
            app.mark_config_dirty();
            app.visualizer_studio.hud_idle_secs = 0.0;
        } else if ctx.input.take_key(Key::Char(']')) {
            let init_id = app.config.last_visualizer_preset.clone();
            let eng = app.visualizer_studio.ensure_engine(&init_id);
            eng.next_preset();
            app.config.last_visualizer_preset = eng.active_preset().id.to_string();
            app.mark_config_dirty();
            app.visualizer_studio.hud_idle_secs = 0.0;
        }
    }

    let aspect = (screen.width() / screen.height().max(1.0)).clamp(1.0, 2.4);
    let render_h = if app.visualizer_studio.prefer_cpu {
        240u32
    } else {
        480u32
    };
    let render_w = ((render_h as f32 * aspect).round() as u32).clamp(320, 960);

    let init_id = app.config.last_visualizer_preset.clone();
    let palette = app.effective_palette();
    let telemetry = app.audio_telemetry;
    let img_id = app.visualizer_studio.step_and_upload(
        ctx,
        &init_id,
        (render_w, render_h),
        &telemetry,
        palette,
        app.config.reduce_motion,
    );

    // Paint edge-to-edge full-screen generative canvas.
    ctx.painter(0, screen)
        .image(screen, 0.0, img_id, rect(0.0, 0.0, 1.0, 1.0), Color::WHITE);

    if !app.config.reduce_motion {
        ctx.request_repaint_after(Duration::from_millis(16));
    }

    // Show floating Liquid Glass HUD when mouse moved recently (or near bottom edge).
    let near_bottom = ctx
        .input
        .pointer
        .is_some_and(|p| p.y >= screen.max.y - 128.0);
    if app.visualizer_studio.hud_idle_secs < 3.0 || near_bottom {
        let hud_w = (screen.width() - 48.0).clamp(420.0, 860.0);
        let hud_h = 84.0;
        let hud_rect = rect(
            screen.center().x - hud_w * 0.5,
            screen.max.y - hud_h - 24.0,
            hud_w,
            hud_h,
        );

        let (preset_name, fps, backend) = {
            let eng = app.visualizer_studio.ensure_engine(&init_id);
            (
                eng.active_preset().name.to_string(),
                eng.last_fps(),
                eng.backend_label().to_string(),
            )
        };
        let bpm = app.audio_telemetry.estimated_bpm;

        Panel::new("cinema_hud", hud_rect)
            .order(Order::Bar)
            .corner(Corner::Radius(24.0))
            .padding(12.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    // Track art + title/artist
                    let track = app.active_track.clone();
                    if let Some(t) = &track {
                        draw_artwork(
                            ui,
                            &mut app.artwork,
                            &app.cmd_tx,
                            t.thumbnail_url.as_deref(),
                            vec2(52.0, 52.0),
                            10.0,
                            false,
                        );
                        ui.space(10.0);
                    }
                    ui.vertical(210.0, |ui| {
                        let title = track
                            .as_ref()
                            .map(|t| truncate_str(&t.title, 26))
                            .unwrap_or_else(|| "Visualizer Cinema".to_string());
                        ui.strong(&title);
                        let sub = if bpm > 40.0 {
                            format!("{preset_name} · {bpm:.0} BPM · {fps:.0} FPS")
                        } else {
                            format!("{preset_name} · {fps:.0} FPS · {backend}")
                        };
                        ui.caption(&truncate_str(&sub, 34));
                    });

                    ui.spacer();

                    // Playback transport
                    if ui.add(Button::icon_only(Icon::Backward).clear()).clicked() {
                        app.send_command(AppCommand::PrevTrack);
                    }
                    let play_icon = if app.playback.status == PlaybackStatus::Playing {
                        Icon::Pause
                    } else {
                        Icon::Play
                    };
                    if ui.add(Button::icon_only(play_icon).prominent()).clicked() {
                        app.send_command(AppCommand::TogglePlayPause);
                    }
                    if ui.add(Button::icon_only(Icon::Forward).clear()).clicked() {
                        app.send_command(AppCommand::NextTrack);
                    }

                    ui.space(10.0);

                    // Preset prev / next / randomize
                    let prev_r = ui.add(Button::icon_only(Icon::ChevronLeft).small().clear());
                    show_full_text_tooltip(ui, &prev_r, "Previous Preset ([)");
                    if prev_r.clicked() {
                        let eng = app.visualizer_studio.ensure_engine(&init_id);
                        eng.prev_preset();
                        app.config.last_visualizer_preset = eng.active_preset().id.to_string();
                        app.mark_config_dirty();
                    }

                    let next_r = ui.add(Button::icon_only(Icon::ChevronRight).small().clear());
                    show_full_text_tooltip(ui, &next_r, "Next Preset (])");
                    if next_r.clicked() {
                        let eng = app.visualizer_studio.ensure_engine(&init_id);
                        eng.next_preset();
                        app.config.last_visualizer_preset = eng.active_preset().id.to_string();
                        app.mark_config_dirty();
                    }

                    let rand_r = ui.add(Button::new("Mix").icon(Icon::Flash).small().clear());
                    show_full_text_tooltip(ui, &rand_r, "Randomize Live Parameters");
                    if rand_r.clicked() {
                        app.visualizer_studio
                            .ensure_engine(&init_id)
                            .randomize_params();
                    }

                    let exit_r = ui.add(Button::new("Exit").icon(Icon::Close).small());
                    show_full_text_tooltip(ui, &exit_r, "Exit Full Screen (Esc / F11)");
                    if exit_r.clicked() {
                        app.set_visualizer_fullscreen(false);
                    }
                });
            });
    }
}

/// Renders the full 3-Pane **Visualizer Studio** workspace (Left Preset Browser with thumbnails,
/// Center 60fps Live Reactive Canvas, Right Real-Time Parameter Inspector).
pub fn show_visualizer_studio_view(app: &mut GlassTubeApp, ctx: &mut Context, area: Rect) {
    let init_id = app.config.last_visualizer_preset.clone();
    app.visualizer_studio.ensure_engine(&init_id);
    app.visualizer_studio.ensure_thumbnails(ctx, &init_id);

    let gap = 12.0;
    let wide = area.width() >= 920.0;
    let show_left = app.visualizer_studio.show_left_pane && area.width() >= 620.0;
    let show_right = app.visualizer_studio.show_right_pane && wide;

    let left_w = if show_left { LEFT_PANE_W } else { 0.0 };
    let right_w = if show_right { RIGHT_PANE_W } else { 0.0 };
    let center_x = area.min.x + if show_left { left_w + gap } else { 0.0 };
    let center_w = (area.width()
        - left_w
        - right_w
        - if show_left { gap } else { 0.0 }
        - if show_right { gap } else { 0.0 })
    .max(240.0);

    // 1. Left Pane: Searchable Preset Browser with Live Rendered Thumbnails
    if show_left {
        let left_rect = rect(area.min.x, area.min.y, left_w, area.height());
        show_preset_browser_pane(app, ctx, left_rect, &init_id);
    }

    // 2. Center Stage: Full-Bleed Live 60fps WGSL Canvas + Studio Bar
    let center_rect = rect(center_x, area.min.y, center_w, area.height());
    show_center_canvas_stage(app, ctx, center_rect, &init_id);

    // 3. Right Pane: Real-Time Parameter Controls & Custom Preset Saver
    if show_right {
        let right_rect = rect(area.max.x - right_w, area.min.y, right_w, area.height());
        show_parameter_inspector_pane(app, ctx, right_rect, &init_id);
    }

    if !app.config.reduce_motion {
        ctx.request_repaint_after(Duration::from_millis(16));
    }
}

fn show_preset_browser_pane(
    app: &mut GlassTubeApp,
    ctx: &mut Context,
    pane_rect: Rect,
    init_id: &str,
) {
    let list_h = (pane_rect.height() - 148.0).max(120.0);
    let active_idx = app.visualizer_studio.ensure_engine(init_id).preset_index();

    Panel::new("viz_preset_browser", pane_rect)
        .order(Order::Window)
        .corner(Corner::Radius(20.0))
        .padding(14.0)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.strong("Presets");
                ui.spacer();
                ui.caption(&format!("{} scenes", BUILTIN_PRESETS.len()));
            });
            ui.space(6.0);

            ui.add(
                TextEdit::new(&mut app.visualizer_studio.search_query)
                    .search()
                    .hint("Filter presets…"),
            );
            ui.space(6.0);

            ScrollArea::horizontal()
                .id("viz_cat_chips")
                .height(36.0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for cat in PresetCategory::ALL {
                            let active = app.visualizer_studio.category == cat;
                            let btn = if active {
                                Button::new(cat.label()).small().prominent()
                            } else {
                                Button::new(cat.label()).small().clear()
                            };
                            if ui.add(btn).clicked() {
                                app.visualizer_studio.category = cat;
                            }
                        }
                    });
                });

            ui.space(6.0);
            ui.separator();
            ui.space(6.0);

            let query = app
                .visualizer_studio
                .search_query
                .trim()
                .to_ascii_lowercase();
            let active_cat = app.visualizer_studio.category;
            let saved_list = app.config.saved_visualizer_presets.clone();
            let mut delete_saved_idx: Option<usize> = None;

            ScrollArea::new()
                .id("viz_preset_list")
                .height(list_h)
                .fade(10.0, 18.0)
                .show(ui, |ui| {
                    // User-saved custom presets (if any)
                    if !saved_list.is_empty() {
                        ui.caption("SAVED CUSTOM");
                        ui.space(4.0);
                        for (s_idx, saved) in saved_list.iter().enumerate() {
                            if !query.is_empty()
                                && !saved.name.to_ascii_lowercase().contains(&query)
                            {
                                continue;
                            }
                            ui.horizontal(|ui| {
                                let label = truncate_str(&saved.name, 20);
                                Fill::new().min(100.0).show(ui, |ui| {
                                    if ui.add(Button::new(&label).small().clear()).clicked() {
                                        app.visualizer_studio
                                            .ensure_engine(init_id)
                                            .apply_custom_preset(
                                                &saved.base_preset_id,
                                                saved.params,
                                            );
                                    }
                                });
                                if ui
                                    .add(Button::icon_only(Icon::Close).small().clear())
                                    .clicked()
                                {
                                    delete_saved_idx = Some(s_idx);
                                }
                            });
                            ui.space(4.0);
                        }
                        ui.separator();
                        ui.space(6.0);
                    }

                    // Built-in presets with live rendered preview thumbnails
                    for (idx, preset) in BUILTIN_PRESETS.iter().enumerate() {
                        if active_cat != PresetCategory::All && preset.category != active_cat {
                            continue;
                        }
                        if !query.is_empty()
                            && !preset.name.to_ascii_lowercase().contains(&query)
                            && !preset.subtitle.to_ascii_lowercase().contains(&query)
                        {
                            continue;
                        }

                        let is_selected = idx == active_idx;
                        let card_w = ui.available_width().max(160.0);
                        let card_h = 114.0;
                        let resp = ui.allocate_response(vec2(card_w, card_h), Sense::Click);
                        let r = resp.rect;
                        let accent = ui.ctx.theme.accent;
                        let dark = ui.ctx.theme.dark;

                        if resp.hovered {
                            ui.ctx.cursor = Cursor::Pointer;
                        }

                        let bg = if is_selected {
                            accent.alpha(if dark { 0.24 } else { 0.18 })
                        } else if resp.hovered {
                            Color::rgba(1.0, 1.0, 1.0, if dark { 0.10 } else { 0.55 })
                        } else {
                            Color::rgba(1.0, 1.0, 1.0, if dark { 0.05 } else { 0.35 })
                        };
                        let border = if is_selected {
                            accent.alpha(0.85)
                        } else {
                            Color::rgba(1.0, 1.0, 1.0, if dark { 0.12 } else { 0.10 })
                        };

                        let thumb_r = rect(r.min.x + 6.0, r.min.y + 6.0, card_w - 12.0, 68.0);
                        let title_style = TextStyle::new(13.0)
                            .weight(Weight::Semibold)
                            .truncate(card_w - 16.0);
                        let title_layout = ui.layout_text(preset.name, &title_style);
                        let cat_style = TextStyle::new(11.0).truncate(card_w - 16.0);
                        let cat_layout = ui.layout_text(preset.category.label(), &cat_style);
                        let text_col = if is_selected {
                            accent
                        } else {
                            ui.surface.text_color()
                        };
                        let sub_col = ui.surface.secondary_color();

                        {
                            let mut p = ui.painter();
                            p.fill(r, Corner::Radius(13.0), bg);
                            p.stroke(
                                r,
                                Corner::Radius(13.0),
                                if is_selected { 1.6 } else { 1.0 },
                                border,
                            );
                            if let Some(tid) =
                                app.visualizer_studio.thumb_ids.get(idx).and_then(|t| *t)
                            {
                                p.image(
                                    thumb_r,
                                    Corner::Radius(9.0),
                                    tid,
                                    rect(0.0, 0.0, 1.0, 1.0),
                                    Color::WHITE,
                                );
                            } else {
                                p.fill(thumb_r, Corner::Radius(9.0), Color::black(0.6));
                            }
                            p.text(
                                vec2(r.min.x + 9.0, thumb_r.max.y + 5.0),
                                &title_layout,
                                text_col,
                            );
                            p.text(
                                vec2(r.min.x + 9.0, thumb_r.max.y + 22.0),
                                &cat_layout,
                                sub_col,
                            );
                        }

                        show_full_text_tooltip(ui, &resp, preset.subtitle);
                        if resp.clicked() {
                            app.visualizer_studio
                                .ensure_engine(init_id)
                                .select_preset(idx);
                            app.config.last_visualizer_preset = preset.id.to_string();
                            app.mark_config_dirty();
                        }
                        ui.space(8.0);
                    }
                });

            if let Some(del_i) = delete_saved_idx
                && del_i < app.config.saved_visualizer_presets.len()
            {
                app.config.saved_visualizer_presets.remove(del_i);
                app.mark_config_dirty();
            }
        });
}

fn show_center_canvas_stage(
    app: &mut GlassTubeApp,
    ctx: &mut Context,
    stage_rect: Rect,
    init_id: &str,
) {
    let aspect = (stage_rect.width() / stage_rect.height().max(1.0)).clamp(0.8, 2.4);
    let render_h = if app.visualizer_studio.prefer_cpu {
        192u32
    } else {
        360u32
    };
    let render_w = ((render_h as f32 * aspect).round() as u32).clamp(240, 720);

    let palette = app.effective_palette();
    let telemetry = app.audio_telemetry;
    let img_id = app.visualizer_studio.step_and_upload(
        ctx,
        init_id,
        (render_w, render_h),
        &telemetry,
        palette,
        app.config.reduce_motion,
    );

    let (preset_name, preset_sub, fps, backend) = {
        let eng = app.visualizer_studio.ensure_engine(init_id);
        (
            eng.active_preset().name.to_string(),
            eng.active_preset().subtitle.to_string(),
            eng.last_fps(),
            eng.backend_label().to_string(),
        )
    };
    let bpm = app.audio_telemetry.estimated_bpm;

    // Render live canvas cleanly inside a rounded optical frame
    {
        let mut p = ctx.painter(1, stage_rect);
        p.image(
            stage_rect,
            Corner::Radius(20.0),
            img_id,
            rect(0.0, 0.0, 1.0, 1.0),
            Color::WHITE,
        );
        p.stroke(
            stage_rect,
            Corner::Radius(20.0),
            1.2,
            Color::rgba(1.0, 1.0, 1.0, 0.18),
        );
    }

    // Floating top toolbar inside canvas (Presets toggle, Controls toggle, Full Screen)
    let top_bar_rect = rect(
        stage_rect.min.x + 12.0,
        stage_rect.min.y + 12.0,
        (stage_rect.width() - 24.0).max(180.0),
        44.0,
    );
    Panel::new("viz_stage_top_bar", top_bar_rect)
        .order(Order::Window)
        .corner(Corner::Radius(16.0))
        .padding(6.0)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                let left_btn = if app.visualizer_studio.show_left_pane {
                    Button::new("Presets").icon(Icon::Grid).small().prominent()
                } else {
                    Button::new("Presets").icon(Icon::Grid).small().clear()
                };
                if ui.add(left_btn).clicked() {
                    app.visualizer_studio.show_left_pane = !app.visualizer_studio.show_left_pane;
                }

                let prev_r = ui.add(Button::icon_only(Icon::ChevronLeft).small().clear());
                show_full_text_tooltip(ui, &prev_r, "Previous Preset");
                if prev_r.clicked() {
                    let eng = app.visualizer_studio.ensure_engine(init_id);
                    eng.prev_preset();
                    app.config.last_visualizer_preset = eng.active_preset().id.to_string();
                    app.mark_config_dirty();
                }

                let next_r = ui.add(Button::icon_only(Icon::ChevronRight).small().clear());
                show_full_text_tooltip(ui, &next_r, "Next Preset");
                if next_r.clicked() {
                    let eng = app.visualizer_studio.ensure_engine(init_id);
                    eng.next_preset();
                    app.config.last_visualizer_preset = eng.active_preset().id.to_string();
                    app.mark_config_dirty();
                }

                ui.spacer();

                let right_btn = if app.visualizer_studio.show_right_pane {
                    Button::new("Controls")
                        .icon(Icon::Sliders)
                        .small()
                        .prominent()
                } else {
                    Button::new("Controls").icon(Icon::Sliders).small().clear()
                };
                if ui.add(right_btn).clicked() {
                    app.visualizer_studio.show_right_pane = !app.visualizer_studio.show_right_pane;
                }

                let fs_r = ui.add(
                    Button::new("Full Screen")
                        .icon(Icon::Window)
                        .small()
                        .prominent(),
                );
                show_full_text_tooltip(ui, &fs_r, "Full-Screen Cinema Mode (F11)");
                if fs_r.clicked() {
                    app.set_visualizer_fullscreen(true);
                }
            });
        });

    // Floating bottom status strip (Preset Name · Live BPM · FPS · GPU Backend)
    let foot_rect = rect(
        stage_rect.min.x + 12.0,
        stage_rect.max.y - 54.0,
        (stage_rect.width() - 24.0).max(180.0),
        42.0,
    );
    Panel::new("viz_stage_footer", foot_rect)
        .order(Order::Window)
        .corner(Corner::Radius(14.0))
        .padding(8.0)
        .show(ctx, |ui| {
            let avail_w = ui.available_width().max(120.0);
            let row_r = ui.allocate(vec2(avail_w, 24.0));
            let title_style = TextStyle::new(13.0).truncate((avail_w * 0.42).max(90.0));
            let title_layout = ui.layout_text(&preset_name, &title_style);
            let metrics = if bpm > 40.0 {
                format!("{bpm:.0} BPM · {fps:.0} FPS · {backend}")
            } else {
                format!("{fps:.0} FPS · {backend}")
            };
            let meta_style = TextStyle::new(11.5).truncate((avail_w * 0.48).max(90.0));
            let meta_layout = ui.layout_text(&metrics, &meta_style);

            let sub_layout = if avail_w >= 540.0 {
                let sub_max = (avail_w - title_layout.size.x - meta_layout.size.x - 36.0).max(0.0);
                if sub_max >= 80.0 {
                    Some(ui.layout_text(&preset_sub, &TextStyle::new(11.5).truncate(sub_max)))
                } else {
                    None
                }
            } else {
                None
            };

            let mut p = ui.painter();
            let title_x = row_r.min.x + 4.0;
            p.text(
                vec2(title_x, row_r.center().y - title_layout.size.y * 0.5),
                &title_layout,
                Color::WHITE.alpha(0.95),
            );
            if let Some(sl) = sub_layout {
                p.text(
                    vec2(
                        title_x + title_layout.size.x + 12.0,
                        row_r.center().y - sl.size.y * 0.5,
                    ),
                    &sl,
                    Color::WHITE.alpha(0.62),
                );
            }
            p.text(
                vec2(
                    (row_r.max.x - meta_layout.size.x - 4.0)
                        .max(title_x + title_layout.size.x + 8.0),
                    row_r.center().y - meta_layout.size.y * 0.5,
                ),
                &meta_layout,
                Color::WHITE.alpha(0.68),
            );
        });
}

fn show_parameter_inspector_pane(
    app: &mut GlassTubeApp,
    ctx: &mut Context,
    pane_rect: Rect,
    init_id: &str,
) {
    let scroll_h = (pane_rect.height() - 64.0).max(140.0);

    Panel::new("viz_param_inspector", pane_rect)
        .order(Order::Window)
        .corner(Corner::Radius(20.0))
        .padding(14.0)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.strong("Controls");
                ui.spacer();
                let rand_r = ui.add(Button::new("Mix").icon(Icon::Flash).small().clear());
                show_full_text_tooltip(ui, &rand_r, "Randomize Parameters");
                if rand_r.clicked() {
                    app.visualizer_studio
                        .ensure_engine(init_id)
                        .randomize_params();
                }
                let reset_r = ui.add(Button::new("Reset").small().clear());
                if reset_r.clicked() {
                    app.visualizer_studio.ensure_engine(init_id).reset_params();
                }
            });
            ui.space(6.0);
            ui.separator();
            ui.space(6.0);

            let mut params = app.visualizer_studio.ensure_engine(init_id).params();
            let active_base_id = app
                .visualizer_studio
                .ensure_engine(init_id)
                .active_preset()
                .id
                .to_string();
            let mut changed = false;

            ScrollArea::new()
                .id("viz_params_scroll")
                .height(scroll_h)
                .fade(10.0, 16.0)
                .show(ui, |ui| {
                    ui.caption("COLOR HARMONY");
                    ui.space(4.0);
                    ScrollArea::horizontal()
                        .id("viz_color_modes")
                        .height(34.0)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                for cm in VisualizerColorMode::ALL {
                                    let btn = if params.color_mode == cm {
                                        Button::new(cm.label()).small().prominent()
                                    } else {
                                        Button::new(cm.label()).small().clear()
                                    };
                                    if ui.add(btn).clicked() {
                                        params.color_mode = cm;
                                        changed = true;
                                    }
                                }
                            });
                        });

                    ui.space(10.0);
                    ui.caption("SPATIAL & FEEDBACK");
                    ui.space(4.0);

                    changed |= param_slider(
                        ui,
                        "Feedback Decay",
                        &format!("{:.0}%", params.feedback_decay * 100.0),
                        &mut params.feedback_decay,
                        0.0..=0.96,
                    );
                    changed |= param_slider(
                        ui,
                        "Vortex Taper / Depth",
                        &format!("{:.2}", params.vortex_taper),
                        &mut params.vortex_taper,
                        0.0..=1.0,
                    );
                    changed |= param_slider(
                        ui,
                        "Folds / Symmetry",
                        &format!("{:.0}", params.folds.round()),
                        &mut params.folds,
                        1.0..=12.0,
                    );
                    changed |= param_slider(
                        ui,
                        "Spread / History Span",
                        &format!("{:.2}", params.spread),
                        &mut params.spread,
                        0.2..=2.0,
                    );

                    ui.space(8.0);
                    ui.caption("WAVEFORM & OPTICS");
                    ui.space(4.0);

                    changed |= param_slider(
                        ui,
                        "Waveform Height",
                        &format!("{:.2}", params.waveform_displacement),
                        &mut params.waveform_displacement,
                        0.0..=2.0,
                    );
                    changed |= param_slider(
                        ui,
                        "Line Width",
                        &format!("{:.2}", params.line_width),
                        &mut params.line_width,
                        0.25..=2.5,
                    );
                    changed |= param_slider(
                        ui,
                        "Halo / Bloom",
                        &format!("{:.2}", params.halo),
                        &mut params.halo,
                        0.0..=2.0,
                    );
                    changed |= param_slider(
                        ui,
                        "Motion Speed",
                        &format!("{:.2}×", params.speed),
                        &mut params.speed,
                        0.1..=2.5,
                    );
                    changed |= param_slider(
                        ui,
                        "Beat Reactivity",
                        &format!("{:.2}", params.beat_reactivity),
                        &mut params.beat_reactivity,
                        0.0..=2.0,
                    );

                    ui.space(10.0);
                    ui.separator();
                    ui.space(8.0);

                    // Save custom preset to config.toml
                    ui.caption("SAVE CUSTOM PRESET");
                    ui.space(4.0);
                    ui.horizontal(|ui| {
                        Fill::new().min(100.0).show(ui, |ui| {
                            ui.add(
                                TextEdit::new(&mut app.visualizer_studio.save_name_buf)
                                    .hint("My Cosmic Vortex…"),
                            );
                        });
                        if ui.add(Button::new("Save").small().prominent()).clicked() {
                            let name = app.visualizer_studio.save_name_buf.trim().to_string();
                            if !name.is_empty() {
                                app.config
                                    .saved_visualizer_presets
                                    .retain(|p| !p.name.eq_ignore_ascii_case(&name));
                                app.config
                                    .saved_visualizer_presets
                                    .push(SavedVisualizerPreset {
                                        name: name.clone(),
                                        base_preset_id: active_base_id.clone(),
                                        params,
                                    });
                                app.visualizer_studio.save_name_buf.clear();
                                app.mark_config_dirty();
                                ui.ctx.toast(
                                    Some(Icon::Check),
                                    format!("Saved visualizer preset \"{name}\"."),
                                );
                            }
                        }
                    });
                });

            if changed {
                app.visualizer_studio
                    .ensure_engine(init_id)
                    .set_params(params);
            }
        });
}

fn param_slider(
    ui: &mut Ui,
    label: &str,
    readout: &str,
    val: &mut f32,
    range: std::ops::RangeInclusive<f32>,
) -> bool {
    let slider_w = (ui.available_width() - 14.0).max(120.0);
    ui.horizontal(|ui| {
        ui.caption(label);
        ui.spacer();
        ui.caption(readout);
        ui.space(12.0);
    });
    let r = ui.add(Slider::new(val, range).width(slider_w));
    ui.ctx.access_label(r.id, label);
    ui.space(4.0);
    r.changed
}
