use gt_core::{LocalTrack, ResolvedStream};

/// Normalizes YouTube Music track titles and artist names by stripping common video/edition
/// suffixes (`(Official Audio)`, `(Official Video)`, `[Remastered 2023]`, `(feat. ...)`, etc.)
/// so local Hi-Res FLAC files match cleanly against YouTube Music catalog items.
pub fn normalize_music_text(raw: &str) -> String {
    let mut s = raw.to_ascii_lowercase();

    // Remove parenthetical and bracketed metadata tags like (official audio), [remastered], (feat. ...)
    for (open, close) in [('(', ')'), ('[', ']')] {
        while let Some(start) = s.find(open) {
            let Some(rel_end) = s[start + 1..].find(close) else {
                break;
            };
            let end = start + 1 + rel_end;
            let inner = &s[start + 1..end];
            let strip = inner.contains("official")
                || inner.contains("audio")
                || inner.contains("video")
                || inner.contains("lyric")
                || inner.contains("remaster")
                || inner.contains("feat")
                || inner.contains("ft.")
                || inner.contains("hd")
                || inner.contains("hq")
                || inner.contains("explicit")
                || inner.contains("topic");
            if strip {
                s.replace_range(start..=end, " ");
            } else {
                break;
            }
        }
    }

    // Strip YouTube auto-generated "- Topic" channel suffix.
    s = s.replace("- topic", " ");

    let cleaned: String = s
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Smart Hybrid Hi-Res Matcher:
/// Searches locally indexed audio files for a matching **lossless** track (`FLAC`/`ALAC`/`WAV`),
/// preferring the highest sample rate and bit depth (e.g. 24-bit / 192 kHz > 16-bit / 44.1 kHz).
pub fn find_local_lossless_match<'a>(
    ytm_title: &str,
    ytm_subtitle: &str,
    local_tracks: &'a [LocalTrack],
) -> Option<&'a LocalTrack> {
    let target_title = normalize_music_text(ytm_title);
    if target_title.is_empty() {
        return None;
    }

    // YTM subtitles look like "Daft Punk • Random Access Memories • 2013"
    let primary_artist = ytm_subtitle
        .split(['•', ',', '&'])
        .next()
        .unwrap_or(ytm_subtitle);
    let target_artist = normalize_music_text(primary_artist);

    let mut matches: Vec<&LocalTrack> = local_tracks
        .iter()
        .filter(|t| {
            if !t.is_lossless {
                return false;
            }
            let local_title = normalize_music_text(&t.title);
            if local_title != target_title {
                return false;
            }
            if target_artist.is_empty() {
                return true;
            }
            let local_artist = normalize_music_text(&t.artist);
            local_artist == target_artist
                || local_artist.contains(&target_artist)
                || target_artist.contains(&local_artist)
        })
        .collect();

    // Rank highest Hi-Res lossless quality first (sample rate -> bit depth).
    matches.sort_by_key(|t| {
        (
            std::cmp::Reverse(t.sample_rate_hz),
            std::cmp::Reverse(t.bit_depth.unwrap_or(16)),
        )
    });

    matches.into_iter().next()
}

/// Builds a direct zero-latency local `ResolvedStream` from an indexed `LocalTrack`.
pub fn local_track_to_resolved_stream(
    video_id: &str,
    track: &LocalTrack,
    resolver_label: &str,
) -> ResolvedStream {
    let bitrate_bps = track.bitrate_kbps.map(|k| k * 1000).unwrap_or_else(|| {
        track.sample_rate_hz * u32::from(track.bit_depth.unwrap_or(16)) * u32::from(track.channels)
    });

    ResolvedStream {
        video_id: video_id.to_string(),
        url: format!("file://{}", track.path),
        mime_type: format!("audio/{}", track.codec.container_hint()),
        codec: track.codec,
        itag: 0,
        bitrate_bps,
        sample_rate_hz: track.sample_rate_hz,
        bit_depth: track.bit_depth,
        channels: track.channels,
        content_length: Some(track.file_size_bytes),
        duration_ms: (track.duration_ms > 0).then_some(track.duration_ms),
        local_file_path: Some(track.path.clone()),
        loudness_db: None,
        expires_at_epoch: None,
        playback_tracking_url: None,
        watchtime_tracking_url: None,
        resolver_source: resolver_label.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use gt_core::AudioCodec;

    use super::*;

    #[test]
    fn hybrid_matcher_upgrades_ytm_song_to_highest_hires_local_flac() {
        let local = vec![
            LocalTrack {
                path: "/music/get_lucky_cd.flac".into(),
                title: "Get Lucky".into(),
                artist: "Daft Punk".into(),
                album: Some("Random Access Memories".into()),
                duration_ms: 369_000,
                codec: AudioCodec::Flac,
                sample_rate_hz: 44_100,
                bit_depth: Some(16),
                bitrate_kbps: Some(980),
                channels: 2,
                file_size_bytes: 42_000_000,
                is_lossless: true,
                modified_epoch: 0,
            },
            LocalTrack {
                path: "/music/get_lucky_hires.flac".into(),
                title: "Get Lucky".into(),
                artist: "Daft Punk".into(),
                album: Some("Random Access Memories".into()),
                duration_ms: 369_000,
                codec: AudioCodec::Flac,
                sample_rate_hz: 88_200,
                bit_depth: Some(24),
                bitrate_kbps: Some(2900),
                channels: 2,
                file_size_bytes: 120_000_000,
                is_lossless: true,
                modified_epoch: 0,
            },
        ];

        let matched = find_local_lossless_match(
            "Get Lucky (Official Audio) [Remastered 2023]",
            "Daft Punk - Topic • Random Access Memories",
            &local,
        )
        .expect("should match local Hi-Res FLAC");

        assert_eq!(matched.path, "/music/get_lucky_hires.flac");
        assert_eq!(matched.sample_rate_hz, 88_200);
        assert_eq!(matched.bit_depth, Some(24));
    }
}
