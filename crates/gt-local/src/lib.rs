pub mod matcher;
pub mod mp4_remux;
pub mod offline;
pub mod playlist_tools;
pub mod scanner;

pub use matcher::{
    find_local_lossless_match, local_track_to_resolved_stream, normalize_music_text,
};
pub use mp4_remux::{
    AudioTagMetadata, build_safe_audio_filename, is_fragmented_mp4, parse_ytm_subtitle,
    remux_fmp4_to_standard_m4a,
};
pub use offline::{
    OfflineAuditReport, OfflineCacheManager, cache_entry_to_resolved_stream,
    normalize_offline_track_key, validate_audio_bytes, validate_audio_file,
};
pub use playlist_tools::{deduplicate_items, export_csv, export_m3u, parse_m3u_or_csv};
pub use scanner::{is_supported_audio_file, probe_local_file, scan_folders};
