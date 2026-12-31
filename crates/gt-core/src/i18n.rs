use serde::{Deserialize, Serialize};

use crate::NavSection;

/// Supported UI display languages for GlassTube.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Language {
    #[default]
    En,
    Es,
    Fr,
    De,
    Ja,
    Ko,
    PtBr,
}

impl Language {
    pub const ALL: [Language; 7] = [
        Language::En,
        Language::Es,
        Language::Fr,
        Language::De,
        Language::Ja,
        Language::Ko,
        Language::PtBr,
    ];

    pub fn native_name(self) -> &'static str {
        match self {
            Language::En => "English",
            Language::Es => "Español",
            Language::Fr => "Français",
            Language::De => "Deutsch",
            Language::Ja => "日本語",
            Language::Ko => "한국어",
            Language::PtBr => "Português (BR)",
        }
    }

    /// Returns the localized label for a top-level navigation destination.
    pub fn nav_label(self, nav: NavSection) -> &'static str {
        match (self, nav) {
            (Language::En, NavSection::Home) => "Home",
            (Language::En, NavSection::Explore) => "Explore",
            (Language::En, NavSection::Search) => "Search",
            (Language::En, NavSection::Library) => "Library",
            (Language::En, NavSection::SoundLab) => "Sound Lab",
            (Language::En, NavSection::Visualizer) => "Visualizer",
            (Language::En, NavSection::Recap) => "Recap",
            (Language::En, NavSection::Settings) => "Settings",

            (Language::Es, NavSection::Home) => "Inicio",
            (Language::Es, NavSection::Explore) => "Explorar",
            (Language::Es, NavSection::Search) => "Buscar",
            (Language::Es, NavSection::Library) => "Biblioteca",
            (Language::Es, NavSection::SoundLab) => "Laboratorio",
            (Language::Es, NavSection::Visualizer) => "Visualizador",
            (Language::Es, NavSection::Recap) => "Resumen",
            (Language::Es, NavSection::Settings) => "Ajustes",

            (Language::Fr, NavSection::Home) => "Accueil",
            (Language::Fr, NavSection::Explore) => "Explorer",
            (Language::Fr, NavSection::Search) => "Rechercher",
            (Language::Fr, NavSection::Library) => "Bibliothèque",
            (Language::Fr, NavSection::SoundLab) => "Labo Son",
            (Language::Fr, NavSection::Visualizer) => "Visualiseur",
            (Language::Fr, NavSection::Recap) => "Bilan",
            (Language::Fr, NavSection::Settings) => "Paramètres",

            (Language::De, NavSection::Home) => "Start",
            (Language::De, NavSection::Explore) => "Entdecken",
            (Language::De, NavSection::Search) => "Suche",
            (Language::De, NavSection::Library) => "Mediathek",
            (Language::De, NavSection::SoundLab) => "Sound-Lab",
            (Language::De, NavSection::Visualizer) => "Visualizer",
            (Language::De, NavSection::Recap) => "Rückblick",
            (Language::De, NavSection::Settings) => "Einstellungen",

            (Language::Ja, NavSection::Home) => "ホーム",
            (Language::Ja, NavSection::Explore) => "探索",
            (Language::Ja, NavSection::Search) => "検索",
            (Language::Ja, NavSection::Library) => "ライブラリ",
            (Language::Ja, NavSection::SoundLab) => "サウンドラボ",
            (Language::Ja, NavSection::Visualizer) => "ビジュアライザー",
            (Language::Ja, NavSection::Recap) => "リキャップ",
            (Language::Ja, NavSection::Settings) => "設定",

            (Language::Ko, NavSection::Home) => "홈",
            (Language::Ko, NavSection::Explore) => "둘러보기",
            (Language::Ko, NavSection::Search) => "검색",
            (Language::Ko, NavSection::Library) => "보관함",
            (Language::Ko, NavSection::SoundLab) => "사운드 랩",
            (Language::Ko, NavSection::Visualizer) => "비주얼라이저",
            (Language::Ko, NavSection::Recap) => "리캡",
            (Language::Ko, NavSection::Settings) => "설정",

            (Language::PtBr, NavSection::Home) => "Início",
            (Language::PtBr, NavSection::Explore) => "Explorar",
            (Language::PtBr, NavSection::Search) => "Pesquisar",
            (Language::PtBr, NavSection::Library) => "Biblioteca",
            (Language::PtBr, NavSection::SoundLab) => "Som & DSP",
            (Language::PtBr, NavSection::Visualizer) => "Visualizador",
            (Language::PtBr, NavSection::Recap) => "Resumo",
            (Language::PtBr, NavSection::Settings) => "Configurações",
        }
    }

    pub fn str_settings_title(self) -> &'static str {
        match self {
            Language::En => "Settings",
            Language::Es => "Ajustes",
            Language::Fr => "Paramètres",
            Language::De => "Einstellungen",
            Language::Ja => "設定",
            Language::Ko => "설정",
            Language::PtBr => "Configurações",
        }
    }

    pub fn str_appearance(self) -> &'static str {
        match self {
            Language::En => "Liquid Glass Appearance & Accessibility",
            Language::Es => "Apariencia Liquid Glass y Accesibilidad",
            Language::Fr => "Apparence Liquid Glass et Accessibilité",
            Language::De => "Liquid-Glass-Design & Barrierefreiheit",
            Language::Ja => "Liquid Glass 外観とアクセシビリティ",
            Language::Ko => "Liquid Glass 테마 및 접근성",
            Language::PtBr => "Aparência Liquid Glass e Acessibilidade",
        }
    }

    pub fn str_nothing_playing(self) -> &'static str {
        match self {
            Language::En => "Nothing Playing",
            Language::Es => "Nada en reproducción",
            Language::Fr => "Aucune lecture",
            Language::De => "Keine Wiedergabe",
            Language::Ja => "再生していません",
            Language::Ko => "재생 중인 항목 없음",
            Language::PtBr => "Nada tocando",
        }
    }
}

/// Adaptive GPU Liquid-Glass rendering quality profile for discrete & integrated GPUs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GpuQualityMode {
    /// Automatically balances optical blur and power efficiency.
    #[default]
    Auto,
    /// Full optical multi-pass Liquid Glass shaders and dynamic palettes.
    FullLiquidGlass,
    /// Reduced backdrop blur density for integrated GPUs / laptops.
    Balanced,
    /// Minimal transparency & reduced motion for maximum battery life.
    Eco,
}

impl GpuQualityMode {
    pub const ALL: [GpuQualityMode; 4] = [
        GpuQualityMode::Auto,
        GpuQualityMode::FullLiquidGlass,
        GpuQualityMode::Balanced,
        GpuQualityMode::Eco,
    ];

    pub fn label(self) -> &'static str {
        match self {
            GpuQualityMode::Auto => "Auto",
            GpuQualityMode::FullLiquidGlass => "Full Liquid Glass",
            GpuQualityMode::Balanced => "Balanced (iGPU)",
            GpuQualityMode::Eco => "Eco (Low Power)",
        }
    }
}
