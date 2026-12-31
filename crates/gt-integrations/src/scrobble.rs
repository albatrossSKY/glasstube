use std::collections::BTreeMap;
use std::sync::Arc;

use anyhow::{Result, bail};
use chrono::Utc;
use gt_core::{IntegrationConfig, LikeRating};
use gt_db::Database;
use md5::{Digest, Md5};
use serde_json::json;
use tracing::{debug, info, warn};

/// Track metadata payload passed to scrobbling services.
#[derive(Debug, Clone)]
pub struct ScrobbleTrack {
    pub artist: String,
    pub title: String,
    pub album: Option<String>,
    pub duration_secs: Option<u32>,
}

impl ScrobbleTrack {
    /// Extracts clean artist and title from a GlassTube track/subtitle pair.
    pub fn from_media(title: &str, subtitle: &str, duration_ms: u64) -> Self {
        let mut parts = subtitle.split(['•', '·']).map(str::trim);
        let artist = parts
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("Unknown Artist")
            .to_string();
        let album = parts
            .next()
            .filter(|s| !s.is_empty() && !s.contains("plays") && !s.contains("views"))
            .map(ToString::to_string);
        let duration_secs = (duration_ms >= 1000).then_some((duration_ms / 1000) as u32);
        Self {
            artist,
            title: title.trim().to_string(),
            album,
            duration_secs,
        }
    }
}

/// Computes the Last.fm API MD5 signature (`api_sig`) from sorted key/value parameters + shared secret.
pub fn compute_lastfm_sig(params: &BTreeMap<String, String>, secret: &str) -> String {
    let mut concatenated = String::new();
    for (k, v) in params {
        if k == "format" || k == "callback" {
            continue;
        }
        concatenated.push_str(k);
        concatenated.push_str(v);
    }
    concatenated.push_str(secret);
    let digest = Md5::digest(concatenated.as_bytes());
    let mut hex = String::with_capacity(32);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

/// Unified async scrobbler for Last.fm, ListenBrainz, and Maloja with SQLite offline retry queue.
#[derive(Clone)]
pub struct ScrobbleManager {
    http: reqwest::Client,
    db: Option<Arc<Database>>,
    config: IntegrationConfig,
}

impl ScrobbleManager {
    pub fn new(
        http: reqwest::Client,
        db: Option<Arc<Database>>,
        config: IntegrationConfig,
    ) -> Self {
        Self { http, db, config }
    }

    pub fn update_config(&mut self, config: IntegrationConfig) {
        self.config = config;
    }

    /// Sends "Now Playing" updates to all enabled scrobbling services.
    pub async fn update_now_playing(&self, track: &ScrobbleTrack) {
        if track.title.is_empty() || track.artist.is_empty() {
            return;
        }

        if self.lastfm_ready()
            && let Err(err) = self.lastfm_now_playing(track).await
        {
            debug!("Last.fm now playing failed: {err}");
        }

        if self.listenbrainz_ready()
            && let Err(err) = self.listenbrainz_submit(track, None).await
        {
            debug!("ListenBrainz playing_now failed: {err}");
        }
    }

    /// Submits a completed listen to all enabled services; queues failures in SQLite for offline retry.
    pub async fn scrobble(&self, track: &ScrobbleTrack, played_at_unix: i64) -> Option<String> {
        if track.title.is_empty() || track.artist.is_empty() {
            return None;
        }
        let mut notes: Vec<String> = Vec::new();

        if self.lastfm_ready() {
            match self.lastfm_scrobble(track, played_at_unix).await {
                Ok(()) => notes.push("Last.fm".into()),
                Err(err) => {
                    warn!("Last.fm scrobble failed, queuing offline: {err}");
                    self.queue_offline("lastfm", track, played_at_unix, &err.to_string())
                        .await;
                }
            }
        }

        if self.listenbrainz_ready() {
            match self.listenbrainz_submit(track, Some(played_at_unix)).await {
                Ok(()) => notes.push("ListenBrainz".into()),
                Err(err) => {
                    warn!("ListenBrainz scrobble failed, queuing offline: {err}");
                    self.queue_offline("listenbrainz", track, played_at_unix, &err.to_string())
                        .await;
                }
            }
        }

        if self.maloja_ready() {
            match self.maloja_scrobble(track, played_at_unix).await {
                Ok(()) => notes.push("Maloja".into()),
                Err(err) => {
                    warn!("Maloja scrobble failed, queuing offline: {err}");
                    self.queue_offline("maloja", track, played_at_unix, &err.to_string())
                        .await;
                }
            }
        }

        if notes.is_empty() {
            None
        } else {
            Some(format!(
                "Scrobbled '{}' to {}",
                track.title,
                notes.join(", ")
            ))
        }
    }

    /// Two-way Love/Like sync with Last.fm when the user rates a track in GlassTube.
    pub async fn sync_love(&self, track: &ScrobbleTrack, rating: LikeRating) {
        if !self.lastfm_ready() || !self.config.lastfm_love_sync {
            return;
        }
        let method = match rating {
            LikeRating::Like => "track.love",
            LikeRating::Dislike | LikeRating::Indifferent => "track.unlove",
        };
        let mut params = BTreeMap::new();
        params.insert("method".into(), method.into());
        params.insert("api_key".into(), self.config.lastfm_api_key.trim().into());
        params.insert("sk".into(), self.config.lastfm_session_key.trim().into());
        params.insert("artist".into(), track.artist.clone());
        params.insert("track".into(), track.title.clone());
        let sig = compute_lastfm_sig(&params, self.config.lastfm_api_secret.trim());
        params.insert("api_sig".into(), sig);
        params.insert("format".into(), "json".into());

        if let Err(err) = self
            .http
            .post("https://ws.audioscrobbler.com/2.0/")
            .form(&params)
            .send()
            .await
        {
            debug!("Last.fm {method} sync failed: {err}");
        } else {
            info!(method, title = %track.title, "synced Love state to Last.fm");
        }
    }

    /// Retries all queued offline scrobbles from SQLite, returning `(flushed_count, remaining_count)`.
    pub async fn flush_offline_queue(&self) -> (usize, usize) {
        let Some(db) = &self.db else {
            return (0, 0);
        };
        let pending = match db.list_pending_scrobbles(50).await {
            Ok(p) => p,
            Err(_) => return (0, 0),
        };
        let mut flushed = 0usize;
        for item in pending {
            let track = ScrobbleTrack {
                artist: item.artist.clone(),
                title: item.title.clone(),
                album: item.album.clone(),
                duration_secs: item.duration_secs,
            };
            let res = match item.service.as_str() {
                "lastfm" if self.lastfm_ready() => {
                    self.lastfm_scrobble(&track, item.played_at_unix).await
                }
                "listenbrainz" if self.listenbrainz_ready() => {
                    self.listenbrainz_submit(&track, Some(item.played_at_unix))
                        .await
                }
                "maloja" if self.maloja_ready() => {
                    self.maloja_scrobble(&track, item.played_at_unix).await
                }
                _ => continue,
            };
            match res {
                Ok(()) => {
                    let _ = db.delete_scrobble(item.id).await;
                    flushed += 1;
                }
                Err(err) => {
                    let _ = db.mark_scrobble_attempt(item.id, &err.to_string()).await;
                }
            }
        }
        let remaining = db.pending_scrobble_count().await.unwrap_or(0);
        (flushed, remaining)
    }

    async fn queue_offline(
        &self,
        service: &str,
        track: &ScrobbleTrack,
        played_at_unix: i64,
        err: &str,
    ) {
        if let Some(db) = &self.db {
            let _ = db
                .enqueue_scrobble(
                    service,
                    &track.artist,
                    &track.title,
                    track.album.as_deref(),
                    track.duration_secs,
                    played_at_unix,
                    Some(err),
                )
                .await;
        }
    }

    fn lastfm_ready(&self) -> bool {
        self.config.lastfm_enabled
            && !self.config.lastfm_api_key.trim().is_empty()
            && !self.config.lastfm_api_secret.trim().is_empty()
            && !self.config.lastfm_session_key.trim().is_empty()
    }

    fn listenbrainz_ready(&self) -> bool {
        self.config.listenbrainz_enabled && !self.config.listenbrainz_token.trim().is_empty()
    }

    fn maloja_ready(&self) -> bool {
        self.config.maloja_enabled
            && !self.config.maloja_url.trim().is_empty()
            && !self.config.maloja_api_key.trim().is_empty()
    }

    async fn lastfm_now_playing(&self, track: &ScrobbleTrack) -> Result<()> {
        let mut params = BTreeMap::new();
        params.insert("method".into(), "track.updateNowPlaying".into());
        params.insert("api_key".into(), self.config.lastfm_api_key.trim().into());
        params.insert("sk".into(), self.config.lastfm_session_key.trim().into());
        params.insert("artist".into(), track.artist.clone());
        params.insert("track".into(), track.title.clone());
        if let Some(album) = &track.album {
            params.insert("album".into(), album.clone());
        }
        if let Some(dur) = track.duration_secs {
            params.insert("duration".into(), dur.to_string());
        }
        let sig = compute_lastfm_sig(&params, self.config.lastfm_api_secret.trim());
        params.insert("api_sig".into(), sig);
        params.insert("format".into(), "json".into());

        let resp = self
            .http
            .post("https://ws.audioscrobbler.com/2.0/")
            .form(&params)
            .send()
            .await?;
        if !resp.status().is_success() {
            bail!("Last.fm HTTP {}", resp.status());
        }
        Ok(())
    }

    async fn lastfm_scrobble(&self, track: &ScrobbleTrack, timestamp: i64) -> Result<()> {
        let mut params = BTreeMap::new();
        params.insert("method".into(), "track.scrobble".into());
        params.insert("api_key".into(), self.config.lastfm_api_key.trim().into());
        params.insert("sk".into(), self.config.lastfm_session_key.trim().into());
        params.insert("artist[0]".into(), track.artist.clone());
        params.insert("track[0]".into(), track.title.clone());
        params.insert("timestamp[0]".into(), timestamp.to_string());
        if let Some(album) = &track.album {
            params.insert("album[0]".into(), album.clone());
        }
        if let Some(dur) = track.duration_secs {
            params.insert("duration[0]".into(), dur.to_string());
        }
        let sig = compute_lastfm_sig(&params, self.config.lastfm_api_secret.trim());
        params.insert("api_sig".into(), sig);
        params.insert("format".into(), "json".into());

        let resp = self
            .http
            .post("https://ws.audioscrobbler.com/2.0/")
            .form(&params)
            .send()
            .await?;
        if !resp.status().is_success() {
            bail!("Last.fm HTTP {}", resp.status());
        }
        Ok(())
    }

    async fn listenbrainz_submit(
        &self,
        track: &ScrobbleTrack,
        listened_at: Option<i64>,
    ) -> Result<()> {
        let mut metadata = json!({
            "artist_name": track.artist,
            "track_name": track.title,
            "additional_info": {
                "media_player": "GlassTube",
                "submission_client": "GlassTube",
            }
        });
        if let Some(album) = &track.album {
            metadata["release_name"] = json!(album);
        }
        if let Some(dur) = track.duration_secs {
            metadata["additional_info"]["duration"] = json!(dur);
        }

        let body = if let Some(ts) = listened_at {
            json!({
                "listen_type": "single",
                "payload": [{
                    "listened_at": ts,
                    "track_metadata": metadata,
                }]
            })
        } else {
            json!({
                "listen_type": "playing_now",
                "payload": [{
                    "track_metadata": metadata,
                }]
            })
        };

        let resp = self
            .http
            .post("https://api.listenbrainz.org/1/submit-listens")
            .header(
                "Authorization",
                format!("Token {}", self.config.listenbrainz_token.trim()),
            )
            .json(&body)
            .send()
            .await?;
        if !resp.status().is_success() {
            bail!("ListenBrainz HTTP {}", resp.status());
        }
        Ok(())
    }

    async fn maloja_scrobble(&self, track: &ScrobbleTrack, timestamp: i64) -> Result<()> {
        let base = self.config.maloja_url.trim().trim_end_matches('/');
        let url = format!("{base}/apis/mlj_1/newscrobble");
        let mut body = json!({
            "key": self.config.maloja_api_key.trim(),
            "artist": track.artist,
            "title": track.title,
            "time": timestamp.max(Utc::now().timestamp() - 86_400 * 30),
        });
        if let Some(album) = &track.album {
            body["album"] = json!(album);
        }
        if let Some(dur) = track.duration_secs {
            body["length"] = json!(dur);
        }

        let resp = self.http.post(&url).json(&body).send().await?;
        if !resp.status().is_success() {
            bail!("Maloja HTTP {}", resp.status());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lastfm_md5_signature_is_sorted_and_deterministic() {
        let mut params = BTreeMap::new();
        params.insert("track".into(), "Aruarian Dance".into());
        params.insert("artist".into(), "Nujabes".into());
        params.insert("method".into(), "track.scrobble".into());
        params.insert("format".into(), "json".into()); // ignored per Last.fm spec

        let sig1 = compute_lastfm_sig(&params, "mysecret");
        params.remove("format");
        let sig2 = compute_lastfm_sig(&params, "mysecret");
        assert_eq!(sig1, sig2);
        assert_eq!(sig1.len(), 32);
    }

    #[test]
    fn extracts_artist_and_album_from_subtitle() {
        let t =
            ScrobbleTrack::from_media("Midnight City", "M83 • Hurry Up, We're Dreaming", 243_000);
        assert_eq!(t.artist, "M83");
        assert_eq!(t.album.as_deref(), Some("Hurry Up, We're Dreaming"));
        assert_eq!(t.duration_secs, Some(243));
    }
}
