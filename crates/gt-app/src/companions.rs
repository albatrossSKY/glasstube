use std::process::{Child, Command};
use std::sync::Arc;
use std::sync::mpsc;

use gt_auth::{SessionStore, verify_and_discover_accounts};
use gt_core::{AppEvent, AuthSession, AuthStatus, PlaybackStatus};
use gt_db::Database;
use gt_innertube::InnerTubeClient;
use gt_integrations::{BusQueueItem, ControlBusSnapshot};
use gt_ui::SharedWaker;
use tracing::{error, warn};

use crate::emit;
use crate::playback::PlaybackController;

pub(crate) fn spawn_companion(flag: &str, ws_port: u16) -> std::io::Result<Child> {
    let exe = std::env::current_exe()?;
    Command::new(exe).arg(flag).arg(ws_port.to_string()).spawn()
}

pub(crate) fn child_is_alive(slot: &mut Option<Child>) -> bool {
    let Some(child) = slot.as_mut() else {
        return false;
    };
    match child.try_wait() {
        Ok(Some(_)) => {
            *slot = None;
            false
        }
        Ok(None) => true,
        Err(_) => {
            *slot = None;
            false
        }
    }
}

pub(crate) fn kill_child(slot: &mut Option<Child>) {
    if let Some(mut child) = slot.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

pub(crate) fn downsample_telemetry_bands(bands_64: &[f32; 64]) -> [f32; 32] {
    let mut bands = [0.0f32; 32];
    for (i, dst) in bands.iter_mut().enumerate() {
        let a = bands_64.get(i * 2).copied().unwrap_or(0.0);
        let b = bands_64.get(i * 2 + 1).copied().unwrap_or(a);
        *dst = ((a + b) * 0.5).clamp(0.0, 1.0);
    }
    bands
}

pub(crate) fn build_control_bus_snapshot(
    playback: &PlaybackController,
    lyrics_click_through: bool,
) -> ControlBusSnapshot {
    let snap = playback.current_snapshot();
    let cur = playback.current_media_item();
    let bands = downsample_telemetry_bands(&playback.last_telemetry.bands_64);

    let (lyric_current, lyric_next) = if let Some(doc) = &playback.current_lyrics {
        if doc.is_instrumental {
            (Some("♪ Instrumental ♪".to_string()), None)
        } else if let Some(idx) = doc.active_line_index(snap.position_ms) {
            let cur_txt = doc
                .lines
                .get(idx)
                .map(|l| l.text.trim().to_string())
                .filter(|s| !s.is_empty());
            let next_txt = doc
                .lines
                .get(idx + 1)
                .map(|l| l.text.trim().to_string())
                .filter(|s| !s.is_empty());
            (cur_txt, next_txt)
        } else {
            let first = doc
                .lines
                .first()
                .map(|l| l.text.trim().to_string())
                .filter(|s| !s.is_empty());
            let second = doc
                .lines
                .get(1)
                .map(|l| l.text.trim().to_string())
                .filter(|s| !s.is_empty());
            (first, second)
        }
    } else {
        (None, None)
    };

    let cur_idx = playback.queue.current_index;
    let queue_items: Vec<BusQueueItem> = playback
        .queue
        .items
        .iter()
        .enumerate()
        .take(30)
        .map(|(index, q)| BusQueueItem {
            index,
            title: q.item.title.clone(),
            subtitle: q.item.subtitle.clone(),
            thumbnail_url: q.item.thumbnail_url.clone(),
            is_current: cur_idx == Some(index),
        })
        .collect();

    ControlBusSnapshot {
        title: cur
            .map(|c| c.title.clone())
            .unwrap_or_else(|| "Nothing Playing".to_string()),
        artist: cur
            .map(|c| c.subtitle.clone())
            .unwrap_or_else(|| "GlassTube".to_string()),
        album: String::new(),
        video_id: cur.and_then(|c| c.video_id.clone()),
        thumbnail_url: cur.and_then(|c| c.thumbnail_url.clone()),
        is_playing: snap.status == PlaybackStatus::Playing,
        position_ms: snap.position_ms,
        duration_ms: snap.duration_ms,
        volume: playback.volume,
        muted: snap.muted,
        accent_rgb: [0.95, 0.22, 0.30],
        secondary_rgb: [0.58, 0.12, 0.42],
        bands,
        bpm: playback.last_telemetry.estimated_bpm,
        lyric_current,
        lyric_next,
        lyrics_click_through,
        queue: queue_items,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn finalize_sign_in(
    mut session: AuthSession,
    http: &reqwest::Client,
    innertube: &InnerTubeClient,
    store: &Arc<dyn SessionStore>,
    db: Option<&Database>,
    current_session: &mut Option<AuthSession>,
    event_tx: &mpsc::Sender<AppEvent>,
    waker: &SharedWaker,
) {
    match verify_and_discover_accounts(http, &mut session).await {
        Ok(accounts) => {
            if let Err(err) = store.save(&session) {
                warn!("session verified but OS keyring save failed: {err}");
            }
            if let Some(db) = db {
                let _ = db.save_accounts(&accounts).await;
            }
            let active = session.active_account().cloned();
            let welcome_name = active
                .as_ref()
                .map(|a| a.name.clone())
                .unwrap_or_else(|| "YouTube Music".into());
            innertube.set_session(Some(session.clone()));
            *current_session = Some(session);

            emit(
                event_tx,
                waker,
                AppEvent::AuthChanged(AuthStatus::SignedIn {
                    active_account: active,
                    accounts,
                    keyring_backend: store.backend_name().to_string(),
                }),
            );
            emit(
                event_tx,
                waker,
                AppEvent::Toast {
                    message: format!("Signed in as {welcome_name}"),
                    is_error: false,
                },
            );
        }
        Err(err) => {
            error!("account verification failed after sign-in: {err}");
            emit(
                event_tx,
                waker,
                AppEvent::AuthChanged(AuthStatus::SignedOut),
            );
            emit(
                event_tx,
                waker,
                AppEvent::Toast {
                    message: format!("Could not verify session: {err}"),
                    is_error: true,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downsamples_64_band_telemetry_to_32_without_out_of_bounds() {
        let mut src = [0.0f32; 64];
        for (i, v) in src.iter_mut().enumerate() {
            *v = i as f32 / 63.0;
        }
        let out = downsample_telemetry_bands(&src);
        assert_eq!(out.len(), 32);
        assert!((out[0] - (0.5 / 63.0)).abs() < 1e-4);
        assert!(out[31] <= 1.0 && out[31] > 0.95);
    }
}
