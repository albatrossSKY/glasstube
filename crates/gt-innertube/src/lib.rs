pub mod client;
pub mod discovery;
pub mod importer;
pub mod next;
pub mod parser;
pub mod radar;

use thiserror::Error;

pub use client::InnerTubeClient;
pub use discovery::{build_discovery_hub, explore_genre_catalog};
pub use importer::resolve_playlist_import;
pub use radar::build_release_radar;

#[derive(Debug, Error)]
pub enum InnerTubeError {
    #[error("this action requires signing in to YouTube Music")]
    AuthRequired,

    #[error("authentication header error: {0}")]
    Auth(#[from] gt_auth::AuthError),

    #[error("network request failed: {0}")]
    Network(#[from] reqwest::Error),

    #[error("YouTube Music returned HTTP {status}: {detail}")]
    ApiHttp { status: u16, detail: String },

    #[error("unexpected response format from YouTube Music: {0}")]
    Parse(String),
}
