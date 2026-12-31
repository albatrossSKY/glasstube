use std::f32::consts::TAU;

use gt_core::{AudioTelemetry, VisualizerParams};

/// Pure-Rust deterministic CPU ping-pong fallback renderer implementing all 10 generative presets
/// for headless CI tests or environments without a hardware GPU adapter.
pub struct CpuVisualizerBackend {
    width: u32,
    height: u32,
    accum_rgb: Vec<[f32; 3]>,
    frame_rgba: Vec<u8>,
}

impl Default for CpuVisualizerBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl CpuVisualizerBackend {
    pub fn new() -> Self {
        Self {
            width: 0,
            height: 0,
            accum_rgb: Vec::new(),
            frame_rgba: Vec::new(),
        }
    }

    pub fn clear_feedback(&mut self) {
        self.accum_rgb.fill([0.0; 3]);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        width: u32,
        height: u32,
        time: f32,
        shader_mode: u32,
        params: VisualizerParams,
        palette: [[f32; 3]; 3],
        telemetry: &AudioTelemetry,
    ) -> &[u8] {
        let w = width.max(16);
        let h = height.max(16);
        let count = (w * h) as usize;
        if self.width != w || self.height != h {
            self.width = w;
            self.height = h;
            self.accum_rgb = vec![[0.0; 3]; count];
            self.frame_rgba = vec![0u8; count * 4];
        }

        let t = time * params.speed;
        let aspect = w as f32 / h as f32;
        let decay = (params.feedback_decay * 0.85).clamp(0.0, 0.92);
        let beat = telemetry.beat_energy * params.beat_reactivity;
        let bass = telemetry.bass;
        let disp = params.waveform_displacement;
        let folds = params.folds.max(2.0);
        let lw = params.line_width.max(0.25);
        let halo = params.halo;

        for y in 0..h {
            let v = (y as f32 + 0.5) / h as f32;
            let py = 1.0 - v * 2.0;
            for x in 0..w {
                let u = (x as f32 + 0.5) / w as f32;
                let px = (u * 2.0 - 1.0) * aspect;
                let idx = (y * w + x) as usize;

                let rad = (px * px + py * py).sqrt();
                let ang = py.atan2(px);
                let norm_a = (ang / TAU + 0.5).fract();
                let b_idx = ((norm_a * 63.0) as usize).min(63);
                let band = telemetry.bands_64[b_idx];
                let w_idx = (((u + t * 0.08).fract() * 63.0) as usize).min(63);
                let wv = telemetry.waveform[w_idx] * disp;

                let fresh = match shader_mode {
                    0 => {
                        // Smashing Acid Fractals
                        let cell = ((px * folds + t).sin() * (py * folds - t * 0.8).cos()).abs();
                        let ridge = (-cell * (6.0 / lw)).exp() * (0.4 + band + beat * 0.6) * halo;
                        let c = sample_palette(palette, rad * 0.6 + cell + t * 0.12);
                        [c[0] * ridge, c[1] * ridge, c[2] * ridge]
                    }
                    1 => {
                        // Feedback Dream
                        let core = 0.24 + 0.12 * params.vortex_taper;
                        let target = core
                            + 0.32 * params.spread
                            + (ang * folds + rad * 4.0 - t).sin() * (0.14 + 0.14 * band * disp)
                            + wv * 0.12;
                        let glow = (-(rad - target).abs() * (22.0 / lw)).exp()
                            * (0.5 + band + beat * 0.5)
                            * halo;
                        let mask = ((rad - core * 0.8) / 0.16).clamp(0.0, 1.0);
                        let c = sample_palette(palette, norm_a + t * 0.08);
                        [c[0] * glow * mask, c[1] * glow * mask, c[2] * glow * mask]
                    }
                    2 => {
                        // Vector Echoes
                        let depth_ring =
                            ((rad * 6.0 * params.spread - t * 2.0).fract() - 0.5).abs();
                        let line = (-(depth_ring - wv.abs() * 0.12).abs() * (24.0 / lw)).exp()
                            * (0.45 + band + beat * 0.4)
                            * halo;
                        let c = sample_palette(palette, u + rad * 0.5 + t * 0.1);
                        [c[0] * line, c[1] * line, c[2] * line]
                    }
                    3 => {
                        // Circular Album Halo
                        let r0 = 0.34 * params.spread + bass * 0.10 + band * 0.32 * disp;
                        let ring = (-(rad - r0).abs() * (28.0 / lw)).exp() * (0.6 + beat) * halo;
                        let c = sample_palette(palette, norm_a + t * 0.1);
                        [c[0] * ring, c[1] * ring, c[2] * ring]
                    }
                    4 => {
                        // Aurora Ribbons
                        let y_c = (px * 2.4 + t).sin() * (0.24 + band * 0.25 * disp) + wv * 0.15;
                        let g = (-(py - y_c).abs() * (12.0 / lw)).exp() * (0.5 + band) * halo;
                        let c = sample_palette(palette, u * 0.8 + t * 0.06);
                        [c[0] * g, c[1] * g, c[2] * g]
                    }
                    5 => {
                        // Spiral Bloom
                        let petal = 0.35 + 0.25 * (ang * folds + rad * 5.0 - t * 1.4).sin() * disp;
                        let g = (-(rad - petal).abs() * (24.0 / lw)).exp()
                            * (0.55 + band + beat)
                            * halo;
                        let c = sample_palette(palette, norm_a + rad * 0.4);
                        [c[0] * g, c[1] * g, c[2] * g]
                    }
                    6 => {
                        // Spectrum Starburst
                        let rays = (ang * folds * 3.0 + t * 0.5).cos().max(0.0).powi(4);
                        let g = rays * (-rad * 1.3).exp() * (0.5 + band + beat) * halo;
                        let c = sample_palette(palette, norm_a + t * 0.12);
                        [c[0] * g, c[1] * g, c[2] * g]
                    }
                    7 => {
                        // Prism Cathedral
                        let sec = TAU / folds;
                        let fa = ((ang / sec + 0.5).fract() - 0.5).abs() * sec;
                        let qx = fa.cos() * rad;
                        let qy = fa.sin() * rad;
                        let d = ((qx * 5.0 + t).sin().abs()).min((qy * 5.0 - t).cos().abs());
                        let g = (-d * (14.0 / lw)).exp() * (0.5 + band + beat * 0.5) * halo;
                        let c = sample_palette(palette, rad + t * 0.08);
                        [c[0] * g, c[1] * g, c[2] * g]
                    }
                    8 => {
                        // Liquid Drift
                        let wave = ((px * 2.5 + (py * 2.0 + t).sin()).sin() * 0.5 + 0.5)
                            * (0.45 + bass * 0.6 + band * 0.4);
                        let c = sample_palette(palette, wave + t * 0.05);
                        [c[0] * wave * halo, c[1] * wave * halo, c[2] * wave * halo]
                    }
                    _ => {
                        // Matrix LED
                        let col_idx = ((u * 32.0) as usize).min(31);
                        let level =
                            (telemetry.bands[col_idx] * (0.85 + 0.3 * disp)).clamp(0.05, 1.0);
                        let lit = if (1.0 - v) <= level { 1.0 } else { 0.05 };
                        let c = sample_palette(palette, (1.0 - v) * 0.8 + u * 0.2);
                        [c[0] * lit * halo, c[1] * lit * halo, c[2] * lit * halo]
                    }
                };

                let prev = self.accum_rgb[idx];
                let r = prev[0] * decay + fresh[0] * (1.0 - decay * 0.45);
                let g = prev[1] * decay + fresh[1] * (1.0 - decay * 0.45);
                let b = prev[2] * decay + fresh[2] * (1.0 - decay * 0.45);
                self.accum_rgb[idx] = [r.min(2.5), g.min(2.5), b.min(2.5)];

                let rm = (r / (1.0 + r * 0.55)).clamp(0.0, 1.0);
                let gm = (g / (1.0 + g * 0.55)).clamp(0.0, 1.0);
                let bm = (b / (1.0 + b * 0.55)).clamp(0.0, 1.0);

                let p4 = idx * 4;
                self.frame_rgba[p4] = (rm * 255.0) as u8;
                self.frame_rgba[p4 + 1] = (gm * 255.0) as u8;
                self.frame_rgba[p4 + 2] = (bm * 255.0) as u8;
                self.frame_rgba[p4 + 3] = 255;
            }
        }

        &self.frame_rgba
    }
}

fn sample_palette(palette: [[f32; 3]; 3], t: f32) -> [f32; 3] {
    let k = t.rem_euclid(1.0);
    let (a, b, f) = if k < 0.3333 {
        (palette[0], palette[1], k * 3.0)
    } else if k < 0.6666 {
        (palette[1], palette[2], (k - 0.3333) * 3.0)
    } else {
        (palette[2], palette[0], (k - 0.6666) * 3.0)
    };
    [
        a[0] + (b[0] - a[0]) * f,
        a[1] + (b[1] - a[1]) * f,
        a[2] + (b[2] - a[2]) * f,
    ]
}
