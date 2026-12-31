use serde::{Deserialize, Serialize};

/// Primary top-level navigation destinations in GlassTube.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NavSection {
    #[default]
    Home,
    Explore,
    Search,
    Library,
    SoundLab,
    Recap,
    Settings,
}

impl NavSection {
    pub const ALL: [NavSection; 7] = [
        NavSection::Home,
        NavSection::Explore,
        NavSection::Search,
        NavSection::Library,
        NavSection::SoundLab,
        NavSection::Recap,
        NavSection::Settings,
    ];

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&s| s == self).unwrap_or(0)
    }

    pub fn from_index(idx: usize) -> Self {
        Self::ALL.get(idx).copied().unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            NavSection::Home => "Home",
            NavSection::Explore => "Explore",
            NavSection::Search => "Search",
            NavSection::Library => "Library",
            NavSection::SoundLab => "Sound Lab",
            NavSection::Recap => "Recap",
            NavSection::Settings => "Settings",
        }
    }
}
