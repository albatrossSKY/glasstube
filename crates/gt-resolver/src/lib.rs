pub mod health;
pub mod player;
pub mod ytdlp;

use std::collections::HashMap;

use async_trait::async_trait;
use chrono::Utc;
use gt_core::{AudioQuality, AuthSession, ResolvedStream};
use parking_lot::RwLock;
use thiserror::Error;
use tracing::{debug, warn};

pub use health::{
    DEFAULT_HEALTH_PROBE_VIDEOS, classify_playback_error, format_anonymized_diagnostics,
    looks_like_audio_container, run_playback_health_check,
};
pub use player::InnerTubePlayerResolver;
pub use ytdlp::YtDlpFallbackResolver;

#[derive(Debug, Error)]
pub enum ResolverError {
    #[error("network error while resolving stream: {0}")]
    Network(#[from] reqwest::Error),

    #[error("YouTube refused playback for this track: {0}")]
    Unplayable(String),

    #[error("no directly playable audio format found for {video_id}")]
    NoPlayableFormat { video_id: String },

    #[error("fallback resolver failed: {0}")]
    FallbackFailed(String),
}

/// Pluggable trait for resolving a YouTube Music `video_id` into a direct playable `ResolvedStream`.
#[async_trait]
pub trait StreamResolver: Send + Sync {
    fn name(&self) -> &'static str;

    async fn resolve_audio(
        &self,
        video_id: &str,
        quality: AudioQuality,
        session: Option<&AuthSession>,
    ) -> Result<ResolvedStream, ResolverError>;
}

/// Resilient composite resolver with an expiry-aware cache:
/// 1. Checks cached stream URL (evicting automatically if within 5 minutes of expiry).
/// 2. Tries pure-Rust multi-client InnerTube `/player` (`ANDROID_VR` → `IOS` → `WEB_REMIX`).
/// 3. Falls back to `yt-dlp` if installed on `PATH` when YouTube enforces a new cipher/PO-Token challenge.
pub struct CompositeResolver {
    providers: Vec<Box<dyn StreamResolver>>,
    cache: RwLock<HashMap<(String, AudioQuality), ResolvedStream>>,
}

impl CompositeResolver {
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            providers: vec![
                Box::new(InnerTubePlayerResolver::new(http)),
                Box::new(YtDlpFallbackResolver),
            ],
            cache: RwLock::new(HashMap::new()),
        }
    }

    /// Resolves a playable audio stream, refreshing automatically if a cached URL is near expiry.
    pub async fn resolve(
        &self,
        video_id: &str,
        quality: AudioQuality,
        session: Option<&AuthSession>,
        force_refresh: bool,
    ) -> Result<ResolvedStream, ResolverError> {
        let key = (video_id.to_string(), quality);
        let now = Utc::now().timestamp();

        if !force_refresh
            && let Some(cached) = self.cache.read().get(&key).cloned()
            && !cached.is_near_expiry(now)
        {
            debug!(video_id, source = %cached.resolver_source, "using cached stream URL");
            return Ok(cached);
        }

        let mut primary_err: Option<ResolverError> = None;
        let mut last_err = ResolverError::NoPlayableFormat {
            video_id: video_id.to_string(),
        };

        for provider in &self.providers {
            match provider.resolve_audio(video_id, quality, session).await {
                Ok(stream) => {
                    debug!(
                        video_id,
                        provider = provider.name(),
                        codec = ?stream.codec,
                        itag = stream.itag,
                        bitrate = stream.bitrate_bps,
                        "resolved playable audio stream"
                    );
                    self.cache.write().insert(key, stream.clone());
                    return Ok(stream);
                }
                Err(err) => {
                    warn!(
                        video_id,
                        provider = provider.name(),
                        error = %err,
                        "stream resolver strategy failed; trying next fallback"
                    );
                    if primary_err.is_none() {
                        primary_err = Some(err);
                    } else {
                        last_err = err;
                    }
                }
            }
        }

        // Preserve the real primary InnerTube error whenever fallback failed solely because
        // `yt-dlp` is not installed on PATH, so diagnostics report the true YouTube response.
        if let Some(first) = primary_err {
            if matches!(&last_err, ResolverError::FallbackFailed(msg) if msg.contains("not available on PATH"))
            {
                return Err(first);
            }
            return Err(ResolverError::Unplayable(format!(
                "{first} (fallback also failed: {last_err})"
            )));
        }

        Err(last_err)
    }

    /// Invalidates any cached URLs (e.g., on account switch or 403 retry).
    pub fn invalidate(&self, video_id: &str) {
        self.cache.write().retain(|(vid, _), _| vid != video_id);
    }

    pub fn clear_cache(&self) {
        self.cache.write().clear();
    }
}
