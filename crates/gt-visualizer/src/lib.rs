mod cpu;
mod gpu;
pub mod presets;

use gt_core::{AudioTelemetry, DynamicPalette, VisualizerColorMode, VisualizerParams};

use crate::cpu::CpuVisualizerBackend;
use crate::gpu::{GpuUniforms, GpuVisualizerBackend};
pub use crate::presets::{
    BUILTIN_PRESETS, PresetCategory, VisualizerPreset, find_preset_index, resolve_palette,
};

enum Backend {
    Gpu(Box<GpuVisualizerBackend>),
    Cpu(CpuVisualizerBackend),
}

/// Real-time 60fps pure-Rust generative audio visualizer engine (`wgpu` WGSL ping-pong GPU
/// backend with automatic deterministic CPU fallback).
pub struct VisualizerEngine {
    backend: Backend,
    preset_index: usize,
    params: VisualizerParams,
    time_secs: f32,
    frame_index: u32,
    rng_state: u64,
    last_fps: f32,
}

impl Default for VisualizerEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl VisualizerEngine {
    /// Creates a live visualizer engine, automatically selecting the `wgpu` GPU shader pipeline
    /// when a graphics adapter is present, or falling back seamlessly to the CPU renderer.
    pub fn new() -> Self {
        let backend = match GpuVisualizerBackend::try_new() {
            Some(gpu) => Backend::Gpu(Box::new(gpu)),
            None => {
                tracing::warn!("gt-visualizer: no GPU adapter found; using CPU fallback backend");
                Backend::Cpu(CpuVisualizerBackend::new())
            }
        };
        Self::with_backend(backend)
    }

    /// Creates a deterministic CPU-backed engine (ideal for headless tests without GPU access).
    pub fn new_cpu() -> Self {
        Self::with_backend(Backend::Cpu(CpuVisualizerBackend::new()))
    }

    /// Creates a software-fallback engine, preferring a `wgpu` software adapter (WARP/lavapipe)
    /// and falling back deterministically to the pure-CPU renderer when unavailable.
    pub fn new_fallback_gpu_or_cpu() -> Self {
        let backend = match GpuVisualizerBackend::try_new_with_fallback(true) {
            Some(gpu) => Backend::Gpu(Box::new(gpu)),
            None => Backend::Cpu(CpuVisualizerBackend::new()),
        };
        Self::with_backend(backend)
    }

    /// Returns `true` if the active visualizer backend is running on `wgpu` (hardware or software GPU).
    pub fn is_gpu_backend(&self) -> bool {
        matches!(self.backend, Backend::Gpu(_))
    }

    fn with_backend(backend: Backend) -> Self {
        let preset_index = 0;
        let params = BUILTIN_PRESETS[preset_index].default_params;
        Self {
            backend,
            preset_index,
            params,
            time_secs: 0.0,
            frame_index: 0,
            rng_state: 0x9E37_79B9_7F4A_7C15,
            last_fps: 60.0,
        }
    }

    pub fn backend_label(&self) -> &str {
        match &self.backend {
            Backend::Gpu(g) => g.backend_label(),
            Backend::Cpu(_) => "CPU Fallback",
        }
    }

    pub fn preset_index(&self) -> usize {
        self.preset_index
    }

    pub fn active_preset(&self) -> &'static VisualizerPreset {
        &BUILTIN_PRESETS[self.preset_index]
    }

    pub fn params(&self) -> VisualizerParams {
        self.params
    }

    pub fn params_mut(&mut self) -> &mut VisualizerParams {
        &mut self.params
    }

    pub fn set_params(&mut self, params: VisualizerParams) {
        self.params = params;
    }

    pub fn last_fps(&self) -> f32 {
        self.last_fps
    }

    /// Switches to built-in preset at `index`, loading its default parameters and clearing feedback trails.
    pub fn select_preset(&mut self, index: usize) {
        let idx = index % BUILTIN_PRESETS.len();
        self.preset_index = idx;
        self.params = BUILTIN_PRESETS[idx].default_params;
        self.clear_feedback();
    }

    /// Selects a preset by its string ID (falling back to preset 0 if unknown).
    pub fn select_preset_by_id(&mut self, id: &str) {
        self.select_preset(find_preset_index(id));
    }

    /// Applies a preset by ID along with custom saved parameters.
    pub fn apply_custom_preset(&mut self, base_id: &str, params: VisualizerParams) {
        self.preset_index = find_preset_index(base_id);
        self.params = params;
        self.clear_feedback();
    }

    pub fn next_preset(&mut self) {
        self.select_preset((self.preset_index + 1) % BUILTIN_PRESETS.len());
    }

    pub fn prev_preset(&mut self) {
        let n = BUILTIN_PRESETS.len();
        self.select_preset((self.preset_index + n - 1) % n);
    }

    pub fn reset_params(&mut self) {
        self.params = self.active_preset().default_params;
    }

    /// Mutates live parameters into a musically pleasing new variation.
    pub fn randomize_params(&mut self) {
        let mut next_f = || {
            // xorshift64*
            self.rng_state ^= self.rng_state >> 12;
            self.rng_state ^= self.rng_state << 25;
            self.rng_state ^= self.rng_state >> 27;
            let v = self.rng_state.wrapping_mul(0x2545_F491_4F6C_DD1D);
            ((v >> 40) as f32) / ((1u32 << 24) as f32)
        };
        let color_modes = VisualizerColorMode::ALL;
        let cm_idx = (next_f() * color_modes.len() as f32) as usize % color_modes.len();
        self.params = VisualizerParams {
            feedback_decay: 0.65 + next_f() * 0.28,
            vortex_taper: 0.20 + next_f() * 0.70,
            folds: (2.0 + next_f() * 8.0).round(),
            waveform_displacement: 0.75 + next_f() * 0.95,
            spread: 0.70 + next_f() * 0.85,
            line_width: 0.65 + next_f() * 1.15,
            halo: 0.85 + next_f() * 0.95,
            speed: 0.60 + next_f() * 1.15,
            beat_reactivity: 0.80 + next_f() * 0.95,
            color_mode: color_modes[cm_idx],
        };
    }

    pub fn clear_feedback(&mut self) {
        match &mut self.backend {
            Backend::Gpu(g) => g.clear_feedback(),
            Backend::Cpu(c) => c.clear_feedback(),
        }
    }

    /// Advances simulation by `dt` seconds and renders one RGBA8 frame (`width * height * 4` bytes).
    pub fn render_frame(
        &mut self,
        width: u32,
        height: u32,
        dt: f32,
        telemetry: &AudioTelemetry,
        album_palette: Option<DynamicPalette>,
    ) -> &[u8] {
        let safe_dt = dt.clamp(0.004, 0.05);
        self.time_secs += safe_dt;
        self.frame_index = self.frame_index.wrapping_add(1);
        let inst_fps = (1.0 / safe_dt).clamp(1.0, 240.0);
        self.last_fps = self.last_fps * 0.9 + inst_fps * 0.1;

        let preset = self.active_preset();
        let palette = resolve_palette(preset, self.params.color_mode, album_palette);

        // When audio is idle/silent, blend in a gentle living ambient breath so the canvas
        // stays alive and inviting even before pressing Play.
        let mut live = *telemetry;
        if live.peak_energy < 0.015 {
            let t = self.time_secs;
            for i in 0..64 {
                let f = i as f32 / 64.0;
                let v = 0.22
                    + 0.16 * (t * 1.3 + f * 7.0).sin().abs()
                    + 0.08 * (t * 0.7 - f * 4.0).cos().abs();
                live.bands_64[i] = v;
                if i < 32 {
                    live.bands[i] = v;
                }
                live.waveform[i] = (t * 2.1 + f * 12.56).sin() * 0.24;
            }
            live.bass = 0.30 + 0.10 * (t * 1.6).sin().abs();
            live.mids = 0.26 + 0.08 * (t * 1.1).cos().abs();
            live.treble = 0.20 + 0.07 * (t * 2.3).sin().abs();
            live.beat_energy = (t * 1.9).sin().max(0.0).powi(6) * 0.45;
            live.rms_left = 0.28;
            live.rms_right = 0.28;
        }

        match &mut self.backend {
            Backend::Gpu(g) => {
                let uniforms = GpuUniforms::build(
                    width,
                    height,
                    self.time_secs,
                    safe_dt,
                    preset.shader_mode,
                    self.params,
                    palette,
                    &live,
                    self.frame_index,
                );
                g.render(width, height, &uniforms)
            }
            Backend::Cpu(c) => c.render(
                width,
                height,
                self.time_secs,
                preset.shader_mode,
                self.params,
                palette,
                &live,
            ),
        }
    }

    /// Renders a crisp `144×82` preview thumbnail using the engine's real active backend
    /// (actual WGSL GPU shaders when a GPU is available, or CPU fallback otherwise).
    /// Restores the engine's feedback state cleanly afterward.
    pub fn render_preset_thumbnail(&mut self, preset_index: usize) -> (u32, u32, Vec<u8>) {
        let preset = &BUILTIN_PRESETS[preset_index % BUILTIN_PRESETS.len()];
        let w = 144u32;
        let h = 82u32;
        let tel = synthetic_preview_telemetry();

        match &mut self.backend {
            Backend::Gpu(g) => {
                g.clear_feedback();
                for step in 0..16u32 {
                    let uniforms = GpuUniforms::build(
                        w,
                        h,
                        1.4 + step as f32 * 0.09,
                        0.016,
                        preset.shader_mode,
                        preset.default_params,
                        preset.palette,
                        &tel,
                        step,
                    );
                    let _ = g.render(w, h, &uniforms);
                }
                let final_u = GpuUniforms::build(
                    w,
                    h,
                    2.9,
                    0.016,
                    preset.shader_mode,
                    preset.default_params,
                    preset.palette,
                    &tel,
                    16,
                );
                let rgba = g.render(w, h, &final_u).to_vec();
                g.clear_feedback();
                (w, h, rgba)
            }
            Backend::Cpu(_) => Self::generate_preset_thumbnail(preset_index),
        }
    }

    /// Generates a crisp `144×82` live preview thumbnail using the deterministic CPU backend.
    pub fn generate_preset_thumbnail(preset_index: usize) -> (u32, u32, Vec<u8>) {
        let preset = &BUILTIN_PRESETS[preset_index % BUILTIN_PRESETS.len()];
        let w = 144u32;
        let h = 82u32;
        let mut cpu = CpuVisualizerBackend::new();
        let tel = synthetic_preview_telemetry();

        // Render 4 warm-up frames so ping-pong feedback trails appear in the thumbnail!
        for step in 0..4 {
            cpu.render(
                w,
                h,
                1.8 + step as f32 * 0.14,
                preset.shader_mode,
                preset.default_params,
                preset.palette,
                &tel,
            );
        }
        let rgba = cpu
            .render(
                w,
                h,
                2.5,
                preset.shader_mode,
                preset.default_params,
                preset.palette,
                &tel,
            )
            .to_vec();
        (w, h, rgba)
    }
}

fn synthetic_preview_telemetry() -> AudioTelemetry {
    let mut tel = AudioTelemetry::default();
    for i in 0..64 {
        let f = i as f32 / 64.0;
        let v = (0.35 + 0.55 * (f * 9.0 + 0.6).sin().abs()).clamp(0.1, 0.95);
        tel.bands_64[i] = v;
        if i < 32 {
            tel.bands[i] = v;
        }
        tel.waveform[i] = (f * 18.84).sin() * 0.55;
    }
    tel.bass = 0.72;
    tel.mids = 0.58;
    tel.treble = 0.48;
    tel.beat_energy = 0.65;
    tel.peak_energy = 0.78;
    tel.rms_left = 0.55;
    tel.rms_right = 0.55;
    tel
}

#[cfg(test)]
mod tests {
    use super::*;

    fn energetic_telemetry() -> AudioTelemetry {
        let mut tel = AudioTelemetry::default();
        for i in 0..64 {
            let v = 0.4 + 0.5 * ((i as f32 * 0.25).sin().abs());
            tel.bands_64[i] = v;
            if i < 32 {
                tel.bands[i] = v;
            }
            tel.waveform[i] = (i as f32 * 0.3).sin() * 0.75;
        }
        tel.bass = 0.8;
        tel.mids = 0.6;
        tel.treble = 0.5;
        tel.beat_energy = 0.9;
        tel.peak_energy = 0.85;
        tel.rms_left = 0.6;
        tel.rms_right = 0.6;
        tel
    }

    #[test]
    fn all_ten_presets_render_non_empty_frames_and_thumbnails() {
        let mut engine = VisualizerEngine::new_cpu();
        let tel = energetic_telemetry();

        for (idx, preset) in BUILTIN_PRESETS.iter().enumerate() {
            engine.select_preset(idx);
            let frame = engine.render_frame(96, 54, 0.016, &tel, None);
            assert_eq!(frame.len(), 96 * 54 * 4);
            let non_black_px = frame
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|px| px[0] > 8 || px[1] > 8 || px[2] > 8)
                .count();
            assert!(
                non_black_px > 40,
                "preset {} rendered too few lit pixels ({non_black_px})",
                preset.name
            );

            let (tw, th, thumb) = VisualizerEngine::generate_preset_thumbnail(idx);
            assert_eq!(thumb.len(), (tw * th * 4) as usize);
        }
    }

    #[test]
    fn gpu_backend_initializes_and_renders_if_adapter_available() {
        let mut engine = VisualizerEngine::new();
        let tel = energetic_telemetry();
        let frame_a = engine.render_frame(160, 90, 0.016, &tel, None).to_vec();
        // Change parameters & beat energy -> frame must genuinely react and differ
        engine.params_mut().halo = 1.9;
        engine.params_mut().folds = 9.0;
        let frame_b = engine.render_frame(160, 90, 0.016, &tel, None).to_vec();
        assert_eq!(frame_a.len(), 160 * 90 * 4);
        assert_ne!(
            frame_a, frame_b,
            "live parameter & time evolution must produce distinct rendered frames"
        );
    }
}
