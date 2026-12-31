pub mod matcher;
pub mod offline;
pub mod playlist_tools;
pub mod scanner;

pub use matcher::{
    find_local_lossless_match, local_track_to_resolved_stream, normalize_music_text,
};
pub use offline::{OfflineCacheManager, cache_entry_to_resolved_stream};
pub use playlist_tools::{deduplicate_items, export_csv, export_m3u, parse_m3u_or_csv};
pub use scanner::{is_supported_audio_file, probe_local_file, scan_folders};
