use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use gt_core::{AudioCodec, LocalTrack};
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::Accessor;
use tracing::debug;
use walkdir::WalkDir;

const SUPPORTED_EXTS: [&str; 9] = [
    "flac", "alac", "m4a", "wav", "aiff", "aif", "mp3", "ogg", "opus",
];

pub fn is_supported_audio_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| SUPPORTED_EXTS.contains(&ext.to_ascii_lowercase().as_str()))
}

/// Recursively scans all provided folders and indexes tags, sample rates, and bit depths via `lofty`.
pub fn scan_folders(folders: &[PathBuf]) -> Vec<LocalTrack> {
    let mut tracks = Vec::new();
    for root in folders {
        if !root.exists() {
            continue;
        }
        for entry in WalkDir::new(root)
            .follow_links(true)
            .into_iter()
            .filter_map(Result::ok)
        {
            let path = entry.path();
            if path.is_file()
                && is_supported_audio_file(path)
                && let Some(track) = probe_local_file(path)
            {
                tracks.push(track);
            }
        }
    }
    debug!(count = tracks.len(), "completed local audio library scan");
    tracks
}

/// Probes a single local audio file using `lofty` (falls back gracefully to filename metadata).
pub fn probe_local_file(path: &Path) -> Option<LocalTrack> {
    let meta = std::fs::metadata(path).ok()?;
    let file_size_bytes = meta.len();
    let modified_epoch = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let fallback_title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Unknown Track")
        .to_string();

    let probed = Probe::open(path).ok().and_then(|p| p.read().ok());

    let (
        title,
        artist,
        album,
        duration_ms,
        codec,
        sample_rate_hz,
        bit_depth,
        bitrate_kbps,
        channels,
        is_lossless,
    ) = if let Some(tagged) = probed {
        let tag = tagged.primary_tag().or_else(|| tagged.first_tag());
        let title = tag
            .and_then(|t| t.title().map(|s| s.into_owned()))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| fallback_title.clone());
        let artist = tag
            .and_then(|t| t.artist().map(|s| s.into_owned()))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "Unknown Artist".into());
        let album = tag
            .and_then(|t| t.album().map(|s| s.into_owned()))
            .filter(|s| !s.trim().is_empty());

        let props = tagged.properties();
        let duration_ms = props.duration().as_millis() as u64;
        let sample_rate_hz = props.sample_rate().unwrap_or(44_100);
        let bit_depth = props.bit_depth().map(u16::from);
        let bitrate_kbps = props.audio_bitrate();
        let channels = props.channels().map(u16::from).unwrap_or(2);

        let (codec, is_lossless) = match tagged.file_type() {
            FileType::Flac => (AudioCodec::Flac, true),
            FileType::Wav | FileType::Aiff => (AudioCodec::Pcm, true),
            FileType::Mpeg => (AudioCodec::Mp3, false),
            FileType::Vorbis => (AudioCodec::Vorbis, false),
            FileType::Opus => (AudioCodec::Opus, false),
            FileType::Mp4 => {
                // Distinguish ALAC lossless (bit_depth present or high bitrate > 500 kbps) from AAC.
                if bit_depth.is_some() || bitrate_kbps.is_some_and(|b| b > 500) {
                    (AudioCodec::Alac, true)
                } else {
                    (AudioCodec::Aac, false)
                }
            }
            _ => detect_codec_from_ext(path),
        };

        (
            title,
            artist,
            album,
            duration_ms,
            codec,
            sample_rate_hz,
            bit_depth,
            bitrate_kbps,
            channels,
            is_lossless,
        )
    } else {
        let (codec, is_lossless) = detect_codec_from_ext(path);
        (
            fallback_title,
            "Unknown Artist".into(),
            None,
            0,
            codec,
            44_100,
            is_lossless.then_some(16),
            None,
            2,
            is_lossless,
        )
    };

    Some(LocalTrack {
        path: path.to_string_lossy().into_owned(),
        title,
        artist,
        album,
        duration_ms,
        codec,
        sample_rate_hz,
        bit_depth,
        bitrate_kbps,
        channels,
        file_size_bytes,
        is_lossless,
        modified_epoch,
    })
}

fn detect_codec_from_ext(path: &Path) -> (AudioCodec, bool) {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("flac") => (AudioCodec::Flac, true),
        Some("alac") => (AudioCodec::Alac, true),
        Some("wav" | "aiff" | "aif") => (AudioCodec::Pcm, true),
        Some("mp3") => (AudioCodec::Mp3, false),
        Some("ogg") => (AudioCodec::Vorbis, false),
        Some("opus") => (AudioCodec::Opus, false),
        Some("m4a") => (AudioCodec::Aac, false),
        _ => (AudioCodec::Unknown, false),
    }
}
