pub mod palette;

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use gt_core::ArtworkPayload;
use image::imageops::FilterType;
use parking_lot::RwLock;
use sha2::{Digest, Sha256};

pub use palette::extract_palette;

const MAX_MEMORY_ENTRIES: usize = 192;

/// Rewrites YouTube Music / Google CDN artwork URLs to request crisp high-resolution covers
/// instead of tiny `w60-h60` / `w120-h120` list thumbnails.
pub fn upgrade_artwork_url(url: &str, max_dim: u32) -> String {
    let target = if max_dim >= 600 { 1200 } else { 480 };

    // Google image CDN (`lh3.googleusercontent.com`, `yt3.ggpht.com`, `lh3.ggpht.com`):
    // replace trailing `=w120-h120-l90-rj` or `=s120-...` sizing directive.
    if url.contains("googleusercontent.com/") || url.contains("ggpht.com/") {
        if let Some(eq_idx) = url.rfind('=') {
            let suffix = &url[eq_idx + 1..];
            if suffix.starts_with('w') || suffix.starts_with('s') {
                return format!("{}=w{target}-h{target}-l90-rj", &url[..eq_idx]);
            }
        }
        return format!("{url}=w{target}-h{target}-l90-rj");
    }

    // YouTube video thumbnails (`i.ytimg.com/vi/<id>/...`): prefer higher resolution.
    if url.contains("i.ytimg.com/vi/") {
        let base_no_q = url.split('?').next().unwrap_or(url);
        if max_dim >= 600 {
            for low in ["/hqdefault.jpg", "/mqdefault.jpg", "/default.jpg"] {
                if let Some(prefix) = base_no_q.strip_suffix(low) {
                    return format!("{prefix}/sddefault.jpg");
                }
            }
        } else if let Some(prefix) = base_no_q.strip_suffix("/default.jpg") {
            return format!("{prefix}/hqdefault.jpg");
        }
    }

    url.to_string()
}

/// Async artwork downloader, decoder, resizer, and disk + memory cache.
#[derive(Debug)]
pub struct ArtworkCache {
    http: reqwest::Client,
    cache_dir: PathBuf,
    memory: RwLock<HashMap<String, ArtworkPayload>>,
}

impl ArtworkCache {
    pub fn new(http: reqwest::Client, cache_dir: PathBuf) -> Self {
        let _ = fs::create_dir_all(&cache_dir);
        Self {
            http,
            cache_dir,
            memory: RwLock::new(HashMap::new()),
        }
    }

    /// Returns decoded RGBA artwork + extracted dominant palette from memory, disk cache, or network.
    pub async fn fetch(&self, url: &str, max_dim: u32) -> Result<ArtworkPayload> {
        let cache_key = format!("{url}@{max_dim}");
        if let Some(hit) = self.memory.read().get(&cache_key).cloned() {
            return Ok(hit);
        }

        let fetch_url = upgrade_artwork_url(url, max_dim);
        let disk_path = self.disk_path_for(&fetch_url);
        let bytes = if disk_path.exists() {
            tokio::fs::read(&disk_path)
                .await
                .with_context(|| format!("failed reading cached artwork {}", disk_path.display()))?
        } else {
            let downloaded = match self.download_bytes(&fetch_url).await {
                Ok(b) => b,
                Err(_) if fetch_url != url => {
                    // Graceful fallback to original URL if upgraded variant (e.g. sddefault.jpg) 404s.
                    self.download_bytes(url).await?
                }
                Err(err) => return Err(err),
            };
            if let Some(parent) = disk_path.parent() {
                let _ = tokio::fs::create_dir_all(parent).await;
            }
            let _ = tokio::fs::write(&disk_path, &downloaded).await;
            downloaded
        };

        let url_owned = url.to_string();
        let payload =
            tokio::task::spawn_blocking(move || decode_and_resize(&url_owned, &bytes, max_dim))
                .await
                .context("artwork decode task panicked")??;

        {
            let mut mem = self.memory.write();
            if mem.len() >= MAX_MEMORY_ENTRIES {
                let keys: Vec<String> = mem.keys().take(MAX_MEMORY_ENTRIES / 2).cloned().collect();
                for k in keys {
                    mem.remove(&k);
                }
            }
            mem.insert(cache_key, payload.clone());
        }

        Ok(payload)
    }

    async fn download_bytes(&self, url: &str) -> Result<Vec<u8>> {
        let resp = self
            .http
            .get(url)
            .send()
            .await
            .with_context(|| format!("artwork request failed for {url}"))?;
        let status = resp.status();
        if !status.is_success() {
            anyhow::bail!("artwork HTTP {status} for {url}");
        }
        Ok(resp.bytes().await?.to_vec())
    }

    fn disk_path_for(&self, url: &str) -> PathBuf {
        let mut hasher = Sha256::new();
        hasher.update(url.as_bytes());
        let digest = hasher.finalize();
        let mut hex = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{b:02x}");
        }
        self.cache_dir.join(format!("{hex}.img"))
    }
}

fn decode_and_resize(url: &str, bytes: &[u8], max_dim: u32) -> Result<ArtworkPayload> {
    let img = image::load_from_memory(bytes)
        .with_context(|| format!("failed decoding artwork image for {url}"))?;
    let resized = if img.width() > max_dim || img.height() > max_dim {
        img.resize(max_dim, max_dim, FilterType::Triangle)
    } else {
        img
    };
    let rgba_img = resized.to_rgba8();
    let (width, height) = rgba_img.dimensions();
    let rgba = rgba_img.into_raw();
    let palette = extract_palette(&rgba, width, height);

    Ok(ArtworkPayload {
        url: url.to_string(),
        width,
        height,
        rgba,
        palette,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrades_google_and_ytimg_artwork_urls() {
        let low = "https://lh3.googleusercontent.com/abc123=w120-h120-l90-rj";
        assert_eq!(
            upgrade_artwork_url(low, 1024),
            "https://lh3.googleusercontent.com/abc123=w1200-h1200-l90-rj"
        );
        assert_eq!(
            upgrade_artwork_url(low, 320),
            "https://lh3.googleusercontent.com/abc123=w480-h480-l90-rj"
        );
        assert_eq!(
            upgrade_artwork_url("https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg", 1024),
            "https://i.ytimg.com/vi/dQw4w9WgXcQ/sddefault.jpg"
        );
    }
}
