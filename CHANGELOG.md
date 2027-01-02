# Changelog

All notable changes to **GlassTube** are documented in this file.

## [0.5.5] — 2027-01-01

### Added & Polished (Milestone 26 — Automated Release Consistency & System Diagnostic Dashboard)
- **Automated Release Metadata Consistency (`gt-tests/tests/release_consistency.rs`, `.github/workflows/release.yml`)**:
  - Added an automated workspace integration test (`release_consistency`) enforcing strict SemVer synchronization across `Cargo.toml`, `Cargo.lock`, `packaging/macos/Info.plist`, `packaging/windows/glasstube.iss`, `CHANGELOG.md`, and `README.md` on every commit and PR.
  - Added a pre-build `verify-consistency` gate in `.github/workflows/release.yml` verifying pushed git tags (`vX.Y.Z`) match all manifests, and wired automatic extraction of the matching `CHANGELOG.md` section into GitHub Release notes (`body_path: release-notes.md`).
- **Comprehensive 6-Subsystem Diagnostic Dashboard (`gt-core`, `gt-app`, `gt-ui`)**:
  - Added `SystemDiagnosticsSnapshot`, `ResolverClientDiag`, `AppCommand::RefreshDiagnostics`, and `AppEvent::DiagnosticsSnapshot` collecting live telemetry across all six subsystems:
    1. **Audio & Bit-Perfect Signal Path** (Source vs. negotiated DAC Hz/format/channels, resampling & DSP bypass state, Bit-Perfect status reason).
    2. **Audio Output Devices** (active endpoint + enumerated OS output endpoints).
    3. **YouTube Resolver & Fallback Chain** (active client, cache hits/misses/entries, `visitorData` status, per-client success/failure/cooldown matrix across all 6 InnerTube profiles, plus live Playback Health Check).
    4. **Casting & `hyper` 1.x HTTP Proxy** (connected speaker/TV, discovered count, proxy port/active connections/requests/503 over-limit/upstream errors).
    5. **GPU, Liquid Glass & Visualizer** (GPU quality profile, active Hardware GPU / Software `wgpu` / CPU visualizer backend, bounded artwork texture cache count & MB).
    6. **Storage, SQLite & Auth Security** (`PRAGMA integrity_check` status, FK violations, offline cache usage vs. quota, anonymized auth & OS keyring store status).
  - Upgraded **Copy Diagnostics** (`format_system_diagnostics_report`) to export the complete 6-subsystem privacy-redacted Markdown report.
- **Security & CI Polish (`deny.toml`, `.cargo/audit.toml`, `.github/workflows/security.yml`, `gt-app/Cargo.toml`)**:
  - Upgraded `zbus` to `5.19.3`, switched `cargo-audit` to direct CLI execution with synchronized `.cargo/audit.toml` and `deny.toml` (`allow-wildcard-paths = true`), cleared Rust 1.98 Clippy `as_chunks` lint in `cross_platform.rs`, and removed redundant `homepage.workspace` from `gt-app/Cargo.toml`.

---

## [0.5.4] — 2027-01-01

### Hardened (Milestone 25 — Cross-Platform Testing Matrix & Automated Security Checks)
- **Cross-Platform Testing Matrix (`gt-tests/tests/cross_platform.rs`, `gt-visualizer`, `.github/workflows/ci.yml`)**:
  - Upgraded `gt-visualizer` to a **3-tier GPU fallback cascade** (`Hardware wgpu GPU → Software wgpu Adapter [WARP / lavapipe] → Deterministic CPU Fallback`) via `GpuVisualizerBackend::try_new_with_fallback` and `VisualizerEngine::new_fallback_gpu_or_cpu`.
  - Added the dedicated **`cross_platform`** integration suite verified across `windows-latest`, `ubuntu-latest`, and `macos-15` in CI covering all 5 pillars: live `AudioEngine` playback & hardware device switching/fallback, `hyper` 1.x Cast proxy + DLNA/Chromecast/AirPlay protocol execution, transactional auth rotation & multi-account cleanup, 3-tier GPU/CPU visualizer + 4-mode `GpuQualityMode` UI rendering, and OS paths/deep-links/RGBA icons/single-instance IPC.
  - Updated CI macOS runner from retired `macos-14` to `macos-15`.
- **Automated Security Auditing, License Policy, Secret Scanning & Parser Fuzzing (`deny.toml`, `.gitleaks.toml`, `.github/workflows/security.yml`, `gt-tests/tests/security_fuzz.rs`)**:
  - Added `.github/workflows/security.yml` (push, PR, and weekly Monday schedule) executing **`cargo-audit`** (RustSec advisories), **`cargo-deny`** (strict OSI permissive license allowlist + crates.io source enforcement via `deny.toml`), **`gitleaks`** (full git history secret scanning with custom YouTube `SAPISID`/`SIDCC` & signing-cert rules via `.gitleaks.toml`), and the **`security_fuzz`** adversarial parser suite.
  - Added deterministic seeded fuzz & property tests in `gt-tests/tests/security_fuzz.rs` hammering 14+ untrusted-input boundaries (fMP4 remuxer, offline validator, RFC 9110 Range, UPnP/DLNA/SSDP XML, CastV2 protobuf, AirPlay headers, cookie/Set-Cookie parsers, InnerTube JSON/HTML, resolver, LRC/SponsorBlock/chapters, APO EQ, Discord IPC, and filename sanitization).
  - **Fixed 3 real security edge cases uncovered by fuzzing**: enforced strict RFC 6265 control-char/token validation on `Set-Cookie` names in `gt-auth/src/sapisid.rs`, collapsed interior `..` sequences in `build_safe_audio_filename` (`gt-local/src/mp4_remux.rs`), and hardened `redact_sensitive_text` (`gt-core/src/diagnostics.rs`) to redact `__Secure-3PAPISID`, `SAPISIDHASH` token values, `Bearer`, and chained `Cookie:` headers.

---

## [0.5.3] — 2027-01-01

### Hardened (Milestone 24 — Bit-Perfect Verification & Offline Library Reliability)
- **End-to-End Bit-Perfect Verification (`gt-core`, `gt-dsp`, `gt-output`, `gt-audio`)**:
  - Extracted the live `cpal` callback loop into `gt_output::render_output_buffer<T>` and added mathematical IEEE-754 (`to_bits()`) and exact PCM (`i16`/`i32`) verification proofs across `44.1 / 48 / 88.2 / 96 / 192 kHz` through `ActiveTrack → StereoCubicResampler → DspChain (bypassed) → rtrb → render_output_buffer`.
  - Fixed post-probe DAC sample-rate re-locking in `gt-audio/src/engine.rs` so when an opened container's true sample rate differs from pre-open metadata in Bit-Perfect mode, the hardware output re-locks automatically instead of silently resampling.
  - Added live Signal Path verification (`output_sample_rate_hz`, `output_sample_format`, `output_channels`, `resampling_active`, `dsp_bypassed`) and mono-endpoint detection (`channels < 2` explicitly reports `Not intact — output device is mono (stereo downmix active)`).
- **Offline Library & SQLite Corruption Recovery (`gt-local`, `gt-db`, `gt-app`)**:
  - Hardened `OfflineCacheManager` with strict transfer-length checks and audio container magic-byte validation (`validate_audio_bytes` / `validate_audio_file`), rejecting truncated/interrupted downloads and HTML/JSON CDN error pages before touching SQLite and cleaning up `.part` files automatically.
  - Added normalized `(artist, title)` duplicate detection (`normalize_offline_track_key`) and an automatic startup/on-demand `audit_and_repair_cache` self-healing sweep that purges leftover `.part` files, missing rows, corrupt files, and normalized duplicates.
  - Added `Database::verify_integrity` (`PRAGMA integrity_check` + `PRAGMA foreign_key_check`), atomic `VACUUM INTO` hot backups (`backup_to`), and automatic startup corruption recovery (`Database::open_with_recovery`) that quarantines damaged SQLite files as `.corrupt.<epoch>` and restores transparently from `.bak`.
- **CI & Release Workflow Reliability (`.github/workflows`)**:
  - Consolidated macOS Apple Silicon (`arm64`) and Intel (`x64`) release packaging onto a single `macos-15` runner and pinned CI to `macos-14`, eliminating GitHub Actions macOS runner-pool queue contention and 15-minute cancellations.

---

## [0.5.2] — 2027-01-01

### Hardened (Milestone 23 — Authentication Security & Multi-Account Persistence)
- **Transactional Copy-on-Write OS Keyring Store (`gt-auth`)**:
  - Upgraded `KeyringSessionStore` (`ChunkedSessionStore<B>`) to **two-slot copy-on-write v2 chunked persistence** (`g0`/`g1` alternating slots) with a **SHA-256 integrity digest** in the root manifest.
  - Interrupted credential saves mid-chunk roll back shadow chunks cleanly without touching the committed slot, preventing half-written keyring corruption; legacy v1 single-entry and chunked manifests load seamlessly and upgrade automatically on next save.
  - Hardened `apply_set_cookie_headers` to reject control characters and safely evict expired short-lived rotating cookies (`Max-Age=0` / `EXPIRED`) without ever blanking long-lived `SAPISID` / `SID` credentials.
  - Hardened `SignOut` cleanup across `gt-auth`, `gt-db`, and `gt-app` to scrub root + all legacy/v2 keyring slots, remove the WebView `auth_profile` directory, clear SQLite account/radar/discovery caches, and invalidate in-memory `InnerTubeClient`, detail, and stream resolver caches.
- **Multi-Account Persistence Across Restarts & Rotations (`gt-auth`, `gt-db`, `gt-app`)**:
  - Fixed `compact_session_for_keyring` so **all** discovered personal & Brand Accounts (up to 16) survive keyring saves instead of keeping only the active profile.
  - Added `merge_discovered_accounts` and non-destructive SQLite `ON CONFLICT(stable_id) DO UPDATE` account upserts so switching to a Brand Account or refreshing rotated cookies never erases non-active profiles, while keeping `is_selected` and avatars synchronized across restarts.
  - Added deterministic fault-injection, mock-HTTP cookie rotation, multi-account switch/restart, and Sign Out scrubbing tests in `gt-auth` and `gt-tests`.

---

## [0.5.1] — 2027-01-01

### Hardened (Milestone 22 — Playback Reliability & Mature Casting HTTP Proxy)
- **YouTube Playback Reliability (`gt-resolver`, `gt-audio`, `gt-app`)**:
  - Expanded InnerTube player fallback chain to **6 resilient client profiles** (`IOS_PRODUCER` → `ANDROID_VR` → `TVHTML5_SIMPLY_EMBEDDED_PLAYER` → `ANDROID_MUSIC` → `IOS` → `WEB_REMIX`) with automatic `visitorData` capture/injection (`X-Goog-Visitor-Id`) and per-client adaptive cooldown tracking after repeated failures.
  - Added `CompositeResolver::report_stream_failure` & `diagnostics_snapshot`, client-matched User-Agents + `googlevideo.com` `&range=` probing in `run_playback_health_check`, and automatic edge-rejection client switching.
  - Added 3-attempt exponential backoff retries in `ChunkedHttpSource` for transient `408`/`429`/`5xx`/network hiccups while failing fast (`PermissionDenied`) on expired `403`/`410` URLs so `PlaybackController` transparently evicts the failed client and re-resolves from the next healthy client.
- **Mature `hyper` 1.x Casting HTTP Proxy (`gt-cast`)**:
  - Replaced the custom raw-TCP HTTP parser in `gt-cast/src/proxy.rs` with a mature **`hyper` 1.x** HTTP/1.1 streaming server.
  - Implemented strict RFC 9110 `Range` support (`start-end`, open-ended `start-`, suffix `-N`, and `416 Range Not Satisfiable` with `Content-Range: bytes */total`), proper `HEAD` / `OPTIONS` / `405 Method Not Allowed`, constant-time capability token comparison, bounded concurrency (`503 Service Unavailable` under overload), Slowloris header-read timeouts, upstream/chunk idle timeouts (`504 Gateway Timeout`), and zero-buffering async file/remote streaming.

---

## [0.5.0] — 2027-01-01

### Added
- **Advanced Playlist Intelligence Studio (`gt-core`, `gt-dsp`, `gt-audio`, `gt-app`, `gt-ui`)**:
  - Upgraded Auto-DJ with **5 Playlist Energy Curves** (*Peak Arc*, *Warm-Up Ramp*, *Chill Cooldown*, *Rollercoaster*, *Steady Flow*), weighted **BPM compatibility** (including half-time `0.5×` & double-time `2×` locks), **Camelot Wheel Key compatibility** (*Exact*, *Harmonic ±1*, *Relative Maj/Min*, *Energy Boost +2*), **Mood transition smoothness**, configurable **Artist Diversity** spacing (`min_artist_gap`), and **Duplicate Avoidance** (exact ID + normalized `artist::title` stripping `(Official Audio)`, `[Remastered]`, `feat.`).
  - Added **Automatic Per-Track Transitions**: computes per-pair optimal transitions (*DJ Bass Swap*, adaptive *Smooth Crossfade*, or clean gapless cut) and sends them live to `gt-audio` (`EngineCommand::SetNextTransition`) during next-track preloading.
  - Built an interactive **Visual Progression Preview Canvas** inside **Sound Lab** (and linked from the Queue Drawer's **Auto-DJ** button) plotting the dashed target energy curve, actual energy progression bars & transition-colored segments, BPM sparkline, hoverable track inspection readouts, Flow / Harmonic / Artist Diversity / Duplicates telemetry cards, and one-click **Apply Plan to Queue**.
- **Local-First Music Discovery Engine (`gt-core`, `gt-db`, `gt-innertube`, `gt-app`, `gt-ui`)**:
  - Built on Artist Release Radar inside **Explore** with dedicated tabs (*Overview*, *Similar Artists*, *New Albums*, *Time Capsule*, *Genre Explorer*, *YouTube Charts*).
  - **100% Local-First SQLite Engine** (`gt-db::discovery`): computes **Forgotten Favorites**, **Tracks You Haven't Heard in Years (Time Capsule)** (oldest archived plays + unplayed local Hi-Res FLAC/MP3 gems), and instant **Local Discovery Playlists** (*Forgotten Favorites*, *Time Capsule Mix*, *Deep Cuts Rediscovery*, *Unplayed Local Hi-Res Gems*) with zero network dependency.
  - **Hybrid InnerTube Augmentation** (`gt-innertube::discovery`): discovers **Artists Similar to Your Favorites** (filtering out already-overplayed artists), surfaces **Recently Released Albums** from favorite & similar artists, generates **Listening-History-Based Recommendations** via Watch Radio seeded from local SQLite history, and provides an interactive **Genre Explorer** across 14 curated genres.

### Fixed
- **CI, Diagnostics & Layout Settle (`gt-resolver`, `gt-ui`, `.github/workflows`)**:
  - Preserved the primary YouTube InnerTube error in `CompositeResolver::resolve` whenever the `yt-dlp` fallback is merely absent on `PATH`.
  - Updated `.github/workflows/playback-health.yml` to classify unauthenticated GitHub Actions datacenter-IP bot challenges (`LOGIN_REQUIRED`) as warnings rather than false-alarm failures/issues, while still failing loudly on real resolver or container regressions.
  - Fixed narrow-viewport (`860×560`) layout settle in the Playlist Intelligence Studio across Linux/macOS/Windows font metrics, extended CI job timeout to 30m, and resolved Cargo workspace manifest warnings.

---

## [0.4.0] — 2027-01-01

### Added
- **Official Vacuum-Tube Application Icon across Windows, macOS & Linux (`packaging/icons`, `gt-platform`, `gt-app`)**:
  - Generated multi-resolution transparent PNGs (`32–1024px`), Windows multi-frame `.ico`, and macOS `.icns` from the custom glowing GlassTube vacuum-tube artwork.
  - Embedded `glasstube.ico` directly into the Windows `glasstube.exe` PE resource (`build.rs` via `winresource`) and Inno Setup installer for crisp desktop, shortcut, taskbar, and Explorer icons.
  - Wired `glasstube.icns` into `Info.plist` + macOS `.app`/`.dmg` bundles, installed `hicolor` PNG icons + `Icon=glasstube` in Linux `.desktop`/`.deb` packages, and updated runtime window/taskbar (`64×64`) and native System Tray (`32×32`) icons via `gt-platform::glasstube_icon_rgba`.
- **Recap Studio Complete Rework (`gt-core`, `gt-db`, `gt-ui`)**:
  - Added rich local SQLite listening analytics computed in **local time**: Listener Persona, Discovery Rate %, Active Days, Avg Daily Minutes, Peak Listening Hour, Peak Day of Week, per-artist song counts & listening share %, per-artist `#1` top track, and a Recently Played timeline.
  - Rebuilt the Recap page into a fully interactive studio dashboard: Hero Spotlight Banner (`#1 Song` & `#1 Artist` with cover art), **`Play Top Mix`** one-click playlist launcher, **`Copy Summary`** shareable clipboard export, 4 enriched KPI cards, side-by-side interactive **Top Tracks** & **Top Artists** leaderboards (every track title, artwork, and artist name is clickable, with Play / Play Next / Download / Right-Click Context Menu support and proportional share bars), interactive 24-hour local heatmap with per-hour hover tooltips, and a clickable Recently Played timeline.

---

## [0.3.8] — 2027-01-01

### Fixed & Improved
- **Equalizer & Sound Lab reliability + click-free live adjustments (`gt-dsp`, `gt-ui`, `gt-app`)**:
  - Automatically disengage Bit-Perfect Mode (with a clear toast + in-card warning banner) whenever the user enables the Equalizer, selects an EQ preset, adjusts EQ/Live FX sliders, imports an APO profile, or activates Smooth Crossfade, preventing Bit-Perfect Mode from silently bypassing the Equalizer.
  - Updated `StereoBiquad::update_coefficients` and `DspChain::update_state` to update Graphic & Parametric EQ filter coefficients in-place without clearing biquad delay lines, eliminating clicks/pops during live slider drags.
  - Persisted Sound Lab profiles (`System Default` + active device) in SQLite and automatically restored them on startup so EQ and AutoMix preferences survive restarts.
- **Smooth Crossfade enabled by default (`gt-core`)**:
  - Changed default `AutoMixMode` to **Smooth Crossfade** (8-second equal-power transition) so GlassTube loads with smooth track-to-track crossfading enabled out of the box.

---

## [0.3.7] — 2027-01-01

### Fixed & Improved
- **Right-click context menu clipping & richer Album/Playlist actions (`gt-ui`, `gt-core`, `gt-app`)**:
  - Fixed context menu height calculation (accounting accurately for panel padding, header + subtitle, separators, and theme spacing) so bottom actions like **Copy YouTube Music Link** are never clipped on shorter menus.
  - Expanded right-click menus on **Album**, **Playlist**, and **Podcast** cards to include **Play**, **Shuffle**, and **Download Offline** in addition to **Open Details**, **Go to Artist**, and **Copy YouTube Music Link**.

---

## [0.3.6] — 2027-01-01

### Added
- **One-click Download button on every song row (`gt-ui`, `gt-app`)**:
  - Added a `Download` (`Icon::Download`) button right next to `+` (Play Next) and `♥` (Like) on Home screen song tiles, Album & Playlist track lists, Search results, and Library Songs.
  - Shows a prominent checkmark (`Icon::Check`) for already-downloaded tracks (clicking jumps straight to **Library -> Offline Cache**), embeds the Album title automatically when downloading from an Album page, and loads/upgrades cached tracks automatically on app startup.

---

## [0.3.5] — 2027-01-01

### Fixed
- **Universally playable offline `.m4a` files with proper names & embedded tags (`gt-local`, `gt-app`)**:
  - Added a pure-Rust lossless DASH fMP4 (`ftypdash` + `moof`/`mdat`) -> standard fast-start `M4A ` (`ftypM4A ` + `stts`/`stsc`/`stsz`/`stco` + single `mdat`) remuxer (`mp4_remux.rs`) so downloaded `.m4a` tracks play natively in Windows Media Player, macOS Finder/Music, VLC, phones, and car stereos with zero re-encoding.
  - Embedded standard MP4/iTunes metadata tags (`©nam` Title, `©ART` Artist, `aART` Album Artist, `©alb` Album, `©too` GlassTube, and `covr` album cover art) readable by Windows Explorer, Finder, and external players.
  - Named saved files cleanly as `Artist - Title.m4a` (parsing clean Artist/Album from YouTube Music subtitles and sanitizing illegal characters) instead of raw video IDs, and added automatic in-place upgrade of previously cached `<video_id>.m4a` / `ftypdash` files.

---

## [0.3.4] — 2027-01-01

### Improved
- **Offline Cache & Downloads + Local Hi-Res Library UI (`gt-ui`, `gt-platform`, `gt-core`, `gt-app`)**:
  - Removed aggressive 36/22-character truncation on cached and local track rows so full track titles and full artist/subtitle lines display cleanly across the available row width.
  - Added direct local file access on every downloaded/local track: clickable local file path link, **Show in Folder** button (opens and selects the file in Windows Explorer / macOS Finder / Linux file manager), **Copy Path** button, and an **Open Folder** button in the Offline Cache header.

---

## [0.3.3] — 2027-01-01

### Fixed
- **Offline Downloads (`error decoding response body`) & AirPlay stream fetching (`gt-local`, `gt-cast`, `gt-app`)**:
  - Replaced single un-ranged full-file `GET` requests with 1 MB ranged chunk downloads (`&range=start-end` for `googlevideo.com`, `Range` header for other hosts) using client-matched User-Agents (`ANDROID_VR` / `IOS_PRODUCER` / `IOS`), per-chunk 20s timeouts, automatic 3x retries, and direct streaming writes to `.part` files before atomic rename.
  - Added `warn!` console logging when offline downloads fail so errors are always visible in logs as well as the in-app toast.

---

## [0.3.2] — 2027-01-01

### Fixed
- **Audio output stream compatibility on Windows headsets & chat endpoints (`gt-output`)**: Automatically negotiate across all device-supported sample formats (`F32`, `I32`, `I16`, `U16`, `F64`, `U32`, `U8`, `I8`), channel counts, and sample rates when `default_output_config()` fails WASAPI `build_output_stream` (fixes `The requested stream configuration is not supported by the device` on devices like SteelSeries Arctis Chat and Bluetooth HFP headsets), with automatic fallback to the OS default output device.
- **Permanent YouTube Music login persistence across restarts & updates (`gt-auth`, `gt-innertube`, `gt-app`)**:
  - Switched native WebView sign-in from ephemeral incognito mode to a persistent app-scoped profile directory (`auth_profile`, deleted only on explicit Sign Out) so Google issues long-lived desktop sessions instead of short-lived incognito cookies.
  - Persisted rotated Google `Set-Cookie` tokens (`__Secure-1PSIDTS`, `SIDCC`, etc.) from live InnerTube traffic back to the OS keyring periodically and on shutdown, and preserved active account summaries + additional Google auth cookies (`OSID`, `LSID`, `NID`, `AEC`, `GAPS`).
  - Added automatic cookie refresh (`GET https://music.youtube.com/`) and stale rotating-token fallback in `verify_and_discover_accounts`, and stopped automatically wiping OS keyring credentials on transient startup verification errors.

---

## [0.3.1] — 2026-12-31

### Fixed
- **Critical startup runtime panic (`gt-runtime`)**: Fixed an index-out-of-bounds panic in `companions::build_control_bus_snapshot` that read `last_telemetry.bands[i * 2]` (32-element array) instead of `last_telemetry.bands_64` (64-element array), which crashed the background Tokio runtime on the first 80ms tick and blocked Sign In / playback commands.
- **SQLite migration checksum resilience on upgrades**: Automatically reconcile `_sqlx_migrations` checksum drift caused by LF vs CRLF line-ending differences between local and CI builds, and enforce `*.sql text eol=lf` in `.gitattributes`.

---

## [0.3.0] — 2026-12-31

### Added
- **Cast to Speakers & TVs (`gt-cast`)**:
  - Pure-Rust local LAN HTTP audio stream proxy with random capability tokens and full `206 Partial Content` byte-range seeking for both remote YouTube Music streams and local Hi-Res FLAC/MP3 files.
  - Concurrent pure-Rust **mDNS** (`_googlecast._tcp`, `_raop._tcp`, `_airplay._tcp`) and **SSDP / UPnP** (`MediaRenderer:1`, `AVTransport:1`) network discovery.
  - **Chromecast (CastV2)** TLS + protobuf wire controller (Default Media Receiver launch, heartbeat, `LOAD`, `PLAY`/`PAUSE`/`SEEK`/`STOP`/`SET_VOLUME`, artwork metadata).
  - **DLNA / UPnP MediaRenderer** SOAP 1.1 controller (`SetAVTransportURI` with DIDL-Lite metadata, `Play`/`Pause`/`Stop`/`Seek`, `GetPositionInfo`, `SetVolume`/`SetMute`).
  - **AirPlay 1 (RAOP)** RTSP session controller + `symphonia` 44.1 kHz L16 stereo UDP RTP audio streamer.
  - Floating Liquid Glass **Cast to Speakers & TVs** Player Bar popover controller with live speaker volume and seamless desktop-as-controller handoff.
- **Wake-Up Alarm (Partner to Sleep Timer)**:
  - Persistent SQLite alarm schedules (`0007_alarms.sql`) supporting chosen YouTube Music playlists, search/station queries, or current queue.
  - Smooth quadratic volume fade-in ramps (`15s–180s`), weekday repeat masks, one-shot auto-disable, **Snooze (9m)**, **Keep Playing**, and **Stop** controls (runs reliably even while minimized to System Tray).
- **Playback Health Check & Actionable Diagnostics**:
  - Live end-to-end YouTube stream resolver + HTTP Range (`64 KB`) + audio container magic-byte probe (`gt-resolver::health`).
  - Actionable in-app Playback Error banner + Settings **Playback Health & Diagnostics** panel with one-click **Copy Diagnostics** (automatically redacts cookies, auth tokens, pairing PINs, LAN IPs, and signed stream URLs).
  - Scheduled daily GitHub Actions workflow (`.github/workflows/playback-health.yml`) that opens/updates an alert issue if YouTube breaks stream resolution.
- **Security Hardening, Licensing & Release Code Signing**:
  - Hardened Phone LAN Web Remote: auto-generated CSPRNG 6-digit pairing PIN (never blank), strict `Origin` header validation blocking cross-site websites (`403 Forbidden`), removed wildcard CORS on `POST /api/cmd`, constant-time PIN comparison, per-IP brute-force lockout (5 wrong attempts -> 60s `429 Too Many Requests`), and a **Regenerate PIN** Settings button.
  - Added verbatim `LICENSE-APACHE` at repository root alongside `LICENSE-MIT` to match the dual `MIT OR Apache-2.0` license.
  - Wired Windows Authenticode (`signtool.exe`) and macOS Developer ID signing + Apple `notarytool` notarization (with ad-hoc macOS signature fallback) into `.github/workflows/release.yml`, documented in `docs/RELEASE_SIGNING.md`.

### Changed
- Split monolithic `crates/gt-app/src/main.rs` (~2,430 lines) into focused `main.rs`, `backend.rs`, `commands_browse.rs`, `commands_system.rs`, `companions.rs`, and `alarms.rs`.
- Split monolithic `crates/gt-ui/src/shell.rs` (~2,470 lines) into focused `shell.rs`, `player_bar.rs`, `discovery_views.rs`, `library_views.rs`, and `settings_view.rs`.

---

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
