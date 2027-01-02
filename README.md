<div align="center">

<img src="packaging/icons/glasstube-128.png" alt="GlassTube Logo" width="96" height="96"/>

# GlassTube

**A 100% pure-Rust, cross-platform native desktop client for YouTube Music with an optical Liquid Glass GPU interface, Advanced Playlist Intelligence, Local-First Music Discovery, and a WGSL Generative Visualizer Studio.**

[![CI](https://github.com/albatrossSKY/glasstube/actions/workflows/ci.yml/badge.svg)](https://github.com/albatrossSKY/glasstube/actions/workflows/ci.yml)
[![Security](https://github.com/albatrossSKY/glasstube/actions/workflows/security.yml/badge.svg)](https://github.com/albatrossSKY/glasstube/actions/workflows/security.yml)
[![Release](https://img.shields.io/github/v/release/albatrossSKY/glasstube?display_name=tag&color=e53935)](https://github.com/albatrossSKY/glasstube/releases)
[![Rust](https://img.shields.io/badge/Rust-100%25%20Pure%20Rust-orange?logo=rust)](https://www.rust-lang.org/)
[![Platforms](https://img.shields.io/badge/Platforms-Windows%20%7C%20Linux%20%7C%20macOS-blue)](https://github.com/albatrossSKY/glasstube/releases)
[![License](https://img.shields.io/badge/License-MIT%20%2F%20Apache--2.0-green)](LICENSE-MIT)

*Zero Electron. Zero Node.js. Zero Chromium runtime bloat. Built on `wgpu`, `rust-glass`, `symphonia`, `cpal`, `sqlx`, and `tokio`.*

<br/>

<img src="docs/screenshots/07-visualizer-studio.png" alt="GlassTube v0.5.0 — WGSL Generative Visualizer Studio & Optical Liquid Glass UI" width="100%"/>

</div>

---

## What's New in v0.5.5

- **Comprehensive 6-Subsystem Diagnostic Dashboard (`gt-core`, `gt-app`, `gt-ui`)**: Upgraded **Settings → Diagnostics** into a live System Health Dashboard reporting **Audio & Bit-Perfect Signal Path** (Source → DAC Hz/format/channels, resampling & DSP bypass), **Audio Output Devices**, **YouTube Resolver Client Matrix** (per-client hits/failures/cooldowns + live probe), **Casting & `hyper` 1.x HTTP Proxy** metrics, **GPU/Visualizer Backend & Artwork Cache**, and **SQLite Integrity / Offline Storage / Auth Security** — all exportable via one-click anonymized **Copy Diagnostics**.
- **Automated Release Consistency (`release_consistency.rs`, `release.yml`)**: Enforces lockstep version synchronization across `Cargo.toml`, `Cargo.lock`, `Info.plist`, `glasstube.iss`, `CHANGELOG.md`, `README.md`, and git tags in CI, and automatically publishes exact `CHANGELOG.md` release notes on every GitHub Release.
- **Security & CI Polish**: Patched `zbus` to `5.19.3`, synchronized `deny.toml` + `.cargo/audit.toml` for clean automated `cargo-audit` & `cargo-deny` runs, and cleared Rust 1.98 Clippy lints.

## Highlights from v0.5.4

- **Cross-Platform Verification Suite & 3-Tier GPU Fallback (`gt-visualizer`, `gt-tests`, CI)**: Added a 3-tier visualizer fallback (`Hardware GPU → Software wgpu [WARP / lavapipe] → CPU Fallback`) and a dedicated **`cross_platform`** test matrix verified on Windows, Linux, and macOS (`macos-15`) covering playback, device switching, casting, authentication, GPU fallback, icons, deep links, and single-instance IPC.
- **Automated Security Pipeline & Adversarial Parser Fuzzing (`security.yml`, `deny.toml`, `.gitleaks.toml`, `security_fuzz.rs`)**: Added continuous & weekly **`cargo-audit`** (RustSec), **`cargo-deny`** (strict OSI license & crates.io policy), **`gitleaks`** secret scanning, and deterministic fuzz/property tests across 14+ untrusted-input parsers — catching and fixing RFC 6265 `Set-Cookie` token validation, interior `..` filename sanitization, and `__Secure-3PAPISID`/`SAPISIDHASH` diagnostic redaction.

## Highlights from v0.5.3

- **Bit-Perfect Signal Path Verification (`gt-output`, `gt-audio`, `gt-dsp`)**: Mathematically verified IEEE-754 bit-exact (`to_bits()`) and `i16`/`i32` PCM preservation across `44.1 / 48 / 88.2 / 96 / 192 kHz` with automatic post-probe DAC sample-rate re-locking, live Signal Path telemetry (`output_sample_rate_hz`, `output_sample_format`, `output_channels`, `resampling_active`, `dsp_bypassed`), and honest mono-downmix detection.
- **Offline Library Self-Healing & SQLite Recovery (`gt-local`, `gt-db`, `gt-app`)**: Enforced transfer-completeness and audio container magic-byte validation to block interrupted downloads and HTML error pages, added normalized `(artist, title)` duplicate detection, wired automatic startup `.part`/corrupt-file cache auditing, and added `PRAGMA integrity_check` + atomic `VACUUM INTO` hot `.bak` snapshots with automatic corruption quarantine & recovery (`Database::open_with_recovery`).
- **macOS CI/Release Reliability**: Consolidated macOS `arm64` + `x64` DMG builds onto a single `macos-15` release job and isolated CI onto `macos-14` to prevent runner-pool queue cancellations.

## Highlights from v0.5.2

- **Authentication Security & Crash-Safe Keyring (`gt-auth`, `gt-app`)**: Upgraded OS Keyring storage to **two-slot copy-on-write transactional chunking with SHA-256 verification** so interrupted saves never corrupt stored credentials; hardened `Set-Cookie` rotation/eviction and complete Sign Out scrubbing across keyring slots, WebView `auth_profile`, SQLite account caches, and stream resolver caches.
- **Multi-Account Persistence Across Restarts (`gt-auth`, `gt-db`, `gt-app`)**: Preserved all personal & Brand Accounts across keyring compaction, single-account YouTube header refreshes, cookie rotations, and app restarts via non-destructive SQLite upserts and `merge_discovered_accounts`.

## Highlights from v0.5.1

- **Hardened YouTube Playback Reliability (`gt-resolver`, `gt-audio`, `gt-app`)**: Expanded to a **6-client InnerTube fallback chain** (`IOS_PRODUCER`, `ANDROID_VR`, `TV_EMBED`, `ANDROID_MUSIC`, `IOS`, `WEB_REMIX`) with automatic `visitorData` caching, per-client adaptive cooldowns, transient chunk retry/backoff (`429`/`5xx`), and transparent mid-stream `403`/`410` client-switching recovery.
- **Mature `hyper` 1.x Casting HTTP Proxy (`gt-cast`)**: Replaced the hand-rolled TCP HTTP parser with a production `hyper` 1.x HTTP/1.1 streaming server featuring strict RFC 9110 `Range` handling (`206`, suffix/open-ended ranges, `416 Range Not Satisfiable`), Slowloris header & upstream idle timeouts, bounded connection concurrency (`503` overload protection), and constant-time stream-token validation.

## Highlights from v0.5.0

- **Advanced Playlist Intelligence Studio (Auto-DJ Evolved)**:
  - **5 Playlist Energy Curves**: Shape your queue along *Peak Arc*, *Warm-Up Ramp*, *Chill Cooldown*, *Rollercoaster*, or *Steady Flow*.
  - **BPM, Camelot Key & Mood Continuity**: Multi-objective optimizer balancing tempo locks (including half-time `0.5×` and double-time `2×` matches), Camelot Wheel harmonic compatibility (*Exact*, *±1 Adjacent*, *Relative Maj/Min*, *Energy Boost +2*), and gradual mood transitions.
  - **Artist Diversity & Duplicate Avoidance**: Configurable minimum artist spacing (`0–5` tracks) plus automatic removal of exact-ID and normalized `artist + title` duplicates (ignoring `(Official Audio)`, `[Remastered]`, `feat.`).
  - **Automatic Per-Track Transitions**: Dynamically selects optimal per-pair transitions (*DJ Bass Swap*, adaptive *Smooth Crossfade*, or clean gapless cuts) and drives the real-time `gt-audio` blender track-by-track.
  - **Interactive Visual Progression Preview**: Live curve canvas showing target vs. actual energy progression, BPM trend sparkline, transition-colored connectors, hoverable track inspection, Flow/Harmonic/Diversity scorecards, and one-click **Apply Plan to Queue**.
- **Local-First Music Discovery Engine (Built on Artist Release Radar)**:
  - **100% Local-First SQLite Rediscovery**: Instantly computes **Forgotten Favorites**, **Tracks You Haven't Heard in Years (Time Capsule)** (oldest archived spins + unplayed local Hi-Res FLAC/MP3 gems), and auto-curated **Local Discovery Playlists** (*Forgotten Favorites*, *Time Capsule Mix*, *Deep Cuts Rediscovery*, *Unplayed Local Hi-Res Gems*) with zero external server required.
  - **Hybrid Online Augmentation**: Discovers **Artists Similar to Your Favorites** (filtering out artists you already play heavily), surfaces **Recently Released Albums** from favorite & similar artists, generates **Listening-History Recommendations** via Watch Radio seeded from your SQLite taste profile, and offers an interactive **Genre Explorer** across 14 curated genres.

## Highlights from v0.4.0 & v0.3.x

- **Reworked Interactive Recap Studio (`v0.4.0`)**: Local-time SQLite analytics with **Listener Persona**, Discovery %, Active Days, Avg Daily Minutes, Peak Hour/Weekday, Hero Spotlight banner, one-click **Play Top Mix**, **Copy Summary**, fully clickable **Top Tracks & Top Artists** leaderboards with cover art & share bars, interactive 24-hour hover heatmap, and clickable Recently Played timeline.
- **Official Vacuum-Tube App Icon Across All OSes (`v0.4.0`)**: Multi-resolution custom vacuum-tube icons embedded in Windows `.exe`/installer, macOS `.app`/`.dmg`, Linux `.desktop`/`.deb`, runtime taskbar, and System Tray.
- **Real, Universally Playable Offline `.m4a` Downloads (`v0.3.3–v0.3.6`)**: Resilient 1 MB ranged downloads with a pure-Rust lossless DASH fMP4 → fast-start `M4A` remuxer (`mp4_remux.rs`) embedding full iTunes metadata tags (`©nam`, `©ART`, `©alb`, `covr` cover art), clean `Artist - Title.m4a` filenames, one-click **Download** buttons on every song row, and **Show in Folder** / clickable local file links in Offline Cache.
- **Equalizer Reliability & Smooth Crossfade by Default (`v0.3.8`)**: Click-free in-place biquad EQ coefficient updates, automatic Bit-Perfect disengage when engaging EQ/FX, SQLite startup restoration, and **Smooth Crossfade (8s)** enabled out of the box.
- **Permanent Sign-In & Broad Audio Device Support (`v0.3.2`, `v0.3.7`)**: Persistent app-scoped WebView auth profile + automatic rotated cookie persistence in OS Keyring across restarts/updates, automatic WASAPI/CoreAudio/ALSA format negotiation for mono/chat headsets, and full **Play / Shuffle / Download** right-click context menus on Albums, Playlists & Podcasts.
- **Cast to Speakers & TVs, Wake-Up Alarms & Playback Health (`v0.3.0`)**: Pure-Rust **Chromecast**, **DLNA/UPnP**, and **AirPlay 1 (RAOP)** casting with built-in LAN HTTP audio proxy; persistent **Wake-Up Alarms** with quadratic volume fade-in and Snooze; live **Playback Health Check** + privacy-redacted **Copy Diagnostics**; hardened PIN-protected **Phone LAN Web Remote**; dual `MIT OR Apache-2.0` licensing; and signed Windows/macOS release workflows.

---

## Screenshots

<table>
  <tr>
    <td width="50%">
      <strong>Advanced Playlist Intelligence Studio (v0.5.0)</strong><br/>
      <sub>Interactive energy progression curves, BPM &amp; Camelot harmonic compatibility, mood transitions, artist diversity, duplicate avoidance, automatic per-track DJ transitions, and visual progression preview.</sub>
      <br/><br/>
      <img src="docs/screenshots/14-playlist-intelligence.png" alt="GlassTube v0.5.0 Advanced Playlist Intelligence Studio"/>
    </td>
    <td width="50%">
      <strong>Local-First Music Discovery Engine (v0.5.0)</strong><br/>
      <sub>Auto-curated local Discovery Playlists, Similar Artists, Recently Released Albums, Forgotten Favorites, Time Capsule (unheard in years + unplayed local Hi-Res), History Radio, and Genre Explorer.</sub>
      <br/><br/>
      <img src="docs/screenshots/15-discovery-engine.png" alt="GlassTube v0.5.0 Local-First Music Discovery Engine"/>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <strong>Interactive Recap Studio (v0.4.0)</strong><br/>
      <sub>Private local-time SQLite analytics with Listener Persona, Hero Spotlight, Play Top Mix, Copy Summary, clickable Top Tracks &amp; Top Artists with artwork, and an interactive 24-hour heatmap.</sub>
      <br/><br/>
      <img src="docs/screenshots/06-recap.png" alt="GlassTube Interactive Recap Studio"/>
    </td>
    <td width="50%">
      <strong>Cast to Speakers &amp; TVs (Chromecast, DLNA &amp; AirPlay)</strong><br/>
      <sub>Pure-Rust mDNS/SSDP speaker discovery, local LAN HTTP audio proxy, floating Liquid Glass Cast controller, and active Wake-Up Alarm fade-in banner.</sub>
      <br/><br/>
      <img src="docs/screenshots/12-cast-speakers-tvs.png" alt="GlassTube Cast to Speakers and TVs Popover and Wake-Up Alarm Banner"/>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <strong>Playback Health Diagnostics &amp; Wake-Up Alarm Scheduler</strong><br/>
      <sub>One-click live YouTube stream/container health check, anonymized Copy Diagnostics, and persistent Wake-Up Alarms with weekday presets and smooth volume fade-in.</sub>
      <br/><br/>
      <img src="docs/screenshots/13-wake-alarm-health-diagnostics.png" alt="GlassTube Playback Health Diagnostics and Wake-Up Alarm Scheduler"/>
    </td>
    <td width="50%">
      <strong>Generative WGSL Visualizer Studio (10 Live GPU Scenes)</strong><br/>
      <sub>3-pane workspace with searchable GPU preset thumbnails, 60fps WGSL ping-pong feedback canvas, live BPM/beat telemetry, and real-time optical &amp; feedback controls.</sub>
      <br/><br/>
      <img src="docs/screenshots/07-visualizer-studio.png" alt="GlassTube Generative WGSL Visualizer Studio"/>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <strong>True Full-Screen Cinema Mode (<code>F11</code>)</strong><br/>
      <sub>Borderless edge-to-edge <em>Smashing Acid Fractals</em> with an auto-hiding frosted Liquid Glass HUD, quick transport controls, and Mix randomizer.</sub>
      <br/><br/>
      <img src="docs/screenshots/08-visualizer-cinema.png" alt="GlassTube Visualizer Full-Screen Cinema Mode"/>
    </td>
    <td width="50%">
      <strong>Sound Lab, Per-Device AutoEq, WSOLA &amp; Live EQ Curve</strong><br/>
      <sub>Click-free 10/24-band EQ, AutoEq headphone profiles, independent WSOLA speed/pitch shifting, Podcast Skip Silence, glowing A–B loop markers, and drag-and-drop Up Next.</sub>
      <br/><br/>
      <img src="docs/screenshots/09-sound-lab-v02.png" alt="Sound Lab with WSOLA Time-Pitch, Skip Silence, A-B Loop & Auto-DJ Queue"/>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <strong>Spotify / Apple Music / CSV Playlist Importer</strong><br/>
      <sub>Paste any public Spotify or Apple Music URL (or plain text / CSV) to match tracks on YouTube Music with confidence scoring and one-click playlist creation.</sub>
      <br/><br/>
      <img src="docs/screenshots/10-playlist-importer.png" alt="Spotify and Apple Music Playlist Importer Match Preview"/>
    </td>
    <td width="50%">
      <strong>Desktop Companions, System Tray, Phone LAN Remote QR &amp; OBS Overlay</strong><br/>
      <sub>Close-to-Tray, Floating Mini-Player &amp; Click-Through Floating Lyrics launchers, plus a PIN-hardened Wi-Fi Phone Remote QR code and one-click OBS Browser Source URL copy.</sub>
      <br/><br/>
      <img src="docs/screenshots/11-companions-remote-qr.png" alt="Desktop Companions, System Tray and Phone LAN Web Remote QR Code"/>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <strong>Home Feed, Frosted Track Grid &amp; Up Next Queue</strong><br/>
      <sub>Multi-column frosted Liquid Glass song tiles with one-click Download, Artist Release Radar, one-click shelf <em>Play All</em>, clickable Artist &amp; Album links, and live radio tuning chips.</sub>
      <br/><br/>
      <img src="docs/screenshots/01-home.png" alt="Home Feed and Up Next Queue Drawer"/>
    </td>
    <td width="50%">
      <strong>Immersive Now Playing, Visualizers &amp; Synced Lyrics</strong><br/>
      <sub>Dynamically scaling high-res artwork (up to 1200px), Song ↔ Music Video toggle, 5 GPU visualizers (including Circular Halo &amp; Aurora Ribbons), and synced karaoke lyrics with Romaji/Korean romanization.</sub>
      <br/><br/>
      <img src="docs/screenshots/02-now-playing.png" alt="Immersive Now Playing with Spectrum Visualizer and Synced Lyrics"/>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <strong>Album &amp; Playlist Detail Views</strong><br/>
      <sub>Dynamic Liquid Glass backdrop tinted live from album cover art, full right-click context menus, instant track filtering &amp; sorting, offline downloads, playlist deduplication, and M3U/CSV export.</sub>
      <br/><br/>
      <img src="docs/screenshots/03-album-detail.png" alt="Album Detail View"/>
    </td>
    <td width="50%">
      <strong>Explore — Charts, Moods &amp; Discovery</strong><br/>
      <sub>Borderless cover cards, Artist Release Radar, Moods &amp; Genres glass tiles, and official YouTube Music prioritization over YouTube music videos.</sub>
      <br/><br/>
      <img src="docs/screenshots/04-explore.png" alt="Explore Page"/>
    </td>
  </tr>
</table>

---

## Key Features

### Optical Liquid Glass Interface & Visualizer Studio
- **GPU-Accelerated Liquid Glass (`rust-glass` + `wgpu`)**: Real-time multi-pass optical blur and refraction dynamically tinted from the active album art palette, **5 Glass Studio Theme Presets** (*Frosted Obsidian*, *Warm Vinyl Amber*, *Crystal Ice*, *OLED Pitch Black*, *Synthwave Neon*), Backdrop Intensity & Specular Rim Glow sliders, Adaptive GPU Quality modes (`Auto`, `Full Liquid Glass`, `Balanced`, `Eco`), Light & Dark themes, and `Comfortable` / `Compact` track list density.
- **WGSL Generative Graphic Visualizer Studio (`gt-visualizer`)**: 10 reactive GPU shaders (*Feedback Dream*, *Smashing Acid Fractals*, *Vector Echoes*, *Circular Album Halo*, *Aurora Ribbons*, *Spiral Bloom*, *Spectrum Starburst*, *Prism Cathedral*, *Liquid Drift*, *Matrix LED*) with ping-pong feedback render targets, 64-band FFT & beat-energy tracking, custom preset persistence, and True Full-Screen Cinema Mode (`F11`).
- **Seamless Frameless Glass Chrome & Power-User Controls**: Custom Liquid Glass title bar on Windows 11/10 (native rounded corners, drop shadows, Aero Snap), native **mouse Back/Forward side-button** history navigation, full **Right-Click Context Menus** everywhere (including *Play / Shuffle / Download* on Albums, Playlists & Podcasts), **Drag-and-Drop Queue Reordering**, and **Live Animated 3-Bar EQ Indicators**.
- **Persistent Native Google Sign-In & Multi-Account Support**: Persistent app-scoped native WebView sign-in (`--auth-webview`) + DevTools cookie paste fallback, automatic rotating `Set-Cookie` persistence in OS Keyring (Windows Credential Manager, macOS Keychain, Linux Secret Service), Brand Account switcher, and Guest Preview mode.

### Native Rust Audio Engine, Bit-Perfect Output & Advanced Playlist Intelligence
- **Pure-Rust Streaming & Playback (`symphonia` + `cpal` + `rtrb`)**: Direct range-chunked streaming with automatic multi-format WASAPI/CoreAudio/ALSA endpoint negotiation, instant live-timestamp scrubbing, gapless next-track preloading, 4-point Hermite cubic resampling, loudness normalization (`loudnessDb`), and clickless **A–B Section Looping** (`[` / `]`).
- **Advanced Playlist Intelligence Studio**: Energy progression curves (*Peak Arc*, *Warm-Up Ramp*, *Chill Cooldown*, *Rollercoaster*, *Steady Flow*), half/double-time BPM & Camelot Wheel harmonic key optimization, smooth mood transitions, artist diversity spacing, exact & normalized duplicate avoidance, automatic per-track DJ transitions (*DJ Bass Swap* / adaptive *Smooth Crossfade*), and a live interactive progression preview canvas.
- **Bit-Perfect Exclusive Mode & Per-Device AutoEq**: Per-track native sample-rate locking with unity-gain (`1.0`) DSP bypass, interactive Signal Path & Output Device switcher popover, and **automatic per-device Sound Lab / AutoEq profile switching** stored in SQLite.
- **Studio Sound Lab**:
  - Real-time logarithmic **EQ Frequency Response Graph** (`20 Hz → 20 kHz`) with click-free in-place biquad updates
  - **10-Band Graphic EQ** (22 studio presets), **24-Band Parametric EQ**, searchable **AutoEq Headphone/IEM profiles**, and **Equalizer APO / Peace** import & export
  - **Independent WSOLA Time-Stretcher (`0.5×–2.0×`) & Pitch Shifter (`-6..+6` st)**, **Podcast Skip Silence DSP**, **Podcast/DJ Mix Auto-Resume Memory**, live **Slowed + Reverb**, **Nightcore**, **Sub-Bass Boost**, **Headphone Crossfeed**, and bass-preserving **Mid/Side Vocal Remover (Karaoke)**
  - **Smooth Crossfade (8s)** enabled by default, **BPM & Camelot Key Analyzer**, and **Per-Track Overrides** (trim start/end, per-song gain dB)

### Local-First Music Discovery, Offline `.m4a` Downloads & Local Hi-Res Library
- **Local-First Music Discovery Engine**: Instant SQLite **Forgotten Favorites**, **Time Capsule (Tracks You Haven't Heard in Years + Unplayed Local Hi-Res Gems)**, and local **Discovery Playlists**, augmented with **Similar Artists**, **Recently Released Albums (Release Radar)**, **Listening-History Recommendations**, and a 14-genre **Genre Explorer**.
- **Universally Playable Offline Downloads**: One-click Download buttons on every track row, resilient 1 MB ranged chunk downloads, and a pure-Rust lossless DASH fMP4 → fast-start `M4A` remuxer embedding full iTunes metadata tags & cover art under clean `Artist - Title.m4a` filenames, with clickable local links and **Show in Folder**.
- **Local Hi-Res Scanner (`lofty`) & Smart Hybrid FLAC Matching**: Indexes FLAC, ALAC, WAV, AIFF, MP3, M4A, and OGG folders (`24b/192kHz`), transparently upgrading cloud YTM tracks to your matching local lossless files on the fly, alongside SQLite **Smart Playlists**, **Playlist Importer** (Spotify, Apple Music, CSV, M3U, text), **Deduplication**, and **M3U / CSV** export.

### Casting, Wake-Up Alarms, Desktop Companions & Social Ecosystem
- **Cast to Speakers & TVs (`gt-cast`)**: Pure-Rust **Chromecast (CastV2)**, **DLNA / UPnP MediaRenderer**, and **AirPlay 1 (RAOP)** casting with a built-in LAN HTTP audio proxy supporting both YouTube Music streams and local FLAC files.
- **Wake-Up Alarms & Playback Health Diagnostics**: Scheduled playlists/stations with smooth quadratic volume fade-in (`15s–180s`) and Snooze; one-click live YouTube stream/container health probe and privacy-redacted **Copy Diagnostics**.
- **Native System Tray, Mini-Player, Floating Lyrics & Hardened Phone LAN Remote**: Cross-platform System Tray + Close-to-Tray, always-on-top **Floating Mini-Player** (`--mini-player`), click-through **Desktop Floating Lyrics** (`--desktop-lyrics`), PIN-hardened **Phone LAN Web Remote** (scannable QR code, strict `Origin` checks, brute-force lockout), and transparent **OBS / Twitch Browser Source** (`/overlay`).
- **Immersive Now Playing, Synced Lyrics, Recap Studio, Scrobbling & Jam Rooms**: 3-tier synced karaoke lyrics with Japanese/Korean romanization, clock-synced Music Video mode (`360p–1080p` via optional `ffmpeg`), SponsorBlock auto-skip, chapters, interactive **Recap Studio**, `Ctrl+K` Command Palette, OS media controls (SMTC / MPRIS2 / macOS Now Playing), Discord RPC, **Last.fm / ListenBrainz / Maloja** scrobbling with offline SQLite retry queue, **Listen Together Jam Rooms**, AccessKit labels, and **7 UI languages**.

---

## Installation & Building

### Prebuilt Binaries
Download the latest release for **Windows** (`.zip` / installer), **Linux** (`.tar.gz` / `.deb`), or **macOS** (Apple Silicon & Intel `.dmg`) from [**GitHub Releases**](https://github.com/albatrossSKY/glasstube/releases).

### Build from Source

#### Prerequisites
- **Rust 1.92+** (`rustup update stable`)
- **Linux only:**
  ```bash
  sudo apt-get install -y \
    libasound2-dev libxkbcommon-dev libxkbcommon-x11-dev \
    libwayland-dev libx11-dev libxi-dev libxcursor-dev libxrandr-dev \
    libvulkan1 libgtk-3-dev libwebkit2gtk-4.1-dev libsoup-3.0-dev \
    libdbus-1-dev pkg-config
  ```
- **Optional runtime extras:** `ffmpeg` on `PATH` for Music Video mode; `yt-dlp` on `PATH` as an automatic fallback stream resolver.

#### Compile & Run
```bash
git clone https://github.com/albatrossSKY/glasstube.git
cd glasstube

# Optimized native release binary (target/release/glasstube)
cargo build --release --locked -p gt-app

# Run the release binary
./target/release/glasstube
```

---

## Keyboard & Mouse Shortcuts

| Input | Action |
|---|---|
| `Ctrl+K` / `Cmd+K` | Open / Close Floating Command Palette (paste any YouTube URL!) |
| `Ctrl+F` / `Cmd+F` | Jump to Search |
| `Mouse Back` / `Alt+←` | Navigate Back (closes overlays → pops Detail → previous page) |
| `Mouse Forward` / `Alt+→` | Navigate Forward |
| `Alt+1` … `Alt+8` | Jump directly to Home / Explore / Search / Library / Sound Lab / Visualizer / Recap / Settings |
| `Right-Click` | Open Liquid Glass Context Menu on any track, album/playlist card, or queue item |
| `Space` | Play / Pause |
| `N` / `P` | Next / Previous Track |
| `←` / `→` | Seek −5s / +5s |
| `[` / `]` | Set A–B Loop Start / End marker (press again to clear) |
| `M` / `S` / `R` | Mute / Toggle Shuffle / Cycle Repeat |
| `Q` | Toggle Up Next Queue Drawer (with Drag-and-Drop & Auto-DJ Studio shortcut) |
| `V` | Open Generative Visualizer Studio |
| `F11` | Toggle True Full-Screen Visualizer Cinema Mode (`Esc` to exit) |
| `L` or `F` | Toggle Immersive Now Playing, Lyrics & Visualizers (`Esc` to close) |
| `Ctrl+Alt+Space/←/→` | Global Media Hotkeys (Windows) |

---

## Architecture (20 Pure-Rust Crates)

| Crate | Purpose |
|---|---|
| `gt-core` | Shared domain models, events, Playlist Intelligence, Discovery Engine, DSP/local/ecosystem/theme types, diagnostics redaction & 7-language `i18n` |
| `gt-config` | OS-native `ProjectDirs` paths & atomic TOML configuration |
| `gt-db` | Async SQLite (`sqlx`) migrations (`0001..0007`), local-first Discovery engine (Forgotten Favorites, Time Capsule, local mixes), Wake-Up Alarms, device AutoEq profiles, resume memory, Release Radar, Recap & scrobble queue |
| `gt-auth` | `SAPISIDHASH` signer, hardened cookie rotation/eviction, crash-safe two-slot SHA-256 OS Keyring store, multi-account profile merger & persistent app-scoped native WebView sign-in |
| `gt-innertube` | `WEB_REMIX` InnerTube API client, Spotify/Apple Music/CSV Playlist Importer, Artist Release Radar, Similar Artists & Genre Discovery |
| `gt-artwork` | Async CDN-upgrading artwork fetcher/resizer with SHA-256 disk cache & vibrant palette extractor |
| `gt-resolver` | Expiry-aware 6-client stream resolver (`IOS_PRODUCER` → `ANDROID_VR` → `TV_EMBED` → `ANDROID_MUSIC` → `IOS` → `WEB_REMIX` + `yt-dlp` fallback), `visitorData` caching, per-client adaptive cooldowns & live Playback Health probe |
| `gt-dsp` | Click-free Biquad EQ, AutoEq/APO import/export, WSOLA Time-Stretch & Pitch Shifter, Podcast Skip Silence, Freeverb, Vocal Remover, BPM/Camelot Key analyzer & **Advanced Playlist Intelligence** optimizer |
| `gt-output` | `cpal` audio device enumeration, multi-format WASAPI/CoreAudio/ALSA fallback, wait-free `rtrb` ring buffer & Bit-Perfect rate locking |
| `gt-audio` | Chunked HTTP range streamer with retry/backoff & 403/410 recovery, Symphonia decoder, cubic resampler, gapless engine, per-track automatic AutoMix transitions, A–B loop & 64-band FFT/beat/BPM analyzer |
| `gt-lyrics` | Synced/Enhanced LRC parser, Japanese/Korean romanizer, LRCLIB/YTM waterfall, SponsorBlock & chapters |
| `gt-video` | Video stream variant selector & A/V clock-synced `ffmpeg` frame pipeline |
| `gt-local` | `lofty` Hi-Res scanner, Smart Hybrid FLAC matcher, ranged offline downloader, pure-Rust DASH fMP4 → fast-start `M4A` remuxer/tagger & M3U/CSV/dedup tools |
| `gt-cast` | Pure-Rust mDNS/SSDP discovery, hardened **`hyper` 1.x** LAN HTTP streaming proxy (RFC 9110 `Range`/`416`, timeouts & concurrency limits) & **Chromecast / DLNA / AirPlay 1** casting controllers |
| `gt-platform` | Frameless Windows glass chrome & mouse back/forward hook, official app icon assets, file-manager reveal/open, cross-platform System Tray (`tray-icon` + `ksni`), `souvlaki` OS media controls, deep links & single-instance IPC |
| `gt-integrations` | Local WebSocket `ControlBus`, PIN-hardened Phone LAN Web Remote + QR code generator, OBS Streamer Overlay server, Discord RPC IPC, Last.fm/ListenBrainz/Maloja scrobbler, Jam Rooms & GitHub updater |
| `gt-visualizer` | `wgpu` WGSL ping-pong feedback Generative Graphic Visualizer engine (10 presets + GPU thumbnail generator + multi-threaded CPU fallback) |
| `gt-ui` | `rust-glass` GPU Liquid Glass UI, Glass Studio themes, Advanced Playlist Intelligence Studio, Local-First Discovery Engine, Interactive Recap Studio, Visualizer Studio, Context Menus, Drag-and-Drop Queue, Sound Lab & Settings |
| `gt-app` | Binary entrypoint (`glasstube`), `--mini-player` & `--desktop-lyrics` companion windows, Tokio runtime, Wake-Up Alarm scheduler, playback controller & OS/social bridge |
| `gt-tests` | Cross-crate E2E integration, DSP soak, zero-flicker layout regression & headless GPU screenshot suite |

---

## Development & Verification

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

To regenerate the documentation screenshots locally using `rust-glass`'s headless `wgpu` renderer:
```bash
cargo test -p gt-tests --test capture_screenshots -- --ignored --nocapture
```

## License

Dual-licensed under **MIT** ([`LICENSE-MIT`](LICENSE-MIT)) or **Apache-2.0** ([`LICENSE-APACHE`](LICENSE-APACHE)), at your option.

> **Disclaimer:** GlassTube is an independent, unofficial open-source desktop client and is not affiliated with, endorsed by, or sponsored by Google LLC or YouTube.
