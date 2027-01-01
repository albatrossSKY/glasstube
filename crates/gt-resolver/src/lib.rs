pub mod health;
pub mod player;
pub mod ytdlp;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use chrono::Utc;
use gt_core::{AudioQuality, AuthSession, ResolvedStream};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing::{debug, warn};

pub use health::{
    DEFAULT_HEALTH_PROBE_VIDEOS, classify_playback_error, format_anonymized_diagnostics,
    looks_like_audio_container, run_playback_health_check,
};
pub use player::{ClientHealthSnapshot, InnerTubePlayerResolver, matching_user_agent};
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

/// Aggregated resolver health & cache telemetry for diagnostics dashboards.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolverDiagnosticsSnapshot {
    pub cached_entries: usize,
    pub cache_hits: u64,
    pub cache_misses: u64,
    pub visitor_data_present: bool,
    pub clients: Vec<ClientHealthSnapshot>,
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
/// 2. Tries pure-Rust multi-client InnerTube `/player`
///    (`IOS_PRODUCER` → `ANDROID_VR` → `TV_EMBED` → `ANDROID_MUSIC` → `IOS` → `WEB_REMIX`)
///    with `visitorData` caching and adaptive per-client cooldowns.
/// 3. Falls back to `yt-dlp` if installed on `PATH` when YouTube enforces a new cipher/PO-Token challenge.
pub struct CompositeResolver {
    innertube: Arc<InnerTubePlayerResolver>,
    fallbacks: Vec<Box<dyn StreamResolver>>,
    cache: RwLock<HashMap<(String, AudioQuality), ResolvedStream>>,
    cache_hits: AtomicU64,
    cache_misses: AtomicU64,
}

impl CompositeResolver {
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            innertube: Arc::new(InnerTubePlayerResolver::new(http)),
            fallbacks: vec![Box::new(YtDlpFallbackResolver)],
            cache: RwLock::new(HashMap::new()),
            cache_hits: AtomicU64::new(0),
            cache_misses: AtomicU64::new(0),
        }
    }

    /// Creates a composite resolver using a custom `InnerTubePlayerResolver` (e.g. mock HTTP tests).
    pub fn with_innertube(innertube: InnerTubePlayerResolver) -> Self {
        Self {
            innertube: Arc::new(innertube),
            fallbacks: vec![Box::new(YtDlpFallbackResolver)],
            cache: RwLock::new(HashMap::new()),
            cache_hits: AtomicU64::new(0),
            cache_misses: AtomicU64::new(0),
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
            self.cache_hits.fetch_add(1, Ordering::Relaxed);
            debug!(video_id, source = %cached.resolver_source, "using cached stream URL");
            return Ok(cached);
        }

        self.cache_misses.fetch_add(1, Ordering::Relaxed);

        let primary_err = match self
            .innertube
            .resolve_audio(video_id, quality, session)
            .await
        {
            Ok(stream) => {
                debug!(
                    video_id,
                    provider = self.innertube.name(),
                    source = %stream.resolver_source,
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
                    provider = self.innertube.name(),
                    error = %err,
                    "primary stream resolver failed; trying fallbacks"
                );
                err
            }
        };

        let mut last_fallback_err: Option<ResolverError> = None;
        for provider in &self.fallbacks {
            match provider.resolve_audio(video_id, quality, session).await {
                Ok(stream) => {
                    debug!(
                        video_id,
                        provider = provider.name(),
                        codec = ?stream.codec,
                        itag = stream.itag,
                        bitrate = stream.bitrate_bps,
                        "resolved playable audio stream via fallback"
                    );
                    self.cache.write().insert(key, stream.clone());
                    return Ok(stream);
                }
                Err(err) => {
                    warn!(
                        video_id,
                        provider = provider.name(),
                        error = %err,
                        "fallback stream resolver failed"
                    );
                    last_fallback_err = Some(err);
                }
            }
        }

        // Preserve the real primary InnerTube error whenever fallback failed solely because
        // `yt-dlp` is not installed on PATH, so diagnostics report the true YouTube response.
        if let Some(fb) = last_fallback_err {
            if matches!(&fb, ResolverError::FallbackFailed(msg) if msg.contains("not available on PATH"))
            {
                return Err(primary_err);
            }
            return Err(ResolverError::Unplayable(format!(
                "{primary_err} (fallback also failed: {fb})"
            )));
        }

        Err(primary_err)
    }

    /// Invalidates cached URLs for `video_id` and places `resolver_source` in cooldown so an
    /// immediate retry switches to the next healthy InnerTube client profile.
    pub fn report_stream_failure(&self, video_id: &str, resolver_source: &str, reason: &str) {
        self.invalidate(video_id);
        self.innertube
            .record_stream_edge_failure(resolver_source, reason);
    }

    /// Returns a snapshot of resolver cache & per-client health metrics.
    pub fn diagnostics_snapshot(&self) -> ResolverDiagnosticsSnapshot {
        ResolverDiagnosticsSnapshot {
            cached_entries: self.cache.read().len(),
            cache_hits: self.cache_hits.load(Ordering::Relaxed),
            cache_misses: self.cache_misses.load(Ordering::Relaxed),
            visitor_data_present: self.innertube.cached_visitor_data().is_some(),
            clients: self.innertube.client_health_snapshots(),
        }
    }

    /// Invalidates any cached URLs (e.g., on account switch or 403 retry).
    pub fn invalidate(&self, video_id: &str) {
        self.cache.write().retain(|(vid, _), _| vid != video_id);
    }

    pub fn clear_cache(&self) {
        self.cache.write().clear();
    }
}
