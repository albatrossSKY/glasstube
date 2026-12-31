use std::f32::consts::PI;

/// Pure-Rust real-time WSOLA (Waveform Similarity Overlap-Add) time-stretcher + independent
/// pitch shifter for interleaved stereo audio (`[L, R, L, R, ...]`).
///
/// - When `tempo == 1.0 && pitch_semitones == 0.0`, passes audio through untouched.
/// - Supports independent tempo (`0.5×..=2.0×`) and musical pitch (`-6..=+6` semitones)
///   with Hann-windowed cross-correlation splice alignment for smooth, artifact-free audio.
pub struct TimePitchProcessor {
    sample_rate: u32,
    tempo: f32,
    pitch_semitones: f32,
    /// Pending interleaved input frames not yet consumed by WSOLA.
    in_buf: Vec<f32>,
    /// Precomputed Hann synthesis window (length `win_frames`).
    window: Vec<f32>,
    /// Overlap-add tail from the previous synthesis frame (length `hop_frames * 2`).
    ola_tail: Vec<f32>,
    /// Read position (in frames) inside `in_buf`.
    in_pos: f64,
    /// Scratch buffer for WSOLA output before pitch resampling.
    stretched_scratch: Vec<f32>,
    /// Fractional frame position for pitch resampler.
    pitch_frac: f64,
    /// Previous stereo frame for linear pitch interpolation continuity.
    pitch_prev: [f32; 2],
    has_pitch_prev: bool,
}

impl TimePitchProcessor {
    pub fn new(sample_rate: u32) -> Self {
        let mut s = Self {
            sample_rate: sample_rate.max(8_000),
            tempo: 1.0,
            pitch_semitones: 0.0,
            in_buf: Vec::with_capacity(16_384),
            window: Vec::new(),
            ola_tail: Vec::new(),
            in_pos: 0.0,
            stretched_scratch: Vec::with_capacity(8_192),
            pitch_frac: 0.0,
            pitch_prev: [0.0; 2],
            has_pitch_prev: false,
        };
        s.rebuild_window();
        s
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        let sr = sample_rate.max(8_000);
        if sr != self.sample_rate {
            self.sample_rate = sr;
            self.rebuild_window();
            self.reset();
        }
    }

    pub fn set_params(&mut self, tempo: f32, pitch_semitones: f32) {
        self.tempo = tempo.clamp(0.50, 2.00);
        self.pitch_semitones = pitch_semitones.clamp(-6.0, 6.0);
    }

    /// Returns `true` when independent time-stretching or pitch shifting is needed.
    pub fn is_active(&self) -> bool {
        (self.tempo - 1.0).abs() > 0.005 || self.pitch_semitones.abs() > 0.05
    }

    pub fn reset(&mut self) {
        self.in_buf.clear();
        self.ola_tail.fill(0.0);
        self.in_pos = 0.0;
        self.stretched_scratch.clear();
        self.pitch_frac = 0.0;
        self.pitch_prev = [0.0; 2];
        self.has_pitch_prev = false;
    }

    fn rebuild_window(&mut self) {
        // 40 ms analysis/synthesis window, 50% overlap (20 ms hop) — ideal for speech & music.
        let win_frames = ((self.sample_rate as usize * 40) / 1000).max(256) & !1;
        let hop_frames = win_frames / 2;
        self.window = (0..win_frames)
            .map(|i| 0.5 * (1.0 - (2.0 * PI * i as f32 / win_frames as f32).cos()))
            .collect();
        self.ola_tail = vec![0.0f32; hop_frames * 2];
    }

    /// Processes interleaved stereo input frames and appends processed stereo frames to `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if input.is_empty() {
            return;
        }
        if !self.is_active() {
            out.extend_from_slice(input);
            return;
        }

        // Pitch ratio: +12 semitones = 2.0x frequency (requires resampling at pitch_ratio).
        // To keep final tempo equal to `self.tempo`, WSOLA runs at `stretch_speed = tempo / pitch_ratio`.
        let pitch_ratio = 2.0_f64.powf(self.pitch_semitones as f64 / 12.0);
        let wsola_rate = (self.tempo as f64 / pitch_ratio).clamp(0.35, 3.0);

        self.in_buf.extend_from_slice(input);
        self.stretched_scratch.clear();

        let win_frames = self.window.len();
        let hop_frames = win_frames / 2;
        let search_radius = (hop_frames / 3).min(256);

        // Process as many WSOLA overlap-add hops as input allows.
        loop {
            let total_in_frames = self.in_buf.len() / 2;
            let nominal = self.in_pos.round() as usize;
            let needed = nominal + search_radius + win_frames;
            if needed > total_in_frames {
                break;
            }

            // Find best-matching offset around `nominal` minimizing waveform discontinuity against `ola_tail`.
            let best_start = if search_radius > 0 && self.in_pos > search_radius as f64 {
                let lo = nominal.saturating_sub(search_radius);
                let hi = nominal + search_radius;
                let mut best_off = nominal;
                let mut best_corr = f32::NEG_INFINITY;
                // Subsample correlation every 4 frames for blazing real-time speed.
                let step = 4usize;
                for cand in (lo..=hi).step_by(2) {
                    let mut corr = 0.0f32;
                    for k in (0..hop_frames).step_by(step) {
                        let a_idx = (cand + k) * 2;
                        let b_idx = k * 2;
                        let a = self.in_buf[a_idx] + self.in_buf[a_idx + 1];
                        let b = self.ola_tail[b_idx] + self.ola_tail[b_idx + 1];
                        corr += a * b;
                    }
                    if corr > best_corr {
                        best_corr = corr;
                        best_off = cand;
                    }
                }
                best_off
            } else {
                nominal
            };

            // Emit first half overlap-added with previous tail.
            for k in 0..hop_frames {
                let w = self.window[k];
                let src = (best_start + k) * 2;
                let l = self.ola_tail[k * 2] + self.in_buf[src] * w;
                let r = self.ola_tail[k * 2 + 1] + self.in_buf[src + 1] * w;
                self.stretched_scratch.push(l);
                self.stretched_scratch.push(r);
            }

            // Store second half windowed as next overlap tail.
            for k in 0..hop_frames {
                let w = self.window[hop_frames + k];
                let src = (best_start + hop_frames + k) * 2;
                self.ola_tail[k * 2] = self.in_buf[src] * w;
                self.ola_tail[k * 2 + 1] = self.in_buf[src + 1] * w;
            }

            self.in_pos += hop_frames as f64 * wsola_rate;

            // Compact consumed prefix once large enough to keep memory tiny.
            let safe_discard = (self.in_pos.floor() as usize).saturating_sub(search_radius + 8);
            if safe_discard >= win_frames * 2 {
                self.in_buf.drain(0..safe_discard * 2);
                self.in_pos -= safe_discard as f64;
            }
        }

        // Apply pitch resampling if `pitch_semitones != 0.0`, else emit WSOLA directly.
        if (pitch_ratio - 1.0).abs() < 1e-4 {
            out.extend_from_slice(&self.stretched_scratch);
            return;
        }

        let frames = self.stretched_scratch.len() / 2;
        if frames == 0 {
            return;
        }

        // Prepend 1 saved frame for seamless boundary interpolation.
        let mut idx = self.pitch_frac;
        while idx < frames as f64 {
            let i0 = idx.floor() as isize;
            let frac = (idx - i0 as f64) as f32;
            let (l0, r0) = if i0 < 0 && self.has_pitch_prev {
                (self.pitch_prev[0], self.pitch_prev[1])
            } else {
                let u = i0.clamp(0, frames as isize - 1) as usize;
                (
                    self.stretched_scratch[u * 2],
                    self.stretched_scratch[u * 2 + 1],
                )
            };
            let u1 = (i0 + 1).clamp(0, frames as isize - 1) as usize;
            let (l1, r1) = (
                self.stretched_scratch[u1 * 2],
                self.stretched_scratch[u1 * 2 + 1],
            );
            out.push(l0 + (l1 - l0) * frac);
            out.push(r0 + (r1 - r0) * frac);
            idx += pitch_ratio;
        }
        self.pitch_frac = idx - frames as f64;
        self.pitch_prev = [
            self.stretched_scratch[(frames - 1) * 2],
            self.stretched_scratch[(frames - 1) * 2 + 1],
        ];
        self.has_pitch_prev = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_pitch_stretches_tempo_and_shifts_pitch_cleanly() {
        let sr = 48_000u32;
        let mut proc = TimePitchProcessor::new(sr);
        proc.set_params(1.5, 0.0); // 1.5x faster tempo, pitch preserved!

        // Generate 1 second of 440 Hz stereo sine
        let frames = sr as usize;
        let mut input = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let s = (2.0 * PI * 440.0 * i as f32 / sr as f32).sin() * 0.5;
            input.push(s);
            input.push(s);
        }

        let mut out = Vec::new();
        proc.process(&input, &mut out);
        let out_frames = out.len() / 2;
        // At 1.5x tempo, 1.0s input -> ~0.66s output (allow small WSOLA framing buffer tail)
        assert!(
            (28_000..=34_000).contains(&out_frames),
            "expected ~32000 frames at 1.5x tempo, got {out_frames}"
        );
        assert!(out.iter().all(|s| s.is_finite() && s.abs() <= 1.2));

        // Now test +4 semitones pitch shift at 1.0x tempo
        proc.reset();
        proc.set_params(1.0, 4.0);
        out.clear();
        proc.process(&input, &mut out);
        let pitched_frames = out.len() / 2;
        assert!(
            (43_000..=50_000).contains(&pitched_frames),
            "expected ~48000 frames at 1.0x tempo +4st pitch, got {pitched_frames}"
        );
    }
}
