use std::sync::Arc;
use std::time::Instant;

use gt_core::AudioTelemetry;
use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

const FFT_SIZE: usize = 1024;

/// Computes real-time 32- & 64-band logarithmic FFT spectrums, 64- & 256-point oscilloscope
/// waveforms, stereo RMS energy, spectral-flux beat intensity, and live rolling BPM estimate
/// directly from decoded interleaved stereo PCM frames.
pub struct SpectrumAnalyzer {
    fft: Arc<dyn Fft<f32>>,
    window: [f32; FFT_SIZE],
    buffer: Vec<Complex<f32>>,
    ring: [f32; FFT_SIZE],
    ring_pos: usize,
    smoothed_bands_64: [f32; 64],
    prev_bass_energy: f32,
    flux_avg: f32,
    beat_pulse: f32,
    last_beat_at: Option<Instant>,
    onset_intervals: Vec<f32>,
    estimated_bpm: f32,
}

impl Default for SpectrumAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl SpectrumAnalyzer {
    pub fn new() -> Self {
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(FFT_SIZE);

        let mut window = [0.0f32; FFT_SIZE];
        for (i, w) in window.iter_mut().enumerate() {
            // Hann window prevents spectral leakage.
            *w =
                0.5 * (1.0 - (2.0 * std::f32::consts::PI * i as f32 / (FFT_SIZE - 1) as f32).cos());
        }

        Self {
            fft,
            window,
            buffer: vec![Complex::new(0.0, 0.0); FFT_SIZE],
            ring: [0.0; FFT_SIZE],
            ring_pos: 0,
            smoothed_bands_64: [0.0; 64],
            prev_bass_energy: 0.0,
            flux_avg: 0.05,
            beat_pulse: 0.0,
            last_beat_at: None,
            onset_intervals: Vec::with_capacity(16),
            estimated_bpm: 0.0,
        }
    }

    /// Feeds interleaved stereo `[L, R, L, R, ...]` samples and returns updated `AudioTelemetry`.
    pub fn analyze_stereo(&mut self, stereo: &[f32]) -> AudioTelemetry {
        let frames = stereo.len() / 2;
        if frames == 0 {
            return AudioTelemetry::default();
        }

        let mut sum_l = 0.0f32;
        let mut sum_r = 0.0f32;
        let mut peak = 0.0f32;

        for i in 0..frames {
            let l = stereo[i * 2];
            let r = stereo[i * 2 + 1];
            sum_l += l * l;
            sum_r += r * r;
            let mono = (l + r) * 0.5;
            peak = peak.max(mono.abs());
            self.ring[self.ring_pos] = mono;
            self.ring_pos = (self.ring_pos + 1) % FFT_SIZE;
        }

        let rms_left = (sum_l / frames as f32).sqrt().clamp(0.0, 1.0);
        let rms_right = (sum_r / frames as f32).sqrt().clamp(0.0, 1.0);

        // Build windowed complex FFT input ordered chronologically from ring buffer.
        for i in 0..FFT_SIZE {
            let sample = self.ring[(self.ring_pos + i) % FFT_SIZE];
            self.buffer[i] = Complex::new(sample * self.window[i], 0.0);
        }
        self.fft.process(&mut self.buffer);

        // Fold positive frequency bins (1..FFT_SIZE/2) into 64 perceptually spaced log bands.
        let half = FFT_SIZE / 2;
        let mut bands_64 = [0.0f32; 64];
        for (b, slot) in bands_64.iter_mut().enumerate() {
            let f0 = ((half as f32).powf(b as f32 / 64.0)).floor() as usize;
            let f1 = ((half as f32).powf((b + 1) as f32 / 64.0)).ceil() as usize;
            let lo = f0.clamp(1, half - 1);
            let hi = f1.clamp(lo + 1, half);

            let mut max_mag = 0.0f32;
            for bin in &self.buffer[lo..hi] {
                let mag = bin.norm() / (FFT_SIZE as f32 * 0.35);
                if mag > max_mag {
                    max_mag = mag;
                }
            }
            let norm = (max_mag.max(1e-5).log10() * 0.36 + 1.05).clamp(0.0, 1.0);
            self.smoothed_bands_64[b] = if norm > self.smoothed_bands_64[b] {
                self.smoothed_bands_64[b] * 0.32 + norm * 0.68
            } else {
                self.smoothed_bands_64[b] * 0.76 + norm * 0.24
            };
            *slot = self.smoothed_bands_64[b];
        }

        // Pairwise fold into legacy 32-band array for compact visualizers & 3-bar EQ.
        let mut bands = [0.0f32; 32];
        for (i, slot) in bands.iter_mut().enumerate() {
            *slot = (bands_64[i * 2] + bands_64[i * 2 + 1]) * 0.5;
        }

        let bass = bands_64[0..12].iter().sum::<f32>() / 12.0;
        let mids = bands_64[12..36].iter().sum::<f32>() / 24.0;
        let treble = bands_64[36..64].iter().sum::<f32>() / 28.0;

        // Spectral-flux onset & live beat pulse detector.
        let low_flux = (bass - self.prev_bass_energy).max(0.0);
        self.prev_bass_energy = bass;
        self.flux_avg = self.flux_avg * 0.94 + low_flux * 0.06;

        let threshold = (self.flux_avg * 1.85).max(0.045);
        let now = Instant::now();
        if low_flux > threshold && bass > 0.24 {
            let can_trigger = self
                .last_beat_at
                .is_none_or(|prev| now.duration_since(prev).as_secs_f32() >= 0.24);
            if can_trigger {
                self.beat_pulse = (0.65 + low_flux * 2.4).clamp(0.65, 1.0);
                if let Some(prev) = self.last_beat_at {
                    let dt = now.duration_since(prev).as_secs_f32();
                    if (0.28..=1.25).contains(&dt) {
                        if self.onset_intervals.len() >= 12 {
                            self.onset_intervals.remove(0);
                        }
                        self.onset_intervals.push(dt);
                        if self.onset_intervals.len() >= 3 {
                            let mut sorted = self.onset_intervals.clone();
                            sorted.sort_by(|a, b| a.total_cmp(b));
                            let median_dt = sorted[sorted.len() / 2];
                            let mut bpm = 60.0 / median_dt;
                            while bpm < 72.0 {
                                bpm *= 2.0;
                            }
                            while bpm > 180.0 {
                                bpm *= 0.5;
                            }
                            self.estimated_bpm = if self.estimated_bpm < 1.0 {
                                bpm
                            } else {
                                self.estimated_bpm * 0.8 + bpm * 0.2
                            };
                        }
                    }
                }
                self.last_beat_at = Some(now);
            }
        } else {
            self.beat_pulse *= 0.80;
            if self.beat_pulse < 0.01 {
                self.beat_pulse = 0.0;
            }
        }

        // Downsample latest 64 & 256 waveform points.
        let mut waveform = [0.0f32; 64];
        let step_64 = FFT_SIZE / 64;
        for (idx, w) in waveform.iter_mut().enumerate() {
            *w = self.ring[(self.ring_pos + idx * step_64) % FFT_SIZE].clamp(-1.0, 1.0);
        }

        let mut waveform_256 = [0.0f32; 256];
        let step_256 = FFT_SIZE / 256;
        for (idx, w) in waveform_256.iter_mut().enumerate() {
            *w = self.ring[(self.ring_pos + idx * step_256) % FFT_SIZE].clamp(-1.0, 1.0);
        }

        AudioTelemetry {
            bands,
            bands_64,
            waveform,
            waveform_256,
            rms_left,
            rms_right,
            peak_energy: peak.clamp(0.0, 1.0),
            bass,
            mids,
            treble,
            beat_energy: self.beat_pulse,
            estimated_bpm: self.estimated_bpm,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_analyzer_detects_sine_tone_energy() {
        let mut analyzer = SpectrumAnalyzer::new();
        let mut pcm = Vec::with_capacity(2048 * 2);
        for i in 0..2048 {
            let s = (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / 48_000.0).sin() * 0.8;
            pcm.push(s);
            pcm.push(s);
        }
        let tel = analyzer.analyze_stereo(&pcm);
        assert!(tel.rms_left > 0.4);
        assert!(tel.bands.iter().copied().fold(0.0f32, f32::max) > 0.5);
        assert!(tel.bands_64.iter().copied().fold(0.0f32, f32::max) > 0.5);
        assert!(tel.mids > 0.05);
    }
}
