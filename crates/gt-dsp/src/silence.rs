/// Real-time podcast & spoken-word silence skipper for interleaved stereo PCM.
///
/// Evaluates audio in 20 ms windows. Natural brief pauses (`<= 140 ms`) pass through untouched
/// so speech cadence stays natural; prolonged dead air below `threshold_db` is smoothly
/// compressed/skipped with clickless edge fades.
pub struct SilenceSkipper {
    sample_rate: u32,
    enabled: bool,
    threshold_lin: f32,
    window_frames: usize,
    pending: Vec<f32>,
    consecutive_silent_windows: usize,
    skip_counter: usize,
}

impl SilenceSkipper {
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(8_000);
        Self {
            sample_rate: sr,
            enabled: false,
            threshold_lin: db_to_lin(-38.0),
            window_frames: ((sr as usize * 20) / 1000).max(128),
            pending: Vec::with_capacity(4096),
            consecutive_silent_windows: 0,
            skip_counter: 0,
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        let sr = sample_rate.max(8_000);
        if sr != self.sample_rate {
            self.sample_rate = sr;
            self.window_frames = ((sr as usize * 20) / 1000).max(128);
            self.reset();
        }
    }

    pub fn configure(&mut self, enabled: bool, threshold_db: f32) {
        self.enabled = enabled;
        self.threshold_lin = db_to_lin(threshold_db.clamp(-60.0, -20.0));
        if !enabled {
            self.consecutive_silent_windows = 0;
            self.skip_counter = 0;
        }
    }

    pub fn reset(&mut self) {
        self.pending.clear();
        self.consecutive_silent_windows = 0;
        self.skip_counter = 0;
    }

    /// Processes interleaved stereo samples, appending non-skipped output into `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if input.is_empty() {
            return;
        }
        if !self.enabled {
            if !self.pending.is_empty() {
                out.extend_from_slice(&self.pending);
                self.pending.clear();
            }
            out.extend_from_slice(input);
            return;
        }

        self.pending.extend_from_slice(input);
        let win_samples = self.window_frames * 2;
        // Keep the first 7 windows (140 ms) of any pause for natural phrasing; thereafter keep 1 in 6.
        const GRACE_WINDOWS: usize = 7;
        const COMPRESS_FACTOR: usize = 6;

        let mut cursor = 0usize;
        while cursor + win_samples <= self.pending.len() {
            let chunk = &self.pending[cursor..cursor + win_samples];
            let rms = chunk_rms(chunk);
            if rms < self.threshold_lin {
                self.consecutive_silent_windows += 1;
                if self.consecutive_silent_windows <= GRACE_WINDOWS {
                    out.extend_from_slice(chunk);
                } else {
                    self.skip_counter += 1;
                    if self.skip_counter.is_multiple_of(COMPRESS_FACTOR) {
                        // Emit one softly attenuated ambient breath window so transitions stay seamless.
                        let n = chunk.len() / 2;
                        for f in 0..n {
                            let env = if f < 32 {
                                f as f32 / 32.0
                            } else if f + 32 >= n {
                                (n - f) as f32 / 32.0
                            } else {
                                1.0
                            };
                            out.push(chunk[f * 2] * env);
                            out.push(chunk[f * 2 + 1] * env);
                        }
                    }
                }
            } else {
                // Returning from a skipped pause: apply a quick 4 ms fade-in to prevent clicks.
                let was_skipping = self.consecutive_silent_windows > GRACE_WINDOWS;
                self.consecutive_silent_windows = 0;
                self.skip_counter = 0;
                if was_skipping {
                    let fade_frames = (self.sample_rate as usize / 250).min(self.window_frames);
                    for f in 0..self.window_frames {
                        let g = if f < fade_frames {
                            f as f32 / fade_frames as f32
                        } else {
                            1.0
                        };
                        out.push(chunk[f * 2] * g);
                        out.push(chunk[f * 2 + 1] * g);
                    }
                } else {
                    out.extend_from_slice(chunk);
                }
            }
            cursor += win_samples;
        }
        if cursor > 0 {
            self.pending.drain(0..cursor);
        }
    }
}

fn db_to_lin(db: f32) -> f32 {
    10.0_f32.powf(db / 20.0)
}

fn chunk_rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f32 = samples.iter().map(|s| s * s).sum();
    (sum_sq / samples.len() as f32).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_skipper_compresses_long_silence_but_preserves_speech() {
        let sr = 48_000u32;
        let mut skipper = SilenceSkipper::new(sr);
        skipper.configure(true, -35.0);

        // 0.5s speech tone + 2.0s pure silence + 0.5s speech tone = 3.0s total (144,000 frames)
        let mut pcm = Vec::with_capacity(sr as usize * 3 * 2);
        for i in 0..(sr as usize / 2) {
            let s = (i as f32 * 0.05).sin() * 0.4;
            pcm.push(s);
            pcm.push(s);
        }
        pcm.resize(pcm.len() + sr as usize * 2 * 2, 0.0);
        for i in 0..(sr as usize / 2) {
            let s = (i as f32 * 0.07).sin() * 0.4;
            pcm.push(s);
            pcm.push(s);
        }

        let mut out = Vec::new();
        skipper.process(&pcm, &mut out);
        let out_frames = out.len() / 2;
        // 1.0s of speech + ~0.45s compressed silence -> well under 2.0s (96,000 frames), above 1.0s!
        assert!(
            out_frames > 48_000 && out_frames < 86_000,
            "expected silence compressed cleanly, got {out_frames} frames"
        );
    }
}
