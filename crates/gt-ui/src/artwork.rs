use std::collections::{HashMap, HashSet};
use std::sync::mpsc::Sender;

use gt_core::{AppCommand, ArtworkPayload, DynamicPalette};
use rust_glass::prelude::*;

const MAX_GPU_TEXTURES: usize = 256;
const HIGH_RES_THRESHOLD_PX: u32 = 560;
const MAX_FETCH_RETRIES: u8 = 2;

struct TextureEntry {
    image_id: ImageId,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    palette: DynamicPalette,
}

impl TextureEntry {
    fn is_high_res(&self) -> bool {
        self.width >= HIGH_RES_THRESHOLD_PX || self.height >= HIGH_RES_THRESHOLD_PX
    }
}

/// Manages `rust-glass` GPU image uploads, deduplicates background fetches,
/// seamlessly upgrades thumbnails to crisp high-res covers when requested,
/// and recovers cleanly from graphics device resets (`App::images_lost`).
#[derive(Default)]
pub struct ArtworkRegistry {
    textures: HashMap<String, TextureEntry>,
    order: Vec<String>,
    pending_low: HashSet<String>,
    pending_high: HashSet<String>,
    fail_counts: HashMap<String, u8>,
}

impl ArtworkRegistry {
    /// Uploads newly decoded RGBA pixels to `rust-glass` and stores its extracted color palette.
    /// Never downgrades an already-loaded high-res texture if a slower thumbnail arrives later.
    pub fn insert(&mut self, ctx: &mut Context, payload: ArtworkPayload) -> DynamicPalette {
        let incoming_hi =
            payload.width >= HIGH_RES_THRESHOLD_PX || payload.height >= HIGH_RES_THRESHOLD_PX;
        self.pending_low.remove(&payload.url);
        self.fail_counts.remove(&payload.url);
        if incoming_hi {
            self.pending_high.remove(&payload.url);
        }

        if let Some(existing) = self.textures.get(&payload.url)
            && existing.is_high_res()
            && !incoming_hi
        {
            return existing.palette;
        }

        if let Some(existing) = self.textures.remove(&payload.url) {
            ctx.remove_image(existing.image_id);
        }

        // Evict oldest GPU textures if we hit the cap to keep VRAM/RAM bounded.
        while self.textures.len() >= MAX_GPU_TEXTURES {
            if let Some(oldest_url) = self.order.first().cloned() {
                self.order.remove(0);
                if let Some(old) = self.textures.remove(&oldest_url) {
                    ctx.remove_image(old.image_id);
                }
            } else {
                break;
            }
        }

        let image_id = ctx.add_image(payload.width, payload.height, payload.rgba.clone());
        let palette = payload.palette;
        self.order.retain(|u| u != &payload.url);
        self.order.push(payload.url.clone());
        self.textures.insert(
            payload.url,
            TextureEntry {
                image_id,
                width: payload.width,
                height: payload.height,
                rgba: payload.rgba,
                palette,
            },
        );
        palette
    }

    /// Re-uploads all cached textures after a GPU device reset (`App::images_lost`).
    pub fn reupload_all(&mut self, ctx: &mut Context) {
        for entry in self.textures.values_mut() {
            entry.image_id = ctx.add_image(entry.width, entry.height, entry.rgba.clone());
        }
    }

    pub fn get_image(&self, url: &str) -> Option<ImageId> {
        self.textures.get(url).map(|e| e.image_id)
    }

    pub fn get_palette(&self, url: &str) -> Option<DynamicPalette> {
        self.textures.get(url).map(|e| e.palette)
    }

    /// Returns the approximate decoded RGBA pixel memory held by the GPU artwork cache.
    pub fn cached_texture_bytes(&self) -> usize {
        self.textures.values().map(|e| e.rgba.len()).sum()
    }

    pub fn cached_texture_count(&self) -> usize {
        self.textures.len()
    }

    /// Clears an in-flight artwork request after a network/decode failure so transient errors
    /// can retry up to `MAX_FETCH_RETRIES` times without spamming broken URLs.
    pub fn mark_failed(&mut self, url: &str, high_res: bool) {
        if high_res {
            self.pending_high.remove(url);
        } else {
            self.pending_low.remove(url);
        }
        let count = self.fail_counts.entry(url.to_string()).or_insert(0);
        *count = count.saturating_add(1);
    }

    /// Requests an artwork URL if not already uploaded at the requested resolution or in-flight.
    pub fn ensure_requested(&mut self, cmd_tx: &Sender<AppCommand>, url: &str, high_res: bool) {
        if url.is_empty() {
            return;
        }
        if self.fail_counts.get(url).copied().unwrap_or(0) >= MAX_FETCH_RETRIES {
            return;
        }
        if high_res {
            let already_hi = self
                .textures
                .get(url)
                .is_some_and(TextureEntry::is_high_res);
            if already_hi || self.pending_high.contains(url) {
                return;
            }
            self.pending_high.insert(url.to_string());
            let _ = cmd_tx.send(AppCommand::RequestArtwork {
                url: url.to_string(),
                high_res: true,
            });
        } else {
            if self.textures.contains_key(url)
                || self.pending_low.contains(url)
                || self.pending_high.contains(url)
            {
                return;
            }
            self.pending_low.insert(url.to_string());
            let _ = cmd_tx.send(AppCommand::RequestArtwork {
                url: url.to_string(),
                high_res: false,
            });
        }
    }
}

/// Renders rounded artwork if loaded, or a crisp tinted placeholder while fetching in the background.
pub fn draw_artwork(
    ui: &mut Ui,
    registry: &mut ArtworkRegistry,
    cmd_tx: &Sender<AppCommand>,
    url: Option<&str>,
    size: Vec2,
    radius: f32,
    high_res: bool,
) -> Response {
    if let Some(u) = url {
        registry.ensure_requested(cmd_tx, u, high_res);
        if let Some(img_id) = registry.get_image(u) {
            let r = ui.allocate_response(size, Sense::Click);
            ui.painter().image(
                r.rect,
                radius,
                img_id,
                rect(0.0, 0.0, 1.0, 1.0),
                Color::WHITE,
            );
            return r;
        }
    }

    let r = ui.allocate_response(size, Sense::Click);
    let fill = ui.surface.strong_fill_color();
    let icon_color = ui.surface.secondary_color();
    let accent = ui.ctx.theme.accent.alpha(0.28);
    ui.painter()
        .gradient(r.rect, radius, accent, fill, vec2(0.2, 1.0));
    ui.painter().icon(
        r.rect.center(),
        (size.x.min(size.y) * 0.36).clamp(14.0, 44.0),
        Icon::Music,
        icon_color,
    );
    r
}
