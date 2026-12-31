/// Pure-Rust 4-point Hermite cubic resampler for interleaved stereo (`L, R`) `f32` audio.
///
/// Converts arbitrary source sample rates (e.g. 44.1 kHz AAC or 96 kHz FLAC) to the hardware
/// output rate (e.g. 48 kHz) with zero per-frame heap allocations.
#[derive(Debug, Clone)]
pub struct StereoCubicResampler {
    in_rate: u32,
    out_rate: u32,
    step: f64,
    phase: f64,
    history: [[f32; 2]; 4],
}

impl StereoCubicResampler {
    pub fn new(in_rate: u32, out_rate: u32) -> Self {
        let in_r = in_rate.max(1);
        let out_r = out_rate.max(1);
        Self {
            in_rate: in_r,
            out_rate: out_r,
            step: in_r as f64 / out_r as f64,
            phase: 0.0,
            history: [[0.0; 2]; 4],
        }
    }

    pub fn is_passthrough(&self) -> bool {
        (self.step - 1.0).abs() < 1e-6
    }

    /// Adjusts playback speed multiplier live (`0.50` slowed .. `2.00` sped up / nightcore)
    /// without resetting buffer history so transitions are completely click-free.
    pub fn set_speed(&mut self, speed: f32) {
        let clamped = speed.clamp(0.50, 2.00) as f64;
        self.step = (self.in_rate as f64 * clamped) / self.out_rate as f64;
    }

    pub fn reset(&mut self) {
        self.phase = 0.0;
        self.history = [[0.0; 2]; 4];
    }

    /// Resamples interleaved stereo `input` (`[L0, R0, L1, R1, ...]`) and appends stereo output into `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if self.is_passthrough() {
            out.extend_from_slice(input);
            return;
        }

        let frames = input.len() / 2;
        if frames == 0 {
            return;
        }

        let mut i = 0usize;
        while i < frames {
            while self.phase < 1.0 {
                let t = self.phase as f32;
                let l = hermite(
                    self.history[0][0],
                    self.history[1][0],
                    self.history[2][0],
                    self.history[3][0],
                    t,
                );
                let r = hermite(
                    self.history[0][1],
                    self.history[1][1],
                    self.history[2][1],
                    self.history[3][1],
                    t,
                );
                out.push(l);
                out.push(r);
                self.phase += self.step;
            }

            // Advance input history window by integer part of phase.
            while self.phase >= 1.0 && i < frames {
                self.history[0] = self.history[1];
                self.history[1] = self.history[2];
                self.history[2] = self.history[3];
                self.history[3] = [input[i * 2], input[i * 2 + 1]];
                self.phase -= 1.0;
                i += 1;
            }
        }
    }
}

#[inline]
fn hermite(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32 {
    let c0 = y1;
    let c1 = 0.5 * (y2 - y0);
    let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
    let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
    ((c3 * t + c2) * t + c1) * t + c0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resamples_44100_to_48000_with_expected_frame_count() {
        let mut resampler = StereoCubicResampler::new(44_100, 48_000);
        let in_frames = 4410; // 100 ms at 44.1 kHz
        let mut input = Vec::with_capacity(in_frames * 2);
        for i in 0..in_frames {
            let s = (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 44_100.0).sin();
            input.push(s);
            input.push(s);
        }

        let mut output = Vec::new();
        resampler.process(&input, &mut output);
        let out_frames = output.len() / 2;
        // 100 ms at 48 kHz = 4800 frames (±4 frames boundary tolerance).
        assert!((out_frames as i64 - 4800).abs() <= 4);
    }
}
