use gt_core::{FilterKind, GRAPHIC_10_FREQS_HZ, SoundLabState};

use crate::biquad::StereoBiquad;
use crate::reverb::StereoReverb;

/// Full real-time stereo DSP pipeline:
/// Vocal Remover (bass-preserving) → Bass Boost → 10-band Graphic / 24-band Parametric EQ →
/// Headphone Crossfeed → Stereo Freeverb → Soft Limiter.
///
/// Automatically bypassed bit-for-bit when `bypass` (Bit-Perfect mode) is active.
pub struct DspChain {
    sample_rate: u32,
    state: SoundLabState,
    eq_filters: Vec<StereoBiquad>,
    eq_preamp_gain: f32,
    bass_shelf: StereoBiquad,
    vocal_sub_lp: StereoBiquad,
    crossfeed_lp: StereoBiquad,
    reverb: StereoReverb,
    track_gain: f32,
    bypass: bool,
}

impl DspChain {
    pub fn new(sample_rate: u32, state: SoundLabState) -> Self {
        let mut chain = Self {
            sample_rate: sample_rate.max(8_000),
            state: SoundLabState::default(),
            eq_filters: Vec::new(),
            eq_preamp_gain: 1.0,
            bass_shelf: StereoBiquad::bypass(),
            vocal_sub_lp: StereoBiquad::design(
                FilterKind::LowPass,
                sample_rate as f64,
                140.0,
                0.0,
                0.707,
            ),
            crossfeed_lp: StereoBiquad::design(
                FilterKind::LowPass,
                sample_rate as f64,
                700.0,
                0.0,
                0.707,
            ),
            reverb: StereoReverb::new(sample_rate),
            track_gain: 1.0,
            bypass: false,
        };
        chain.update_state(state);
        chain
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        let sr = sample_rate.max(8_000);
        if sr == self.sample_rate {
            return;
        }
        self.sample_rate = sr;
        self.vocal_sub_lp = StereoBiquad::design(FilterKind::LowPass, sr as f64, 140.0, 0.0, 0.707);
        self.crossfeed_lp = StereoBiquad::design(FilterKind::LowPass, sr as f64, 700.0, 0.0, 0.707);
        self.reverb = StereoReverb::new(sr);
        let st = self.state.clone();
        self.update_state(st);
    }

    pub fn set_bypass(&mut self, bypass: bool) {
        self.bypass = bypass;
    }

    /// Returns `true` when the DSP chain is guaranteed to pass samples through bit-for-bit unchanged.
    pub fn is_bypassed(&self) -> bool {
        self.bypass || self.state.bit_perfect
    }

    pub fn set_track_volume_db(&mut self, db: f32) {
        self.track_gain = 10.0_f32.powf(db.clamp(-18.0, 12.0) / 20.0);
    }

    pub fn reset_buffers(&mut self) {
        for f in &mut self.eq_filters {
            f.reset();
        }
        self.bass_shelf.reset();
        self.vocal_sub_lp.reset();
        self.crossfeed_lp.reset();
        self.reverb.reset();
    }

    pub fn update_state(&mut self, mut state: SoundLabState) {
        state.sanitize();
        let sr = self.sample_rate as f64;

        if state.eq_enabled {
            self.eq_preamp_gain = 10.0_f32.powf(state.eq_preamp_db / 20.0);
            if state.use_parametric {
                let active_bands: Vec<_> = state
                    .parametric_bands
                    .iter()
                    .filter(|b| b.enabled)
                    .collect();
                if self.state.eq_enabled
                    && self.state.use_parametric
                    && self.eq_filters.len() == active_bands.len()
                {
                    for (filt, band) in self.eq_filters.iter_mut().zip(active_bands.iter()) {
                        filt.update_coefficients(
                            band.kind,
                            sr,
                            band.freq_hz as f64,
                            band.gain_db as f64,
                            band.q as f64,
                        );
                    }
                } else {
                    self.eq_filters.clear();
                    for band in active_bands {
                        self.eq_filters.push(StereoBiquad::design(
                            band.kind,
                            sr,
                            band.freq_hz as f64,
                            band.gain_db as f64,
                            band.q as f64,
                        ));
                    }
                }
            } else {
                // Keep all 10 Graphic EQ filter slots persistent so live slider drags update
                // coefficients smoothly without resetting delay lines.
                if !self.state.eq_enabled
                    || self.state.use_parametric
                    || self.eq_filters.len() != GRAPHIC_10_FREQS_HZ.len()
                {
                    self.eq_filters = vec![StereoBiquad::bypass(); GRAPHIC_10_FREQS_HZ.len()];
                }
                for ((filt, &freq), &gain) in self
                    .eq_filters
                    .iter_mut()
                    .zip(GRAPHIC_10_FREQS_HZ.iter())
                    .zip(state.graphic_10_gains.iter())
                {
                    if gain.abs() >= 0.05 {
                        filt.update_coefficients(
                            FilterKind::Peaking,
                            sr,
                            freq as f64,
                            gain as f64,
                            1.41,
                        );
                    } else {
                        filt.update_coefficients(FilterKind::Peaking, sr, freq as f64, 0.0, 1.41);
                    }
                }
            }
        } else {
            self.eq_filters.clear();
            self.eq_preamp_gain = 1.0;
        }

        if state.bass_boost_db > 0.05 {
            self.bass_shelf.update_coefficients(
                FilterKind::LowShelf,
                sr,
                105.0,
                state.bass_boost_db as f64,
                0.71,
            );
        } else {
            self.bass_shelf = StereoBiquad::bypass();
        }

        self.reverb.set_params(state.reverb_mix, state.reverb_room);
        self.state = state;
    }

    /// Processes interleaved stereo `f32` audio in-place.
    pub fn process_interleaved(&mut self, samples: &mut [f32]) {
        if self.bypass || self.state.bit_perfect {
            return;
        }

        let vocal = self.state.vocal_remover;
        let has_bass = self.state.bass_boost_db > 0.05;
        let has_eq = self.state.eq_enabled
            && (!self.eq_filters.is_empty() || (self.eq_preamp_gain - 1.0).abs() > 0.001);
        let crossfeed = self.state.crossfeed;
        let has_reverb = self.state.reverb_mix > 0.002;
        let has_track_gain = (self.track_gain - 1.0).abs() > 0.001;

        if vocal <= 0.002
            && !has_bass
            && !has_eq
            && crossfeed <= 0.002
            && !has_reverb
            && !has_track_gain
        {
            return;
        }

        for frame in samples.as_chunks_mut::<2>().0 {
            let mut l = frame[0];
            let mut r = frame[1];

            // 1. Bass-preserving Mid/Side Vocal Remover (Karaoke mode)
            if vocal > 0.002 {
                let (sub_l, sub_r) = self.vocal_sub_lp.process_stereo(l, r);
                let hi_l = l - sub_l;
                let hi_r = r - sub_r;
                let mid = (hi_l + hi_r) * 0.5;
                let side = (hi_l - hi_r) * 0.5;
                let kept_mid = mid * (1.0 - vocal);
                l = sub_l + kept_mid + side;
                r = sub_r + kept_mid - side;
            }

            // 2. Dedicated Bass Boost Low-Shelf
            if has_bass {
                (l, r) = self.bass_shelf.process_stereo(l, r);
            }

            // 3. Graphic / Parametric EQ + Preamp
            if has_eq {
                l *= self.eq_preamp_gain;
                r *= self.eq_preamp_gain;
                for f in &mut self.eq_filters {
                    (l, r) = f.process_stereo(l, r);
                }
            }

            // 4. Bauer-style Headphone Crossfeed
            if crossfeed > 0.002 {
                let (lp_l, lp_r) = self.crossfeed_lp.process_stereo(l, r);
                let bleed = crossfeed * 0.32;
                let direct = 1.0 - bleed * 0.35;
                l = l * direct + lp_r * bleed;
                r = r * direct + lp_l * bleed;
            }

            // 5. Stereo Freeverb ("Slowed + Reverb")
            if has_reverb {
                (l, r) = self.reverb.process_stereo(l, r);
            }

            // 6. Per-Track Volume Offset
            if has_track_gain {
                l *= self.track_gain;
                r *= self.track_gain;
            }

            // 7. Transparent soft-knee limiter above 0.94 to prevent digital clipping
            frame[0] = soft_limit(l);
            frame[1] = soft_limit(r);
        }
    }

    /// Evaluates the combined EQ + Bass Boost frequency response (dB) for UI curve rendering.
    pub fn evaluate_response_curve(
        state: &SoundLabState,
        sample_rate: u32,
        points: usize,
    ) -> Vec<f32> {
        let sr = sample_rate.max(8_000) as f64;
        let mut filters = Vec::new();
        let preamp = if state.eq_enabled {
            state.eq_preamp_db
        } else {
            0.0
        };

        if state.eq_enabled {
            if state.use_parametric {
                for band in &state.parametric_bands {
                    if band.enabled {
                        filters.push(StereoBiquad::design(
                            band.kind,
                            sr,
                            band.freq_hz as f64,
                            band.gain_db as f64,
                            band.q as f64,
                        ));
                    }
                }
            } else {
                for (&freq, &gain) in GRAPHIC_10_FREQS_HZ
                    .iter()
                    .zip(state.graphic_10_gains.iter())
                {
                    if gain.abs() >= 0.05 {
                        filters.push(StereoBiquad::design(
                            FilterKind::Peaking,
                            sr,
                            freq as f64,
                            gain as f64,
                            1.41,
                        ));
                    }
                }
            }
        }

        if state.bass_boost_db > 0.05 {
            filters.push(StereoBiquad::design(
                FilterKind::LowShelf,
                sr,
                105.0,
                state.bass_boost_db as f64,
                0.71,
            ));
        }

        let count = points.max(2);
        let log_min = 20.0_f64.ln();
        let log_max = 20_000.0_f64.ln();

        (0..count)
            .map(|i| {
                let frac = i as f64 / (count - 1) as f64;
                let freq = (log_min + frac * (log_max - log_min)).exp();
                let mut db = preamp;
                for f in &filters {
                    db += f.magnitude_db(freq, sr);
                }
                db.clamp(-18.0, 18.0)
            })
            .collect()
    }
}

#[inline]
fn soft_limit(x: f32) -> f32 {
    if x.abs() <= 0.94 {
        x
    } else {
        let sign = x.signum();
        let excess = (x.abs() - 0.94) / 0.06;
        sign * (0.94 + 0.06 * excess.tanh())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bit_perfect_bypass_leaves_samples_bit_exact() {
        let mut state = SoundLabState {
            eq_enabled: true,
            bass_boost_db: 9.0,
            reverb_mix: 0.6,
            ..Default::default()
        };
        state.graphic_10_gains[0] = 8.0;

        let mut chain = DspChain::new(48_000, state);
        chain.set_bypass(true);

        let original = vec![0.123456_f32, -0.654321, 0.25, -0.5];
        let mut buf = original.clone();
        chain.process_interleaved(&mut buf);
        assert_eq!(buf, original);
    }

    #[test]
    fn bass_boost_and_reverb_process_audio_cleanly() {
        let state = SoundLabState {
            bass_boost_db: 6.0,
            reverb_mix: 0.5,
            reverb_room: 0.85,
            ..Default::default()
        };
        let mut chain = DspChain::new(48_000, state);
        let mut buf = vec![0.0f32; 4800 * 2];
        // Short 60 Hz impulse burst followed by silence to verify reverb tail
        for i in 0..800 {
            let s = (2.0 * std::f32::consts::PI * 60.0 * i as f32 / 48_000.0).sin() * 0.4;
            buf[i * 2] = s;
            buf[i * 2 + 1] = s;
        }
        chain.process_interleaved(&mut buf);
        let tail_energy: f32 = buf[3000 * 2..].iter().map(|s| s.abs()).sum();
        assert!(tail_energy > 0.1, "expected non-zero reverb decay tail");
    }

    #[test]
    fn graphic_eq_boosts_target_band_and_defaults_to_smooth_crossfade() {
        let mut state = SoundLabState::default();
        assert_eq!(state.automix_mode, gt_core::AutoMixMode::Crossfade);

        // +10 dB at 1 kHz (band index 5) should substantially amplify a 1 kHz sine tone.
        state.eq_enabled = true;
        state.graphic_10_gains[5] = 10.0;

        let mut chain = DspChain::new(48_000, state.clone());
        let mut buf = vec![0.0f32; 4800 * 2];
        for i in 0..4800 {
            let s = (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / 48_000.0).sin() * 0.15;
            buf[i * 2] = s;
            buf[i * 2 + 1] = s;
        }
        let rms_in: f32 =
            (buf[2400 * 2..].iter().map(|x| x * x).sum::<f32>() / (2400.0 * 2.0)).sqrt();
        chain.process_interleaved(&mut buf);
        let rms_out: f32 =
            (buf[2400 * 2..].iter().map(|x| x * x).sum::<f32>() / (2400.0 * 2.0)).sqrt();
        assert!(
            rms_out > rms_in * 2.5,
            "expected +10 dB 1 kHz EQ boost (rms_in={rms_in:.4}, rms_out={rms_out:.4})"
        );

        // Live in-place slider update must stay finite and smooth.
        state.graphic_10_gains[5] = -10.0;
        chain.update_state(state);
        chain.process_interleaved(&mut buf);
        assert!(buf.iter().all(|s| s.is_finite()));
    }
}
