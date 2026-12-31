# Changelog

All notable changes to **GlassTube** are documented in this file.

## [0.2.0] — 2026-12-31

### Added
- **Generative WGSL Graphic Visualizer Studio (`gt-visualizer`)**:
  - Custom `wgpu` WGSL ping-pong feedback GPU pipeline with automatic multi-threaded CPU fallback.
  - 10 distinct audio-reactive scenes (*Feedback Dream*, *Smashing Acid Fractals*, *Vector Echoes*, *Circular Album Halo*, *Aurora Ribbons*, *Spiral Bloom*, *Spectrum Starburst*, *Prism Cathedral*, *Liquid Drift*, *Matrix LED*) with live GPU-rendered preset thumbnails.
  - Expanded 1024-pt FFT analyzer with 64-band spectrum, 256-sample waveform, spectral-flux beat energy detector, and rolling BPM estimator.
  - 3-pane Visualizer Studio workspace with searchable preset browser, live parameter inspector, custom preset saving, and **True Full-Screen Cinema Mode (`F11`)** with auto-hiding Liquid Glass HUD.
  - Added *Circular Halo* and *Aurora Ribbons* modes to Immersive Now Playing.
- **Glass Studio Visual Themes & Power-User UX**:
  - 5 curated optical Liquid Glass material presets (*Frosted Obsidian*, *Warm Vinyl Amber*, *Crystal Ice*, *OLED Pitch Black*, *Synthwave Neon*) plus Backdrop Intensity and Specular Rim Glow sliders.
  - Right-click Liquid Glass context menus on tracks, cover cards, and Up Next queue items (including inline *Add to Playlist* picker, Start Song Radio, Download Offline, Track Overrides, and Copy YouTube Music Link).
  - True drag-and-drop queue reordering in Up Next with tactile 6-dot grip handles and glowing insertion indicators.
  - Live animated 3-bar EQ indicators on actively playing tracks.
- **Advanced Audio, DJ & Podcast Tools**:
  - **Per-Device AutoEq & Sound Lab Auto-Switching** persisted in SQLite (`device_sound_profiles`).
  - **A–B Section Loop** (`[` / `]` shortcuts, glowing seek-bar bracket, clickless loop in `gt-audio`).
  - **Pure-Rust WSOLA Time-Stretcher (`0.5×–2.0×`) & Independent Pitch Shifter (`-6..+6` semitones)**.
  - **Auto-DJ Harmonic Queue Sort** powered by Camelot Wheel compatibility + BPM path solving.
  - **Podcast & DJ Mix Resume Memory** (automatic resume for tracks ≥ 10 min) + quick speed cycle pills + real-time **Skip Silence DSP**.
- **Discovery & Migration**:
  - **Playlist Importer** supporting public Spotify URLs, Apple Music URLs, CSV, M3U, and plain text with bounded concurrent YouTube Music fuzzy matching and interactive confidence review UI.
  - **Artist Release Radar** (*New Releases from Your Artists*) combining subscribed and top listened artists with 6-hour SQLite caching on Home & Explore.
- **Desktop Companions & Native System Tray**:
  - Cross-platform native System Tray icon (`tray-icon` with pure-Rust `ksni` D-Bus StatusNotifierItem on Linux) with full playback/companion context menu, live track hover tooltip, and **Close to System Tray** setting.
  - Always-on-top frameless **Floating Liquid Glass Mini-Player** (`--mini-player`) synced over the local WebSocket `ControlBus`.
  - Always-on-top **Desktop Floating Karaoke Lyrics** (`--desktop-lyrics`) with live click-through lock mode (`WS_EX_TRANSPARENT`).
- **Phone LAN Web Remote (QR Code) & OBS / Twitch Streamer Overlay**:
  - Local Wi-Fi HTTP + WebSocket remote server (`/`) with optional PIN protection and a crisp scannable vector QR code rendered directly inside Settings.
  - Transparent Liquid Glass **OBS / Twitch Browser Source** (`/overlay` with `?theme=dark|light|neon`, `?compact=1`, `?always=1`) and CORS-enabled `/api/now-playing` JSON API.

### Fixed
- Resolved `clippy::chunks-exact-to-as-chunks` lints across the workspace for full Rust 1.92–1.101+ CI compatibility.
- Improved Player Bar responsive layout so A–B Loop badges, playback speed pills, timestamps, companion buttons, and the seek slider stay aligned with zero wrapping or layout flicker across all window sizes.

---

## [0.1.0] — 2026-12-30

- Initial public release of GlassTube: 100% pure-Rust cross-platform YouTube Music desktop client with `rust-glass` optical Liquid Glass UI, native `symphonia` + `cpal` audio engine, Bit-Perfect output, Studio Sound Lab, Immersive Lyrics & Music Videos, SponsorBlock, Local Hi-Res Hybrid FLAC matching, Offline Cache, Command Palette, Discord RPC, Last.fm/ListenBrainz/Maloja scrobbling, Always-On Local Recap, and Listen Together Jam Rooms.
