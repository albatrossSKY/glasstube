use gt_core::{EqPreset, FilterKind, ParametricBand};

/// Parses Equalizer APO, Peace, and AutoEq `.txt` parametric EQ profiles:
///
/// ```text
/// Preamp: -6.2 dB
/// Filter 1: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.71
/// Filter 2: ON PK Fc 1450 Hz Gain -2.1 dB Q 2.4
/// ```
pub fn parse_apo_profile(name: &str, text: &str) -> Result<EqPreset, String> {
    let mut preamp_db = 0.0f32;
    let mut bands = Vec::new();

    for raw_line in text.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }

        if let Some(rest) = line
            .strip_prefix("Preamp:")
            .or_else(|| line.strip_prefix("preamp:"))
        {
            if let Some(val) = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<f32>().ok())
            {
                preamp_db = val.clamp(-18.0, 12.0);
            }
            continue;
        }

        if line.starts_with("Filter") || line.starts_with("filter") {
            let Some((_, body)) = line.split_once(':') else {
                continue;
            };
            let tokens: Vec<&str> = body.split_whitespace().collect();
            if tokens.len() < 4 {
                continue;
            }
            let enabled = !tokens[0].eq_ignore_ascii_case("OFF");
            let kind = match tokens[1].to_ascii_uppercase().as_str() {
                "PK" | "PEQ" | "PEAKING" => FilterKind::Peaking,
                "LSC" | "LS" | "LOWSHELF" => FilterKind::LowShelf,
                "HSC" | "HS" | "HIGHSHELF" => FilterKind::HighShelf,
                "LP" | "LPQ" | "LOWPASS" => FilterKind::LowPass,
                "HP" | "HPQ" | "HIGHPASS" => FilterKind::HighPass,
                "NONE" => continue,
                _ => FilterKind::Peaking,
            };

            let mut freq_hz = 1000.0f32;
            let mut gain_db = 0.0f32;
            let mut q = 1.41f32;

            let mut i = 2;
            while i + 1 < tokens.len() {
                match tokens[i].to_ascii_lowercase().as_str() {
                    "fc" => {
                        if let Ok(v) = tokens[i + 1].parse::<f32>() {
                            freq_hz = v.clamp(20.0, 20_000.0);
                        }
                        i += 2;
                    }
                    "gain" => {
                        if let Ok(v) = tokens[i + 1].parse::<f32>() {
                            gain_db = v.clamp(-18.0, 18.0);
                        }
                        i += 2;
                    }
                    "q" => {
                        if let Ok(v) = tokens[i + 1].parse::<f32>() {
                            q = v.clamp(0.1, 18.0);
                        }
                        i += 2;
                    }
                    _ => i += 1,
                }
            }

            if bands.len() < 24 {
                bands.push(ParametricBand {
                    enabled,
                    kind,
                    freq_hz,
                    gain_db,
                    q,
                });
            }
        }
    }

    if bands.is_empty() {
        return Err("no valid Equalizer APO `Filter` lines found in input".into());
    }

    Ok(EqPreset {
        name: name.trim().to_string(),
        preamp_db,
        bands,
    })
}

/// Exports a Parametric EQ preset into standard Equalizer APO / Peace `.txt` format.
pub fn export_apo_profile(preset: &EqPreset) -> String {
    let mut out = format!("Preamp: {:.1} dB\n", preset.preamp_db);
    for (idx, band) in preset.bands.iter().enumerate() {
        let state = if band.enabled { "ON" } else { "OFF" };
        out.push_str(&format!(
            "Filter {}: {} {} Fc {:.0} Hz Gain {:.1} dB Q {:.2}\n",
            idx + 1,
            state,
            band.kind.label(),
            band.freq_hz,
            band.gain_db,
            band.q
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_exports_autoeq_apo_profile() {
        let input = "\
# AutoEq Sennheiser HD 650
Preamp: -6.4 dB
Filter 1: ON LSC Fc 105 Hz Gain 5.8 dB Q 0.71
Filter 2: ON PK Fc 240 Hz Gain -2.3 dB Q 0.90
Filter 3: OFF HSC Fc 10000 Hz Gain 2.0 dB Q 0.70
";
        let preset = parse_apo_profile("HD 650", input).expect("parse APO");
        assert!((preset.preamp_db - (-6.4)).abs() < 0.01);
        assert_eq!(preset.bands.len(), 3);
        assert_eq!(preset.bands[0].kind, FilterKind::LowShelf);
        assert_eq!(preset.bands[0].freq_hz, 105.0);
        assert!(!preset.bands[2].enabled);

        let exported = export_apo_profile(&preset);
        let reparsed = parse_apo_profile("HD 650", &exported).expect("reparse APO");
        assert_eq!(reparsed.bands.len(), 3);
    }
}
