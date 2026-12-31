use gt_core::{EqPreset, FilterKind, ParametricBand};

#[derive(Debug, Clone, Copy)]
pub struct GraphicEqPreset {
    pub name: &'static str,
    pub gains: [f32; 10],
}

/// 22 studio-tuned 10-band Graphic Equalizer presets (31 Hz → 16 kHz).
pub const STUDIO_GRAPHIC_PRESETS: [GraphicEqPreset; 22] = [
    GraphicEqPreset {
        name: "Flat",
        gains: [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    },
    GraphicEqPreset {
        name: "Acoustic",
        gains: [4.5, 4.0, 3.0, 1.0, 1.5, 1.5, 3.0, 3.5, 3.0, 1.5],
    },
    GraphicEqPreset {
        name: "Bass Booster",
        gains: [6.0, 5.0, 4.0, 2.5, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    },
    GraphicEqPreset {
        name: "Bass Reducer",
        gains: [-5.5, -4.5, -3.5, -2.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    },
    GraphicEqPreset {
        name: "Classical",
        gains: [4.0, 3.5, 2.5, 1.5, -1.0, -1.0, 0.0, 2.0, 3.0, 3.5],
    },
    GraphicEqPreset {
        name: "Dance",
        gains: [3.5, 5.5, 4.0, 0.0, 1.5, 3.0, 4.0, 3.5, 3.0, 0.5],
    },
    GraphicEqPreset {
        name: "Deep",
        gains: [4.5, 3.5, 1.5, 1.0, 2.5, 2.0, 1.0, -1.5, -3.0, -4.0],
    },
    GraphicEqPreset {
        name: "Electronic",
        gains: [4.5, 4.0, 1.5, 0.0, -1.5, 2.0, 1.0, 1.5, 4.0, 4.5],
    },
    GraphicEqPreset {
        name: "Hip-Hop",
        gains: [5.0, 4.5, 1.5, 2.5, -1.0, -1.0, 1.5, -0.5, 2.0, 3.0],
    },
    GraphicEqPreset {
        name: "Jazz",
        gains: [3.5, 2.5, 1.0, 1.5, -1.5, -1.5, 0.0, 1.5, 2.5, 3.5],
    },
    GraphicEqPreset {
        name: "Latin",
        gains: [4.0, 2.5, 0.0, 0.0, -1.5, -1.5, -1.5, 0.0, 2.5, 4.0],
    },
    GraphicEqPreset {
        name: "Loudness",
        gains: [5.5, 4.0, 0.0, 0.0, -2.0, 0.0, -1.0, -4.0, 4.5, 1.0],
    },
    GraphicEqPreset {
        name: "Lounge",
        gains: [-3.0, -1.5, -0.5, 1.0, 3.5, 2.0, 0.0, -1.5, 2.0, 1.0],
    },
    GraphicEqPreset {
        name: "Piano",
        gains: [2.5, 1.5, 0.0, 2.0, 2.5, 1.5, 3.0, 4.0, 2.5, 3.0],
    },
    GraphicEqPreset {
        name: "Pop",
        gains: [-1.5, -1.0, 0.0, 2.0, 4.0, 4.0, 2.0, 0.0, -1.0, -1.5],
    },
    GraphicEqPreset {
        name: "R&B",
        gains: [3.0, 6.0, 5.0, 1.5, -2.0, -1.5, 2.0, 2.5, 3.0, 3.5],
    },
    GraphicEqPreset {
        name: "Rock",
        gains: [4.5, 3.5, 2.5, 1.0, -0.5, -1.0, 0.5, 2.0, 3.5, 4.0],
    },
    GraphicEqPreset {
        name: "Small Speakers",
        gains: [5.0, 4.0, 3.0, 2.0, 1.0, 0.0, -1.0, -2.0, -3.0, -3.5],
    },
    GraphicEqPreset {
        name: "Spoken Word",
        gains: [-3.5, -1.5, 0.0, 1.0, 3.5, 4.5, 4.0, 2.0, 0.0, -2.5],
    },
    GraphicEqPreset {
        name: "Treble Booster",
        gains: [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2.5, 3.5, 4.5, 5.5],
    },
    GraphicEqPreset {
        name: "Treble Reducer",
        gains: [0.0, 0.0, 0.0, 0.0, 0.0, -1.0, -2.5, -3.5, -4.5, -5.5],
    },
    GraphicEqPreset {
        name: "Vocal Booster",
        gains: [-1.5, -2.5, -2.0, 1.0, 3.5, 3.5, 3.0, 1.5, 0.0, -1.5],
    },
];

/// Built-in Harman-target headphone / IEM correction entry.
#[derive(Debug, Clone)]
pub struct AutoEqProfile {
    pub model: &'static str,
    pub category: &'static str,
    pub preset: EqPreset,
}

fn band(kind: FilterKind, freq_hz: f32, gain_db: f32, q: f32) -> ParametricBand {
    ParametricBand {
        enabled: true,
        kind,
        freq_hz,
        gain_db,
        q,
    }
}

/// Built-in searchable AutoEq headphone & IEM database targeting Harman Over-Ear / In-Ear curves.
pub fn auto_eq_database() -> Vec<AutoEqProfile> {
    use FilterKind::{HighShelf, LowShelf, Peaking};
    vec![
        AutoEqProfile {
            model: "Sennheiser HD 650",
            category: "Open-Back Over-Ear",
            preset: EqPreset {
                name: "AutoEq: Sennheiser HD 650".into(),
                preamp_db: -6.2,
                bands: vec![
                    band(LowShelf, 105.0, 5.8, 0.71),
                    band(Peaking, 210.0, -2.2, 0.85),
                    band(Peaking, 1450.0, -1.4, 2.2),
                    band(Peaking, 3600.0, 1.8, 2.5),
                    band(HighShelf, 10000.0, 2.0, 0.71),
                ],
            },
        },
        AutoEqProfile {
            model: "Sennheiser HD 600",
            category: "Open-Back Over-Ear",
            preset: EqPreset {
                name: "AutoEq: Sennheiser HD 600".into(),
                preamp_db: -6.5,
                bands: vec![
                    band(LowShelf, 105.0, 6.2, 0.71),
                    band(Peaking, 185.0, -1.8, 0.90),
                    band(Peaking, 3200.0, -1.8, 2.6),
                    band(HighShelf, 10000.0, 1.6, 0.71),
                ],
            },
        },
        AutoEqProfile {
            model: "Sennheiser HD 800S",
            category: "Reference Open-Back",
            preset: EqPreset {
                name: "AutoEq: Sennheiser HD 800S".into(),
                preamp_db: -6.4,
                bands: vec![
                    band(LowShelf, 105.0, 6.0, 0.71),
                    band(Peaking, 2100.0, 2.8, 1.8),
                    band(Peaking, 5800.0, -4.5, 3.2),
                    band(HighShelf, 10000.0, -1.5, 0.71),
                ],
            },
        },
        AutoEqProfile {
            model: "Sony WH-1000XM5",
            category: "Wireless ANC",
            preset: EqPreset {
                name: "AutoEq: Sony WH-1000XM5".into(),
                preamp_db: -4.0,
                bands: vec![
                    band(LowShelf, 105.0, -3.5, 0.71),
                    band(Peaking, 220.0, -3.2, 1.0),
                    band(Peaking, 1800.0, 2.5, 1.5),
                    band(Peaking, 4400.0, 3.8, 2.4),
                    band(HighShelf, 10000.0, 2.2, 0.71),
                ],
            },
        },
        AutoEqProfile {
            model: "Sony WH-1000XM4",
            category: "Wireless ANC",
            preset: EqPreset {
                name: "AutoEq: Sony WH-1000XM4".into(),
                preamp_db: -4.5,
                bands: vec![
                    band(LowShelf, 105.0, -4.2, 0.71),
                    band(Peaking, 200.0, -4.0, 0.9),
                    band(Peaking, 2600.0, 4.2, 1.9),
                    band(HighShelf, 9000.0, 2.5, 0.71),
                ],
            },
        },
        AutoEqProfile {
            model: "Apple AirPods Pro 2",
            category: "True Wireless IEM",
            preset: EqPreset {
                name: "AutoEq: Apple AirPods Pro 2".into(),
                preamp_db: -2.4,
                bands: vec![
                    band(LowShelf, 105.0, 1.2, 0.71),
                    band(Peaking, 260.0, -1.6, 1.1),
                    band(Peaking, 3100.0, 1.5, 2.1),
                    band(Peaking, 6500.0, 2.0, 2.8),
                ],
            },
        },
        AutoEqProfile {
            model: "Apple AirPods Max",
            category: "Wireless ANC",
            preset: EqPreset {
                name: "AutoEq: Apple AirPods Max".into(),
                preamp_db: -4.8,
                bands: vec![
                    band(LowShelf, 105.0, -1.0, 0.71),
                    band(Peaking, 240.0, -2.0, 1.0),
                    band(Peaking, 3800.0, 4.5, 2.2),
                    band(HighShelf, 9500.0, 2.0, 0.71),
                ],
            },
        },
        AutoEqProfile {
            model: "Beyerdynamic DT 770 Pro (80 Ohm)",
            category: "Studio Closed-Back",
            preset: EqPreset {
                name: "AutoEq: Beyerdynamic DT 770 Pro".into(),
                preamp_db: -4.5,
                bands: vec![
                    band(LowShelf, 105.0, 2.0, 0.71),
                    band(Peaking, 210.0, 3.4, 2.0),
                    band(Peaking, 3800.0, 3.2, 2.2),
                    band(Peaking, 8400.0, -5.8, 4.0),
                ],
            },
        },
        AutoEqProfile {
            model: "Beyerdynamic DT 990 Pro",
            category: "Studio Open-Back",
            preset: EqPreset {
                name: "AutoEq: Beyerdynamic DT 990 Pro".into(),
                preamp_db: -5.2,
                bands: vec![
                    band(LowShelf, 105.0, 4.2, 0.71),
                    band(Peaking, 190.0, -3.5, 0.85),
                    band(Peaking, 8500.0, -7.2, 3.6),
                ],
            },
        },
        AutoEqProfile {
            model: "Audio-Technica ATH-M50x",
            category: "Studio Closed-Back",
            preset: EqPreset {
                name: "AutoEq: ATH-M50x".into(),
                preamp_db: -3.8,
                bands: vec![
                    band(LowShelf, 105.0, -1.8, 0.71),
                    band(Peaking, 260.0, -2.5, 1.2),
                    band(Peaking, 1800.0, 2.4, 1.7),
                    band(Peaking, 4600.0, -2.2, 3.0),
                ],
            },
        },
        AutoEqProfile {
            model: "HiFiMAN Sundara",
            category: "Planar Open-Back",
            preset: EqPreset {
                name: "AutoEq: HiFiMAN Sundara".into(),
                preamp_db: -5.8,
                bands: vec![
                    band(LowShelf, 105.0, 5.5, 0.71),
                    band(Peaking, 2000.0, 2.6, 2.0),
                    band(Peaking, 5900.0, -2.8, 3.2),
                    band(HighShelf, 10000.0, -1.8, 0.71),
                ],
            },
        },
        AutoEqProfile {
            model: "Moondrop Blessing 3",
            category: "Hybrid IEM",
            preset: EqPreset {
                name: "AutoEq: Moondrop Blessing 3".into(),
                preamp_db: -3.4,
                bands: vec![
                    band(LowShelf, 105.0, 3.0, 0.71),
                    band(Peaking, 2800.0, -1.4, 2.2),
                    band(Peaking, 6200.0, -1.8, 3.0),
                ],
            },
        },
        AutoEqProfile {
            model: "Truthear x Crinacle Zero:RED",
            category: "Dual-Dynamic IEM",
            preset: EqPreset {
                name: "AutoEq: Truthear Zero RED".into(),
                preamp_db: -2.2,
                bands: vec![
                    band(LowShelf, 105.0, 1.8, 0.71),
                    band(Peaking, 2600.0, 1.2, 1.9),
                    band(HighShelf, 10000.0, 1.4, 0.71),
                ],
            },
        },
        AutoEqProfile {
            model: "AKG K371",
            category: "Harman Closed-Back",
            preset: EqPreset {
                name: "AutoEq: AKG K371".into(),
                preamp_db: -2.6,
                bands: vec![
                    band(Peaking, 160.0, -1.4, 1.2),
                    band(Peaking, 4000.0, 2.4, 2.4),
                    band(HighShelf, 10000.0, 1.2, 0.71),
                ],
            },
        },
        AutoEqProfile {
            model: "Koss Porta Pro",
            category: "Classic On-Ear",
            preset: EqPreset {
                name: "AutoEq: Koss Porta Pro".into(),
                preamp_db: -5.4,
                bands: vec![
                    band(Peaking, 140.0, -4.5, 0.75),
                    band(Peaking, 2500.0, 3.8, 1.5),
                    band(HighShelf, 8000.0, 4.8, 0.71),
                ],
            },
        },
        AutoEqProfile {
            model: "Philips SHP9500",
            category: "Open-Back Over-Ear",
            preset: EqPreset {
                name: "AutoEq: Philips SHP9500".into(),
                preamp_db: -6.8,
                bands: vec![
                    band(LowShelf, 105.0, 6.5, 0.71),
                    band(Peaking, 5600.0, -3.6, 3.2),
                    band(HighShelf, 10000.0, -2.0, 0.71),
                ],
            },
        },
    ]
}

/// Case-insensitive substring search over the built-in AutoEq database.
pub fn search_auto_eq(query: &str) -> Vec<AutoEqProfile> {
    let q = query.trim().to_ascii_lowercase();
    let db = auto_eq_database();
    if q.is_empty() {
        return db;
    }
    db.into_iter()
        .filter(|p| {
            p.model.to_ascii_lowercase().contains(&q)
                || p.category.to_ascii_lowercase().contains(&q)
        })
        .collect()
}
