use std::collections::{HashMap, HashSet};

use gt_core::{
    AutoMixMode, EnergyCurvePreset, IntelligenceTrackNode, KeyCompatibility, MoodCategory,
    PlaylistIntelligenceConfig, PlaylistIntelligencePreview, TrackAnalysis, TrackTransitionPlan,
};

use crate::analysis::{camelot_distance, parse_camelot};

/// Input descriptor for a queued track passed into [`plan_playlist_intelligence`].
#[derive(Debug, Clone)]
pub struct IntelligenceTrackInput {
    pub queue_id: u64,
    pub video_id: Option<String>,
    pub title: String,
    pub artist: String,
    pub duration_secs: Option<u64>,
    pub analysis: Option<TrackAnalysis>,
}

/// Extracts a clean, normalized primary artist key for artist-diversity spacing.
pub fn normalize_artist_key(raw_artist: &str) -> String {
    let primary = raw_artist
        .split(['•', '·', ',', '&', ';'])
        .next()
        .unwrap_or(raw_artist)
        .trim();
    let lower = primary.to_ascii_lowercase();
    let stripped = lower
        .split(" feat.")
        .next()
        .and_then(|s| s.split(" ft.").next())
        .and_then(|s| s.split(" featuring ").next())
        .unwrap_or(&lower);
    stripped
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Builds a normalized `(artist, title)` fingerprint that catches duplicates even when one version
/// carries suffixes like `(Official Audio)`, `[Remastered 2024]`, `(Lyrics)`, or `(Explicit)`.
pub fn normalize_track_dedup_key(title: &str, artist: &str) -> String {
    let clean_title = strip_title_noise(title);
    let clean_artist = normalize_artist_key(artist);
    format!("{clean_artist}::{clean_title}")
}

fn strip_title_noise(title: &str) -> String {
    // Drop parenthetical or bracketed release tags like (Official Video), [Remastered], (Audio)
    let mut out = String::with_capacity(title.len());
    let mut paren_depth = 0u32;
    let mut bracket_depth = 0u32;
    for ch in title.chars() {
        match ch {
            '(' => paren_depth += 1,
            ')' => paren_depth = paren_depth.saturating_sub(1),
            '[' => bracket_depth += 1,
            ']' => bracket_depth = bracket_depth.saturating_sub(1),
            _ if paren_depth == 0 && bracket_depth == 0 => out.push(ch),
            _ => {}
        }
    }
    let lower = out.to_ascii_lowercase();
    let before_feat = lower
        .split(" feat.")
        .next()
        .and_then(|s| s.split(" ft.").next())
        .and_then(|s| s.split(" - remaster").next())
        .unwrap_or(&lower);
    before_feat
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Classifies Camelot Wheel harmonic compatibility between two optional key codes (`"1A"`..`"12B"`).
pub fn classify_key_compatibility(a: Option<&str>, b: Option<&str>) -> KeyCompatibility {
    let (Some(ka), Some(kb)) = (a, b) else {
        return KeyCompatibility::Unknown;
    };
    let (Some((ha, ma)), Some((hb, mb))) = (parse_camelot(ka), parse_camelot(kb)) else {
        return KeyCompatibility::Unknown;
    };
    if ha == hb && ma == mb {
        return KeyCompatibility::Exact;
    }
    if ha == hb && ma != mb {
        return KeyCompatibility::Relative;
    }
    let raw_diff = (ha as i32 - hb as i32).abs();
    let wheel_dist = raw_diff.min(12 - raw_diff);
    if ma == mb && wheel_dist == 1 {
        return KeyCompatibility::Adjacent;
    }
    if ma == mb && wheel_dist == 2 {
        return KeyCompatibility::EnergyBoost;
    }
    let dist = camelot_distance(ka, kb);
    if dist <= 2 {
        KeyCompatibility::Adjacent
    } else {
        KeyCompatibility::Clash
    }
}

/// Computes effective BPM difference accounting for DJ half-time (`0.5×`) and double-time (`2×`) locks.
pub fn effective_bpm_delta(bpm_a: f32, bpm_b: f32) -> f32 {
    if bpm_a <= 1.0 || bpm_b <= 1.0 {
        return 12.0;
    }
    let direct = (bpm_a - bpm_b).abs();
    let half = (bpm_a - bpm_b * 0.5).abs() + 2.5;
    let double = (bpm_a - bpm_b * 2.0).abs() + 2.5;
    direct.min(half).min(double)
}

/// Classifies a track's mood from its normalized energy, BPM, and title hints.
pub fn classify_mood(energy: f32, bpm: f32, title: &str) -> MoodCategory {
    let l = title.to_ascii_lowercase();
    if l.contains("ambient") || l.contains("interlude") || l.contains("lullaby") {
        return MoodCategory::Ambient;
    }
    if energy < 0.25 && bpm < 95.0 {
        MoodCategory::Ambient
    } else if energy < 0.42 {
        MoodCategory::Chill
    } else if energy < 0.56 {
        if bpm < 112.0 {
            MoodCategory::Melodic
        } else {
            MoodCategory::Groove
        }
    } else if energy < 0.72 {
        if bpm >= 122.0 {
            MoodCategory::Upbeat
        } else {
            MoodCategory::Groove
        }
    } else if energy < 0.85 {
        MoodCategory::Upbeat
    } else {
        MoodCategory::PeakEnergy
    }
}

/// Evaluates the ideal target energy (`0.0..=1.0`) at normalized playlist progress `t` (`0.0..=1.0`).
pub fn target_energy_for_curve(preset: EnergyCurvePreset, t: f32, baseline_energy: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    match preset {
        EnergyCurvePreset::WarmUpRamp => (0.24 + 0.66 * t).clamp(0.15, 0.95),
        EnergyCurvePreset::PeakArc => {
            // Smooth DJ set arc: warm-up (0.34) → main peak at t=0.65 (0.90) → soft landing (0.40)
            if t <= 0.65 {
                let u = t / 0.65;
                let eased = 0.5 - 0.5 * (u * std::f32::consts::PI).cos();
                0.34 + 0.56 * eased
            } else {
                let u = (t - 0.65) / 0.35;
                let eased = 0.5 - 0.5 * (u * std::f32::consts::PI).cos();
                0.90 - 0.50 * eased
            }
        }
        EnergyCurvePreset::ChillCooldown => (0.84 - 0.62 * t).clamp(0.18, 0.92),
        EnergyCurvePreset::Rollercoaster => {
            // Twin-peak wave with energetic highs around 0.28 and 0.78 and a mid-set breather
            let wave = (t * std::f32::consts::TAU * 1.65 - 0.6).sin();
            (0.62 + 0.26 * wave + 0.06 * t).clamp(0.22, 0.94)
        }
        EnergyCurvePreset::SteadyFlow => {
            let center = baseline_energy.clamp(0.35, 0.78);
            let micro_wave = (t * std::f32::consts::PI).sin() * 0.05;
            (center + micro_wave).clamp(0.25, 0.85)
        }
    }
}

/// Deterministic fallback audio feature estimator for queued tracks that have not yet been decoded.
/// Clearly flagged `analyzed = false` so real PCM SQLite analyses always take priority.
fn resolve_track_features(
    input: &IntelligenceTrackInput,
    is_anchor: bool,
) -> IntelligenceTrackNode {
    if let Some(ref a) = input.analysis {
        let energy = normalize_rms_energy(a.energy);
        let bpm = a
            .bpm
            .filter(|&b| (50.0..=210.0).contains(&b))
            .unwrap_or_else(|| estimate_fallback_bpm(&input.title, &input.artist, energy));
        let mood = classify_mood(energy, bpm, &input.title);
        return IntelligenceTrackNode {
            queue_id: input.queue_id,
            video_id: input.video_id.clone(),
            title: input.title.clone(),
            artist: input.artist.clone(),
            energy,
            bpm,
            camelot_key: a.camelot_key.clone(),
            musical_key: a.musical_key.clone(),
            mood,
            analyzed: true,
            is_anchor,
        };
    }

    // Deterministic metadata-informed priors so visual preview & progression work immediately.
    let hash = fnv1a_hash(&format!(
        "{}|{}|{}",
        input.video_id.as_deref().unwrap_or(""),
        input.title,
        input.artist
    ));
    let unit_a = ((hash & 0xFFFF) as f32) / 65535.0;
    let unit_b = (((hash >> 16) & 0xFFFF) as f32) / 65535.0;

    let l = format!("{} {}", input.title, input.artist).to_ascii_lowercase();
    let mut energy = 0.34 + unit_a * 0.44;
    if l.contains("ambient")
        || l.contains("acoustic")
        || l.contains("piano")
        || l.contains("chill")
        || l.contains("lofi")
        || l.contains("lo-fi")
        || l.contains("ballad")
        || l.contains("sleep")
    {
        energy = (energy * 0.55).clamp(0.16, 0.44);
    } else if l.contains("remix")
        || l.contains("club")
        || l.contains("metal")
        || l.contains("hard")
        || l.contains("rock")
        || l.contains("dance")
        || l.contains("techno")
        || l.contains("rave")
        || l.contains("party")
        || l.contains("speed")
    {
        energy = (0.62 + unit_a * 0.32).clamp(0.60, 0.94);
    }
    if let Some(dur) = input.duration_secs {
        if dur < 130 {
            energy = (energy - 0.06).clamp(0.15, 0.95);
        } else if dur > 360 {
            energy = (energy - 0.04).clamp(0.15, 0.95);
        }
    }

    let bpm = (78.0 + energy * 64.0 + (unit_b - 0.5) * 16.0)
        .round()
        .clamp(72.0, 174.0);
    let mood = classify_mood(energy, bpm, &input.title);

    IntelligenceTrackNode {
        queue_id: input.queue_id,
        video_id: input.video_id.clone(),
        title: input.title.clone(),
        artist: input.artist.clone(),
        energy,
        bpm,
        camelot_key: None,
        musical_key: None,
        mood,
        analyzed: false,
        is_anchor,
    }
}

/// Strictly monotonic perceptual energy mapping from raw RMS (`0.0..=1.0`) to visual/curve
/// energy (`0.05..=0.98`), expanding typical mastered music RMS (`0.05..0.35`) without any
/// order-inverting discontinuities.
fn normalize_rms_energy(raw_rms: f32) -> f32 {
    if raw_rms <= 0.0 {
        return 0.5;
    }
    let x = raw_rms.clamp(0.0, 1.0);
    ((x * 1.38) / (x + 0.38)).clamp(0.05, 0.98)
}

fn estimate_fallback_bpm(title: &str, artist: &str, energy: f32) -> f32 {
    let h = fnv1a_hash(&format!("{title}|{artist}"));
    let jitter = (((h & 0xFF) as f32 / 255.0) - 0.5) * 14.0;
    (82.0 + energy * 58.0 + jitter).round().clamp(72.0, 176.0)
}

fn fnv1a_hash(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Computes the automatic DJ transition plan and compatibility score between two tracks.
pub fn plan_transition(
    from: &IntelligenceTrackNode,
    to: &IntelligenceTrackNode,
    auto_transitions: bool,
) -> TrackTransitionPlan {
    let bpm_delta = effective_bpm_delta(from.bpm, to.bpm);
    let key_compat =
        classify_key_compatibility(from.camelot_key.as_deref(), to.camelot_key.as_deref());
    let energy_delta = to.energy - from.energy;
    let mood_step = (to.mood.intensity_rank() - from.mood.intensity_rank()).abs();

    // Compatibility score (0..=100)
    let bpm_score = (100.0 - bpm_delta * 3.8).clamp(15.0, 100.0);
    let key_score = match key_compat {
        KeyCompatibility::Exact => 100.0,
        KeyCompatibility::Adjacent => 92.0,
        KeyCompatibility::Relative => 88.0,
        KeyCompatibility::EnergyBoost => 82.0,
        KeyCompatibility::Unknown => 70.0,
        KeyCompatibility::Clash => 38.0,
    };
    let energy_score = (100.0 - energy_delta.abs() * 115.0).clamp(20.0, 100.0);
    let mood_score = (100.0 - mood_step as f32 * 18.0).clamp(25.0, 100.0);

    let compat = (bpm_score * 0.34 + key_score * 0.30 + energy_score * 0.22 + mood_score * 0.14)
        .round()
        .clamp(0.0, 100.0) as u8;

    let (recommended_mode, recommended_secs, reason) = if !auto_transitions {
        (
            AutoMixMode::Crossfade,
            8,
            "Standard 8s crossfade (auto-transitions off)".to_string(),
        )
    } else if bpm_delta <= 5.5 && key_compat.is_harmonic() && energy_delta.abs() <= 0.26 {
        let secs = if bpm_delta <= 2.5
            && matches!(
                key_compat,
                KeyCompatibility::Exact | KeyCompatibility::Adjacent
            ) {
            12
        } else {
            10
        };
        (
            AutoMixMode::DjBassSwap,
            secs,
            format!(
                "Harmonic + BPM lock (Δ{bpm_delta:.0} BPM, {})",
                key_compat.label()
            ),
        )
    } else if bpm_delta <= 7.0
        && matches!(key_compat, KeyCompatibility::Unknown)
        && energy_delta.abs() <= 0.20
    {
        (
            AutoMixMode::DjBassSwap,
            8,
            format!("Tight tempo & energy groove (Δ{bpm_delta:.0} BPM)"),
        )
    } else if energy_delta.abs() <= 0.34 && bpm_delta <= 16.0 {
        let secs = if compat >= 72 { 9 } else { 7 };
        (
            AutoMixMode::Crossfade,
            secs,
            "Smooth equal-power crossfade".to_string(),
        )
    } else if energy_delta.abs() <= 0.52 {
        (
            AutoMixMode::Crossfade,
            5,
            "Short crossfade across tempo/key shift".to_string(),
        )
    } else {
        (
            AutoMixMode::Off,
            4,
            "Clean gapless cut for dramatic energy jump".to_string(),
        )
    };

    TrackTransitionPlan {
        from_queue_id: from.queue_id,
        to_queue_id: to.queue_id,
        bpm_delta,
        key_compat,
        energy_delta,
        mood_step,
        recommended_mode,
        recommended_secs,
        compatibility_score: compat,
        reason,
    }
}

/// Runs the complete Advanced Playlist Intelligence planner:
/// 1. Duplicate avoidance (exact `video_id` + normalized `artist::title`).
/// 2. Multi-objective ordering along the chosen energy curve balancing BPM, Camelot key,
///    mood transitions, and artist diversity spacing.
/// 3. Pairwise local-search refinement to polish transitions.
/// 4. Per-pair automatic transition planning (`DJ Bass Swap` / `Crossfade` / `Gapless`).
pub fn plan_playlist_intelligence(
    anchor: Option<&IntelligenceTrackInput>,
    upcoming: &[IntelligenceTrackInput],
    config: PlaylistIntelligenceConfig,
) -> PlaylistIntelligencePreview {
    let mut seen_video_ids: HashSet<String> = HashSet::new();
    let mut seen_fingerprints: HashSet<String> = HashSet::new();

    let anchor_node = anchor.map(|a| {
        if let Some(vid) = &a.video_id {
            seen_video_ids.insert(vid.clone());
        }
        let fp = normalize_track_dedup_key(&a.title, &a.artist);
        if !fp.is_empty() {
            seen_fingerprints.insert(fp);
        }
        resolve_track_features(a, true)
    });

    // Step 1: Duplicate avoidance
    let mut candidates: Vec<IntelligenceTrackNode> = Vec::with_capacity(upcoming.len());
    let mut removed_duplicate_queue_ids: Vec<u64> = Vec::new();
    let mut removed_duplicate_titles: Vec<String> = Vec::new();

    for item in upcoming {
        if config.deduplicate {
            let vid_dup = item
                .video_id
                .as_ref()
                .is_some_and(|v| !v.is_empty() && seen_video_ids.contains(v));
            let fp = normalize_track_dedup_key(&item.title, &item.artist);
            let fp_dup = !fp.trim_matches(':').is_empty() && seen_fingerprints.contains(&fp);

            if vid_dup || fp_dup {
                removed_duplicate_queue_ids.push(item.queue_id);
                removed_duplicate_titles.push(format!("{} — {}", item.title, item.artist));
                continue;
            }
            if let Some(vid) = &item.video_id
                && !vid.is_empty()
            {
                seen_video_ids.insert(vid.clone());
            }
            if !fp.trim_matches(':').is_empty() {
                seen_fingerprints.insert(fp);
            }
        }
        candidates.push(resolve_track_features(item, false));
    }

    let n = candidates.len();
    let total_slots = n + usize::from(anchor_node.is_some());
    let baseline_energy = if candidates.is_empty() {
        anchor_node.as_ref().map(|a| a.energy).unwrap_or(0.55)
    } else {
        candidates.iter().map(|c| c.energy).sum::<f32>() / candidates.len() as f32
    };

    // Precompute target energy curve for every slot (including anchor slot 0 if present).
    let target_curve: Vec<f32> = (0..total_slots)
        .map(|slot| {
            let t = if total_slots <= 1 {
                0.5
            } else {
                slot as f32 / (total_slots - 1) as f32
            };
            target_energy_for_curve(config.curve, t, baseline_energy)
        })
        .collect();

    // Step 2: Greedy multi-objective construction
    let artist_keys: Vec<String> = candidates
        .iter()
        .map(|c| normalize_artist_key(&c.artist))
        .collect();
    let anchor_artist = anchor_node
        .as_ref()
        .map(|a| normalize_artist_key(&a.artist));

    let mut remaining: Vec<usize> = (0..n).collect();
    let mut ordered_indices: Vec<usize> = Vec::with_capacity(n);
    let slot_offset = usize::from(anchor_node.is_some());

    while !remaining.is_empty() {
        let slot = slot_offset + ordered_indices.len();
        let target_e = target_curve.get(slot).copied().unwrap_or(baseline_energy);

        let prev_node: Option<&IntelligenceTrackNode> = ordered_indices
            .last()
            .map(|&idx| &candidates[idx])
            .or(anchor_node.as_ref());

        // Recent artist window for diversity spacing
        let mut recent_artists: Vec<&str> = Vec::new();
        if config.min_artist_gap > 0 {
            let mut back = 0usize;
            for &idx in ordered_indices.iter().rev() {
                if back >= config.min_artist_gap {
                    break;
                }
                recent_artists.push(artist_keys[idx].as_str());
                back += 1;
            }
            if back < config.min_artist_gap
                && let Some(ref aa) = anchor_artist
            {
                recent_artists.push(aa.as_str());
            }
        }

        let mut best_pos = 0usize;
        let mut best_cost = f32::INFINITY;
        for (pos, &cand_idx) in remaining.iter().enumerate() {
            let cand = &candidates[cand_idx];
            let cand_artist = artist_keys[cand_idx].as_str();
            let cost = candidate_step_cost(
                prev_node,
                cand,
                target_e,
                &recent_artists,
                cand_artist,
                &config,
            );
            if cost < best_cost {
                best_cost = cost;
                best_pos = pos;
            }
        }
        ordered_indices.push(remaining.remove(best_pos));
    }

    // Step 3: Local-search pairwise swap refinement (fast O(n^2) capped at 64 tracks)
    if ordered_indices.len() >= 3 && ordered_indices.len() <= 64 {
        let mut current_cost = sequence_total_cost(
            anchor_node.as_ref(),
            &ordered_indices,
            &candidates,
            &artist_keys,
            &target_curve,
            &config,
        );
        for _pass in 0..3 {
            let mut improved = false;
            for i in 0..ordered_indices.len() {
                for j in (i + 1)..ordered_indices.len() {
                    ordered_indices.swap(i, j);
                    let new_cost = sequence_total_cost(
                        anchor_node.as_ref(),
                        &ordered_indices,
                        &candidates,
                        &artist_keys,
                        &target_curve,
                        &config,
                    );
                    if new_cost + 0.05 < current_cost {
                        current_cost = new_cost;
                        improved = true;
                    } else {
                        ordered_indices.swap(i, j);
                    }
                }
            }
            if !improved {
                break;
            }
        }
    }

    // Step 4: Assemble final ordered nodes + automatic transition plans
    let mut tracks: Vec<IntelligenceTrackNode> = Vec::with_capacity(total_slots);
    if let Some(a) = anchor_node.clone() {
        tracks.push(a);
    }
    let mut ordered_upcoming_queue_ids = Vec::with_capacity(ordered_indices.len());
    for idx in ordered_indices {
        let node = candidates[idx].clone();
        ordered_upcoming_queue_ids.push(node.queue_id);
        tracks.push(node);
    }

    let mut transitions = Vec::with_capacity(tracks.len().saturating_sub(1));
    for pair in tracks.windows(2) {
        transitions.push(plan_transition(&pair[0], &pair[1], config.auto_transitions));
    }

    // Step 5: Compute interpretable quality telemetry scores
    let harmonic_score = if transitions.is_empty() {
        100
    } else {
        let sum: u32 = transitions
            .iter()
            .map(|t| u32::from(t.compatibility_score))
            .sum();
        (sum / transitions.len() as u32).min(100) as u8
    };

    let curve_adherence = if tracks.is_empty() {
        100.0
    } else {
        let avg_err: f32 = tracks
            .iter()
            .enumerate()
            .map(|(i, tr)| {
                let target = target_curve.get(i).copied().unwrap_or(tr.energy);
                (tr.energy - target).abs()
            })
            .sum::<f32>()
            / tracks.len() as f32;
        (100.0 - avg_err * 150.0).clamp(20.0, 100.0)
    };

    let artist_diversity_score = compute_artist_diversity_score(&tracks, config.min_artist_gap);
    let overall_flow_score = (f32::from(harmonic_score) * 0.45
        + curve_adherence * 0.35
        + f32::from(artist_diversity_score) * 0.20)
        .round()
        .clamp(0.0, 100.0) as u8;

    let analyzed_count = tracks.iter().filter(|t| t.analyzed).count();
    let total_count = tracks.len();

    PlaylistIntelligencePreview {
        config,
        anchor_queue_id: anchor_node.map(|a| a.queue_id),
        tracks,
        transitions,
        target_curve,
        ordered_upcoming_queue_ids,
        removed_duplicate_queue_ids,
        removed_duplicate_titles,
        overall_flow_score,
        harmonic_score,
        artist_diversity_score,
        analyzed_count,
        total_count,
    }
}

fn candidate_step_cost(
    prev: Option<&IntelligenceTrackNode>,
    cand: &IntelligenceTrackNode,
    target_energy: f32,
    recent_artists: &[&str],
    cand_artist: &str,
    config: &PlaylistIntelligenceConfig,
) -> f32 {
    let mut cost = 0.0f32;

    // 1. Target energy curve adherence
    let curve_err = (cand.energy - target_energy).abs();
    cost += curve_err * 42.0 * config.energy_weight;

    // 2. Pairwise transition continuity (BPM + Camelot Key + Energy smoothness + Mood shift)
    if let Some(p) = prev {
        let bpm_d = effective_bpm_delta(p.bpm, cand.bpm);
        cost += bpm_d * 0.90 * config.bpm_weight;

        let key_pen =
            match classify_key_compatibility(p.camelot_key.as_deref(), cand.camelot_key.as_deref())
            {
                KeyCompatibility::Exact => 0.0,
                KeyCompatibility::Adjacent => 3.0,
                KeyCompatibility::Relative => 4.0,
                KeyCompatibility::EnergyBoost => 6.5,
                KeyCompatibility::Unknown => 11.0,
                KeyCompatibility::Clash => 24.0,
            };
        cost += key_pen * config.key_weight;

        let e_jump = (cand.energy - p.energy).abs();
        cost += e_jump * 16.0 * config.energy_weight;

        let mood_step = (cand.mood.intensity_rank() - p.mood.intensity_rank()).abs() as f32;
        if mood_step > 1.0 {
            cost += (mood_step - 1.0) * 9.5 * config.mood_weight;
        }
    }

    // 3. Artist diversity spacing penalty (heaviest for immediate back-to-back)
    if config.min_artist_gap > 0 && !cand_artist.is_empty() {
        for (dist, &recent) in recent_artists.iter().enumerate() {
            if recent == cand_artist {
                let weight = (config.min_artist_gap - dist) as f32 + 1.0;
                cost += 38.0 * weight;
            }
        }
    }

    cost
}

fn sequence_total_cost(
    anchor: Option<&IntelligenceTrackNode>,
    order: &[usize],
    candidates: &[IntelligenceTrackNode],
    artist_keys: &[String],
    target_curve: &[f32],
    config: &PlaylistIntelligenceConfig,
) -> f32 {
    let mut total = 0.0f32;
    let slot_offset = usize::from(anchor.is_some());
    let anchor_artist = anchor.map(|a| normalize_artist_key(&a.artist));

    for (pos, &idx) in order.iter().enumerate() {
        let prev = if pos == 0 {
            anchor
        } else {
            Some(&candidates[order[pos - 1]])
        };
        let target_e = target_curve.get(slot_offset + pos).copied().unwrap_or(0.55);

        let mut recent: Vec<&str> = Vec::new();
        if config.min_artist_gap > 0 {
            let start = pos.saturating_sub(config.min_artist_gap);
            for &prev_idx in order[start..pos].iter().rev() {
                recent.push(artist_keys[prev_idx].as_str());
            }
            if recent.len() < config.min_artist_gap
                && let Some(ref aa) = anchor_artist
            {
                recent.push(aa.as_str());
            }
        }

        total += candidate_step_cost(
            prev,
            &candidates[idx],
            target_e,
            &recent,
            artist_keys[idx].as_str(),
            config,
        );
    }

    total
}

fn compute_artist_diversity_score(tracks: &[IntelligenceTrackNode], min_gap: usize) -> u8 {
    if tracks.len() <= 1 {
        return 100;
    }
    let gap = min_gap.max(1);
    let mut violations = 0usize;
    let mut last_seen: HashMap<String, usize> = HashMap::new();
    let mut unique_artists: HashSet<String> = HashSet::new();

    for (i, tr) in tracks.iter().enumerate() {
        let key = normalize_artist_key(&tr.artist);
        if key.is_empty() {
            continue;
        }
        unique_artists.insert(key.clone());
        if let Some(&prev_i) = last_seen.get(&key)
            && i - prev_i <= gap
        {
            violations += 1;
        }
        last_seen.insert(key, i);
    }

    let possible_pairs = tracks.len().saturating_sub(1).max(1);
    let spacing_score = 100.0 * (1.0 - (violations as f32 / possible_pairs as f32)).clamp(0.0, 1.0);
    let variety_ratio = (unique_artists.len() as f32 / tracks.len() as f32).clamp(0.0, 1.0);
    (spacing_score * 0.75 + variety_ratio * 100.0 * 0.25)
        .round()
        .clamp(0.0, 100.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(
        qid: u64,
        vid: &str,
        title: &str,
        artist: &str,
        bpm: f32,
        camelot: &str,
        energy: f32,
    ) -> IntelligenceTrackInput {
        IntelligenceTrackInput {
            queue_id: qid,
            video_id: Some(vid.to_string()),
            title: title.to_string(),
            artist: artist.to_string(),
            duration_secs: Some(210),
            analysis: Some(TrackAnalysis {
                bpm: Some(bpm),
                camelot_key: Some(camelot.to_string()),
                musical_key: Some(camelot.to_string()),
                energy,
            }),
        }
    }

    #[test]
    fn deduplicates_exact_and_normalized_duplicates() {
        let upcoming = vec![
            mk(1, "v1", "Midnight City", "M83", 105.0, "8A", 0.65),
            mk(2, "v1", "Midnight City", "M83", 105.0, "8A", 0.65),
            mk(
                3,
                "v99",
                "Midnight City (Official Audio) [Remastered]",
                "M83",
                105.0,
                "8A",
                0.65,
            ),
            mk(4, "v2", "Resonance", "Home", 100.0, "9A", 0.55),
        ];

        let preview =
            plan_playlist_intelligence(None, &upcoming, PlaylistIntelligenceConfig::default());
        assert_eq!(preview.removed_duplicate_queue_ids, vec![2, 3]);
        assert_eq!(preview.ordered_upcoming_queue_ids.len(), 2);
        assert!(preview.ordered_upcoming_queue_ids.contains(&1));
        assert!(preview.ordered_upcoming_queue_ids.contains(&4));
    }

    #[test]
    fn enforces_artist_diversity_and_energy_ramp() {
        let upcoming = vec![
            mk(1, "a1", "Peak Track", "Artist A", 128.0, "8A", 0.90),
            mk(2, "a2", "Chill Track", "Artist A", 96.0, "8A", 0.25),
            mk(3, "b1", "Mid Track", "Artist B", 112.0, "8A", 0.55),
            mk(4, "c1", "Warm Opener", "Artist C", 92.0, "8A", 0.22),
            mk(5, "d1", "Build Track", "Artist D", 120.0, "9A", 0.72),
        ];

        let cfg = PlaylistIntelligenceConfig {
            curve: EnergyCurvePreset::WarmUpRamp,
            min_artist_gap: 2,
            ..Default::default()
        };
        let preview = plan_playlist_intelligence(None, &upcoming, cfg);
        assert_eq!(preview.tracks.len(), 5);
        // First track should be low energy, last track should be high energy!
        assert!(
            preview.tracks.first().unwrap().energy < preview.tracks.last().unwrap().energy,
            "expected warm-up ramp progression: {:?}",
            preview.tracks.iter().map(|t| t.energy).collect::<Vec<_>>()
        );
        // Artist A tracks must not be adjacent!
        let a_positions: Vec<usize> = preview
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.artist == "Artist A")
            .map(|(i, _)| i)
            .collect();
        assert_eq!(a_positions.len(), 2);
        assert!(a_positions[1] - a_positions[0] >= 2);
    }

    #[test]
    fn recommends_dj_bass_swap_for_harmonic_bpm_lock() {
        let a = resolve_track_features(&mk(1, "v1", "A", "X", 124.0, "8A", 0.72), false);
        let b = resolve_track_features(&mk(2, "v2", "B", "Y", 126.0, "9A", 0.76), false);
        let plan = plan_transition(&a, &b, true);
        assert_eq!(plan.recommended_mode, AutoMixMode::DjBassSwap);
        assert_eq!(plan.key_compat, KeyCompatibility::Adjacent);
        assert!(plan.compatibility_score >= 85);
    }
}
