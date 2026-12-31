use std::sync::Arc;

use gt_core::AudioTelemetry;
use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

const FFT_SIZE: usize = 512;

/// Computes real-time 32-band logarithmic FFT spectrum bars, 64-point oscilloscope waveform,
/// and stereo RMS energy directly from decoded interleaved stereo PCM frames.
pub struct SpectrumAnalyzer {
    fft: Arc<dyn Fft<f32>>,
    window: [f32; FFT_SIZE],
    buffer: Vec<Complex<f32>>,
    ring: [f32; FFT_SIZE],
    ring_pos: usize,
    smoothed_bands: [f32; 32],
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
            smoothed_bands: [0.0; 32],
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

        // Fold positive frequency bins (1..FFT_SIZE/2) into 32 perceptually spaced log bands.
        let half = FFT_SIZE / 2;
        let mut bands = [0.0f32; 32];
        for (b, slot) in bands.iter_mut().enumerate() {
            let f0 = ((half as f32).powf(b as f32 / 32.0)).floor() as usize;
            let f1 = ((half as f32).powf((b + 1) as f32 / 32.0)).ceil() as usize;
            let lo = f0.clamp(1, half - 1);
            let hi = f1.clamp(lo + 1, half);

            let mut max_mag = 0.0f32;
            for k in lo..hi {
                let mag = self.buffer[k].norm() / (FFT_SIZE as f32 * 0.35);
                if mag > max_mag {
                    max_mag = mag;
                }
            }
            // Convert magnitude to perceptual dB-like 0..1 curve with smooth decay.
            let norm = (max_mag.max(1e-5).log10() * 0.36 + 1.05).clamp(0.0, 1.0);
            self.smoothed_bands[b] = if norm > self.smoothed_bands[b] {
                self.smoothed_bands[b] * 0.35 + norm * 0.65
            } else {
                self.smoothed_bands[b] * 0.78 + norm * 0.22
            };
            *slot = self.smoothed_bands[b];
        }

        // Downsample latest 64 waveform points.
        let mut waveform = [0.0f32; 64];
        let step = FFT_SIZE / 64;
        for (idx, w) in waveform.iter_mut().enumerate() {
            *w = self.ring[(self.ring_pos + idx * step) % FFT_SIZE].clamp(-1.0, 1.0);
        }

        AudioTelemetry {
            bands,
            waveform,
            rms_left,
            rms_right,
            peak_energy: peak.clamp(0.0, 1.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_analyzer_detects_sine_tone_energy() {
        let mut analyzer = SpectrumAnalyzer::new();
        let mut pcm = Vec::with_capacity(1024 * 2);
        for i in 0..1024 {
            let s = (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / 48_000.0).sin() * 0.8;
            pcm.push(s);
            pcm.push(s);
        }
        let tel = analyzer.analyze_stereo(&pcm);
        assert!(tel.rms_left > 0.4);
        assert!(tel.bands.iter().copied().fold(0.0f32, f32::max) > 0.5);
    }
}
