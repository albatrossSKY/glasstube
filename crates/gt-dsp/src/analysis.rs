use gt_core::{AutoMixMode, FilterKind, TrackAnalysis};
use rustfft::FftPlanner;
use rustfft::num_complex::Complex;

use crate::biquad::StereoBiquad;

/// Analyzes a chunk of decoded stereo PCM (~10–20 seconds) to estimate BPM,
/// musical key + Camelot Wheel code (`1A`–`12B`), and track energy for AutoMix.
pub fn analyze_pcm_stereo(stereo: &[f32], sample_rate: u32) -> TrackAnalysis {
    let frames = stereo.len() / 2;
    if frames < 2048 {
        return TrackAnalysis {
            bpm: None,
            camelot_key: None,
            musical_key: None,
            energy: 0.0,
        };
    }

    let mut mono = Vec::with_capacity(frames);
    let mut energy_sum = 0.0f64;
    for i in 0..frames {
        let m = (stereo[i * 2] + stereo[i * 2 + 1]) * 0.5;
        energy_sum += (m * m) as f64;
        mono.push(m);
    }
    let energy = ((energy_sum / frames as f64).sqrt() as f32).clamp(0.0, 1.0);

    let bpm = estimate_bpm(&mono, sample_rate);
    let (musical_key, camelot_key) = estimate_key(&mono, sample_rate);

    TrackAnalysis {
        bpm,
        camelot_key,
        musical_key,
        energy,
    }
}

/// Energy-envelope onset autocorrelation BPM detector (`72..=178 BPM`).
fn estimate_bpm(mono: &[f32], sample_rate: u32) -> Option<f32> {
    let hop = (sample_rate / 100).max(128) as usize; // ~100 frames/sec envelope
    let env_sr = sample_rate as f32 / hop as f32;
    let num_hops = mono.len() / hop;
    if num_hops < 200 {
        return None;
    }

    let mut env = Vec::with_capacity(num_hops);
    let mut prev_e = 0.0f32;
    for h in 0..num_hops {
        let slice = &mono[h * hop..(h + 1) * hop];
        let e = (slice.iter().map(|s| s * s).sum::<f32>() / slice.len() as f32).sqrt();
        // Half-wave rectified flux highlights percussive transients (kick/snare).
        env.push((e - prev_e).max(0.0));
        prev_e = e;
    }

    let min_lag = ((60.0 / 178.0) * env_sr).round() as usize;
    let max_lag = ((60.0 / 72.0) * env_sr).round().min((env.len() / 2) as f32) as usize;
    if max_lag <= min_lag {
        return None;
    }

    let mut best_lag = min_lag;
    let mut best_score = 0.0f32;
    for lag in min_lag..=max_lag {
        let mut sum = 0.0f32;
        for i in 0..(env.len() - lag) {
            sum += env[i] * env[i + lag];
        }
        if sum > best_score {
            best_score = sum;
            best_lag = lag;
        }
    }

    if best_score <= 1e-5 {
        return None;
    }

    let bpm = (60.0 * env_sr / best_lag as f32).round();
    Some(bpm)
}

/// Estimates musical key + Camelot Wheel label via 12-semitone FFT chroma correlation
/// against Krumhansl-Schmuckler major/minor key profiles.
fn estimate_key(mono: &[f32], sample_rate: u32) -> (Option<String>, Option<String>) {
    const FFT_N: usize = 4096;
    if mono.len() < FFT_N {
        return (None, None);
    }

    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(FFT_N);
    let mut chroma = [0.0f64; 12];
    let mut buf = vec![Complex::new(0.0f32, 0.0); FFT_N];

    let step = (mono.len() / 16).max(FFT_N);
    let mut offset = 0usize;
    while offset + FFT_N <= mono.len() {
        for (i, slot) in buf.iter_mut().enumerate() {
            let w =
                0.5 * (1.0 - (2.0 * std::f32::consts::PI * i as f32 / (FFT_N - 1) as f32).cos());
            *slot = Complex::new(mono[offset + i] * w, 0.0);
        }
        fft.process(&mut buf);

        for (k, c) in buf.iter().enumerate().take(FFT_N / 2).skip(1) {
            let freq = k as f64 * sample_rate as f64 / FFT_N as f64;
            if !(65.0..=2000.0).contains(&freq) {
                continue;
            }
            let midi = 69.0 + 12.0 * (freq / 440.0).log2();
            let pc = (midi.round() as i32).rem_euclid(12) as usize;
            chroma[pc] += c.norm_sqr() as f64;
        }
        offset += step;
    }

    let total: f64 = chroma.iter().sum();
    if total <= 1e-6 {
        return (None, None);
    }
    for c in &mut chroma {
        *c /= total;
    }

    const MAJOR_PROFILE: [f64; 12] = [
        6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88,
    ];
    const MINOR_PROFILE: [f64; 12] = [
        6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17,
    ];
    const NOTES: [&str; 12] = [
        "C", "C#", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B",
    ];
    const CAMELOT_MAJ: [&str; 12] = [
        "8B", "3B", "10B", "5B", "12B", "7B", "2B", "9B", "4B", "11B", "6B", "1B",
    ];
    const CAMELOT_MIN: [&str; 12] = [
        "5A", "12A", "7A", "2A", "9A", "4A", "11A", "6A", "1A", "8A", "3A", "10A",
    ];

    let mut best_score = f64::NEG_INFINITY;
    let mut best_key = String::new();
    let mut best_camelot = String::new();

    for tonic in 0..12 {
        let mut maj_score = 0.0;
        let mut min_score = 0.0;
        for i in 0..12 {
            let v = chroma[(tonic + i) % 12];
            maj_score += v * MAJOR_PROFILE[i];
            min_score += v * MINOR_PROFILE[i];
        }
        if maj_score > best_score {
            best_score = maj_score;
            best_key = format!("{} Maj", NOTES[tonic]);
            best_camelot = CAMELOT_MAJ[tonic].to_string();
        }
        if min_score > best_score {
            best_score = min_score;
            best_key = format!("{} Min", NOTES[tonic]);
            best_camelot = CAMELOT_MIN[tonic].to_string();
        }
    }

    (Some(best_key), Some(best_camelot))
}

/// Real-time DJ AutoMix blender supporting equal-power crossfades and DJ low-end bass swaps.
pub struct AutoMixBlender {
    mode: AutoMixMode,
    out_hp: StereoBiquad,
    in_hp: StereoBiquad,
}

impl AutoMixBlender {
    pub fn new(mode: AutoMixMode, sample_rate: u32) -> Self {
        let sr = sample_rate.max(8_000) as f64;
        Self {
            mode,
            out_hp: StereoBiquad::design(FilterKind::HighPass, sr, 240.0, 0.0, 0.707),
            in_hp: StereoBiquad::design(FilterKind::HighPass, sr, 240.0, 0.0, 0.707),
        }
    }

    /// Blends outgoing `(ol, or)` with incoming `(il, ir)` at normalized transition progress `t` (`0.0..=1.0`).
    #[inline]
    pub fn blend_frame(&mut self, ol: f32, or: f32, il: f32, ir: f32, t: f32) -> (f32, f32) {
        let t = t.clamp(0.0, 1.0);
        match self.mode {
            AutoMixMode::Off => (ol, or),
            AutoMixMode::Crossfade => {
                // Equal-power sinusoidal crossfade prevents mid-transition volume dip.
                let angle = t * std::f32::consts::FRAC_PI_2;
                let g_out = angle.cos();
                let g_in = angle.sin();
                (ol * g_out + il * g_in, or * g_out + ir * g_in)
            }
            AutoMixMode::DjBassSwap => {
                // First half: incoming enters high-passed while outgoing keeps the bassline.
                // At midpoint (t = 0.5): bass swaps cleanly from outgoing to incoming!
                let (ol_hi, or_hi) = self.out_hp.process_stereo(ol, or);
                let (il_hi, ir_hi) = self.in_hp.process_stereo(il, ir);

                let (out_l, out_r) = if t < 0.5 {
                    (ol, or)
                } else {
                    let fade = 1.0 - (t - 0.5) * 2.0;
                    (ol_hi * fade, or_hi * fade)
                };

                let (in_l, in_r) = if t < 0.5 {
                    let fade = t * 2.0;
                    (il_hi * fade, ir_hi * fade)
                } else {
                    (il, ir)
                };

                (
                    (out_l + in_l).clamp(-1.0, 1.0),
                    (out_r + in_r).clamp(-1.0, 1.0),
                )
            }
        }
    }
}

/// Parses a Camelot Wheel code (`"1A"`..`"12B"`) into `(hour 1..=12, mode 'A'|'B')`.
pub fn parse_camelot(code: &str) -> Option<(u8, char)> {
    let s = code.trim();
    if s.len() < 2 {
        return None;
    }
    let mode = s.chars().last()?.to_ascii_uppercase();
    if mode != 'A' && mode != 'B' {
        return None;
    }
    let hour: u8 = s[..s.len() - 1].parse().ok()?;
    if (1..=12).contains(&hour) {
        Some((hour, mode))
    } else {
        None
    }
}

/// Computes Camelot Wheel harmonic distance between two musical keys (`0` = identical, `1` = ideal
/// DJ transition: ±1 wheel step or relative major/minor A↔B, up to `7` = maximum clash).
pub fn camelot_distance(a: &str, b: &str) -> u32 {
    let (Some((ha, ma)), Some((hb, mb))) = (parse_camelot(a), parse_camelot(b)) else {
        return 4;
    };
    let raw_diff = (ha as i32 - hb as i32).abs();
    let wheel_dist = raw_diff.min(12 - raw_diff) as u32;
    let mode_diff = u32::from(ma != mb);
    wheel_dist + mode_diff
}

/// Computes combined harmonic + tempo transition cost between two analyzed tracks (lower is smoother).
/// Recognizes half-time / double-time BPM matches (e.g., 85 BPM ↔ 170 BPM) cleanly.
pub fn harmonic_transition_cost(a: Option<&TrackAnalysis>, b: Option<&TrackAnalysis>) -> f32 {
    let (Some(ta), Some(tb)) = (a, b) else {
        return 25.0; // Unanalyzed tracks fall neutrally behind known harmonic matches
    };

    let key_cost = match (ta.camelot_key.as_deref(), tb.camelot_key.as_deref()) {
        (Some(ka), Some(kb)) => camelot_distance(ka, kb) as f32 * 8.5,
        _ => 18.0,
    };

    let bpm_cost = match (ta.bpm, tb.bpm) {
        (Some(ba), Some(bb)) if ba > 1.0 && bb > 1.0 => {
            let direct = (ba - bb).abs();
            let half = (ba - bb * 0.5).abs() + 4.0;
            let double = (ba - bb * 2.0).abs() + 4.0;
            direct.min(half).min(double) * 0.85
        }
        _ => 12.0,
    };

    let energy_cost = (ta.energy - tb.energy).abs() * 6.0;
    key_cost + bpm_cost + energy_cost
}

/// Computes a smooth Auto-DJ harmonic ordering (indices into `candidates`) starting from optional
/// `anchor` (the currently playing track's analysis) using greedy nearest-neighbor harmonic chaining.
pub fn sort_harmonic_indices(
    anchor: Option<&TrackAnalysis>,
    candidates: &[Option<TrackAnalysis>],
) -> Vec<usize> {
    let n = candidates.len();
    if n <= 1 {
        return (0..n).collect();
    }

    let mut remaining: Vec<usize> = (0..n).collect();
    let mut ordered = Vec::with_capacity(n);

    // If we have no anchor yet, pick the analyzed track with the lowest BPM to start a smooth energy ramp.
    let mut current_analysis: Option<TrackAnalysis> = anchor.cloned();
    if current_analysis.is_none()
        && let Some((pos, &idx)) = remaining
            .iter()
            .enumerate()
            .filter_map(|(pos, &idx)| {
                candidates[idx]
                    .as_ref()
                    .and_then(|a| a.bpm.map(|b| (pos, idx, b)))
            })
            .min_by(|x, y| x.2.total_cmp(&y.2))
            .map(|(p, i, _)| (p, &remaining[p]).1 == &i)
            .and_then(|_| {
                remaining.iter().enumerate().min_by(|(_, a), (_, b)| {
                    let ba = candidates[**a]
                        .as_ref()
                        .and_then(|t| t.bpm)
                        .unwrap_or(f32::MAX);
                    let bb = candidates[**b]
                        .as_ref()
                        .and_then(|t| t.bpm)
                        .unwrap_or(f32::MAX);
                    ba.total_cmp(&bb)
                })
            })
    {
        ordered.push(idx);
        current_analysis = candidates[idx].clone();
        remaining.remove(pos);
    }

    while !remaining.is_empty() {
        let mut best_pos = 0usize;
        let mut best_cost = f32::MAX;
        for (pos, &cand_idx) in remaining.iter().enumerate() {
            let cost =
                harmonic_transition_cost(current_analysis.as_ref(), candidates[cand_idx].as_ref());
            if cost < best_cost {
                best_cost = cost;
                best_pos = pos;
            }
        }
        let chosen = remaining.remove(best_pos);
        ordered.push(chosen);
        if candidates[chosen].is_some() {
            current_analysis = candidates[chosen].clone();
        }
    }

    ordered
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_120_bpm_pulse_and_a_minor_chord() {
        let sr = 48_000u32;
        let total_frames = sr as usize * 6; // 6 seconds
        let mut stereo = vec![0.0f32; total_frames * 2];
        let beat_frames = sr as usize / 2; // 0.5s = 120 BPM

        for i in 0..total_frames {
            let phase_in_beat = i % beat_frames;
            let env = if phase_in_beat < 2400 {
                1.0 - (phase_in_beat as f32 / 2400.0)
            } else {
                0.08
            };
            // A minor triad (A3=220Hz, C4=261.63Hz, E4=329.63Hz)
            let t = i as f32 / sr as f32;
            let chord = ((2.0 * std::f32::consts::PI * 220.0 * t).sin()
                + (2.0 * std::f32::consts::PI * 261.63 * t).sin()
                + (2.0 * std::f32::consts::PI * 329.63 * t).sin())
                * 0.25
                * env;
            stereo[i * 2] = chord;
            stereo[i * 2 + 1] = chord;
        }

        let res = analyze_pcm_stereo(&stereo, sr);
        let bpm = res.bpm.expect("detected bpm");
        assert!((bpm - 120.0).abs() <= 3.0, "expected ~120 BPM, got {bpm}");
        assert!(res.camelot_key.is_some());
        assert!(res.energy > 0.05);
    }

    #[test]
    fn camelot_wheel_and_auto_dj_harmonic_sort_order_tracks_smoothly() {
        assert_eq!(camelot_distance("8A", "8A"), 0);
        assert_eq!(camelot_distance("8A", "9A"), 1);
        assert_eq!(camelot_distance("12A", "1A"), 1);
        assert_eq!(camelot_distance("8A", "8B"), 1);
        assert_eq!(camelot_distance("8A", "2A"), 6);

        let anchor = TrackAnalysis {
            bpm: Some(120.0),
            camelot_key: Some("8A".into()),
            musical_key: Some("A Minor".into()),
            energy: 0.5,
        };
        let candidates = vec![
            Some(TrackAnalysis {
                bpm: Some(140.0),
                camelot_key: Some("2B".into()), // clash! should go last
                musical_key: Some("F# Major".into()),
                energy: 0.8,
            }),
            Some(TrackAnalysis {
                bpm: Some(124.0),
                camelot_key: Some("9A".into()), // +1 Camelot, +4 BPM -> second!
                musical_key: Some("E Minor".into()),
                energy: 0.6,
            }),
            Some(TrackAnalysis {
                bpm: Some(121.0),
                camelot_key: Some("8A".into()), // exact key, +1 BPM -> first!
                musical_key: Some("A Minor".into()),
                energy: 0.52,
            }),
        ];

        let order = sort_harmonic_indices(Some(&anchor), &candidates);
        assert_eq!(order, vec![2, 1, 0]);
    }
}
