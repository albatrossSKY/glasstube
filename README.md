<div align="center">

# GlassTube

**A 100% pure-Rust, cross-platform native desktop client for YouTube Music with an optical Liquid Glass GPU interface & WGSL Generative Visualizer Studio.**

[![CI](https://github.com/albatrossSKY/glasstube/actions/workflows/ci.yml/badge.svg)](https://github.com/albatrossSKY/glasstube/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/albatrossSKY/glasstube?display_name=tag&color=e53935)](https://github.com/albatrossSKY/glasstube/releases)
[![Rust](https://img.shields.io/badge/Rust-100%25%20Pure%20Rust-orange?logo=rust)](https://www.rust-lang.org/)
[![Platforms](https://img.shields.io/badge/Platforms-Windows%20%7C%20Linux%20%7C%20macOS-blue)](https://github.com/albatrossSKY/glasstube/releases)
[![License](https://img.shields.io/badge/License-MIT%20%2F%20Apache--2.0-green)](LICENSE-MIT)

*Zero Electron. Zero Node.js. Zero Chromium runtime bloat. Built on `wgpu`, `rust-glass`, `symphonia`, `cpal`, and `tokio`.*

<br/>

<img src="docs/screenshots/07-visualizer-studio.png" alt="GlassTube v0.2.0 — WGSL Generative Visualizer Studio & Optical Liquid Glass UI" width="100%"/>

</div>

---

## What's New in v0.3.0

- **Cast to Speakers & TVs (`gt-cast`)**: Pure-Rust network casting to **Chromecast**, **DLNA / UPnP MediaRenderers** (Sonos, AVRs, Smart TVs), and **AirPlay 1 (RAOP)** speakers — with a built-in LAN HTTP audio proxy supporting both YouTube Music streams and local Hi-Res FLAC files, plus a floating Liquid Glass Player Bar Cast controller.
- **Wake-Up Alarm (Partner to Sleep Timer)**: Schedule any YouTube Music playlist, station, or queue to start at a chosen local time with a smooth quadratic volume fade-in ramp (`15s–180s`), weekday repeat presets, **Snooze (9m)**, and background System Tray scheduling.
- **Playback Health Check & Privacy-Safe Diagnostics**: One-click live YouTube stream + 64 KB Range/container health probe, actionable in-app stream error banner, **Copy Diagnostics** (auto-redacts cookies, PINs, tokens, IPs & signed URLs), and a daily scheduled GitHub Actions health workflow.
- **Security Hardening, Dual Licensing & Release Signing**: Locked-down Phone LAN Web Remote with mandatory auto-generated 6-digit PINs, strict `Origin` header verification, restricted CORS, and 5-attempt/60s brute-force lockout; added `LICENSE-APACHE`; wired Windows Authenticode & macOS Developer ID signing + Apple Notarization into `.github/workflows/release.yml` (see [`docs/RELEASE_SIGNING.md`](docs/RELEASE_SIGNING.md)).
- **Modular Codebase Architecture**: Split `gt-app/src/main.rs` and `gt-ui/src/shell.rs` into focused submodules for safer, cleaner maintenance.

## Highlights from v0.2.0

- **Full-Screen Generative Graphic Visualizer Studio (`gt-visualizer`)**: Custom `wgpu` WGSL ping-pong feedback GPU renderer (with multi-threaded CPU fallback), **10 distinct reactive scenes** (*Feedback Dream*, *Smashing Acid Fractals*, *Vector Echoes*, *Circular Album Halo*, *Aurora Ribbons*, *Spiral Bloom*, *Spectrum Starburst*, *Prism Cathedral*, *Liquid Drift*, *Matrix LED*), live GPU preset thumbnails, 64-band FFT + spectral-flux beat & BPM detection, live parameter inspector with custom preset saving, and **True Full-Screen Cinema Mode (`F11`)** with auto-hiding Liquid Glass HUD.
- **Glass Studio Themes & Power-User UX**: 5 curated optical material presets (*Frosted Obsidian*, *Warm Vinyl Amber*, *Crystal Ice*, *OLED Pitch Black*, *Synthwave Neon*) + Backdrop Intensity & Specular Rim Glow sliders, **Right-Click Liquid Glass Context Menus** everywhere (with inline *Add to Playlist* picker), **True Drag-and-Drop Queue Reordering**, and **Live Animated 3-Bar EQ Indicators**.
- **Advanced Audio & DJ Tools**: **Per-Device AutoEq & Sound Lab Auto-Switching** (remembers profiles per headphones/DAC), **A–B Section Loop** (`[` / `]` + glowing seek-bar markers), **Pure-Rust WSOLA Time-Stretch (`0.5×–2.0×`) & Independent Pitch Shifter (`-6..+6` semitones)**, **Auto-DJ Harmonic Queue Sort** (Camelot Wheel + BPM path solver), **Podcast & DJ Mix Resume Memory** (tracks ≥ 10 min), and real-time **Skip Silence DSP**.
- **Discovery & Migration Powerhouses**: **Playlist Importer** for public Spotify & Apple Music URLs, CSV, M3U, and plain text with concurrent YouTube Music fuzzy matching & interactive confidence review, plus an **Artist Release Radar** (*New Releases from Your Artists*) on Home & Explore.
- **System Tray, Floating Mini-Player & Desktop Floating Lyrics**: Native cross-platform **System Tray** icon + media menu + **Close to System Tray**, always-on-top frameless **Floating Liquid Glass Mini-Player** (`--mini-player`), and always-on-top **Desktop Floating Karaoke Lyrics** (`--desktop-lyrics`) with click-through lock mode.
- **Phone LAN Web Remote (QR Code) & OBS/Twitch Streamer Overlay**: Built-in local Wi-Fi **Phone Web Remote** (`/`) paired via a **scannable vector QR code** right in Settings (with optional PIN), transparent Liquid Glass **OBS / Twitch Browser Source** (`/overlay` with `?theme=dark|light|neon&compact=1`), and CORS-enabled `/api/now-playing` JSON endpoint.

---

## Screenshots

<table>
  <tr>
    <td width="50%">
      <strong>Cast to Speakers &amp; TVs (Chromecast, DLNA &amp; AirPlay)</strong><br/>
      <sub>Pure-Rust mDNS/SSDP speaker discovery, local LAN HTTP audio proxy, floating Liquid Glass Cast controller, and active Wake-Up Alarm fade-in banner.</sub>
      <br/><br/>
      <img src="docs/screenshots/12-cast-speakers-tvs.png" alt="GlassTube Cast to Speakers and TVs Popover and Wake-Up Alarm Banner"/>
    </td>
    <td width="50%">
      <strong>Playback Health Diagnostics &amp; Wake-Up Alarm Scheduler</strong><br/>
      <sub>One-click live YouTube stream/container health check, anonymized Copy Diagnostics, and persistent Wake-Up Alarms with weekday presets and smooth volume fade-in.</sub>
      <br/><br/>
      <img src="docs/screenshots/13-wake-alarm-health-diagnostics.png" alt="GlassTube Playback Health Diagnostics and Wake-Up Alarm Scheduler"/>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <strong>Generative WGSL Visualizer Studio (10 Live GPU Scenes)</strong><br/>
      <sub>3-pane workspace with searchable GPU preset thumbnails, 60fps WGSL ping-pong feedback canvas, live BPM/beat telemetry, and real-time optical &amp; feedback controls.</sub>
      <br/><br/>
      <img src="docs/screenshots/07-visualizer-studio.png" alt="GlassTube Generative WGSL Visualizer Studio"/>
    </td>
    <td width="50%">
      <strong>True Full-Screen Cinema Mode (<code>F11</code>)</strong><br/>
      <sub>Borderless edge-to-edge <em>Smashing Acid Fractals</em> with an auto-hiding frosted Liquid Glass HUD, quick transport controls, and Mix randomizer.</sub>
      <br/><br/>
      <img src="docs/screenshots/08-visualizer-cinema.png" alt="GlassTube Visualizer Full-Screen Cinema Mode"/>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <strong>Sound Lab v0.2, Per-Device AutoEq, WSOLA &amp; Auto-DJ Queue</strong><br/>
      <sub>Auto-switching per-device Sound Lab profiles, independent WSOLA speed/pitch shifting, Podcast Skip Silence, glowing A–B loop seek markers, drag-and-drop Up Next, and Camelot Auto-DJ harmonic sort.</sub>
      <br/><br/>
      <img src="docs/screenshots/09-sound-lab-v02.png" alt="Sound Lab v0.2 with WSOLA Time-Pitch, Skip Silence, A-B Loop & Auto-DJ Queue"/>
    </td>
    <td width="50%">
      <strong>Spotify / Apple Music / CSV Playlist Importer</strong><br/>
      <sub>Paste any public Spotify or Apple Music URL (or plain text / CSV) to match tracks on YouTube Music with confidence scoring and one-click playlist creation.</sub>
      <br/><br/>
      <img src="docs/screenshots/10-playlist-importer.png" alt="Spotify and Apple Music Playlist Importer Match Preview"/>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <strong>Desktop Companions, System Tray, Phone LAN Remote QR &amp; OBS Overlay</strong><br/>
      <sub>Close-to-Tray, Floating Mini-Player &amp; Click-Through Floating Lyrics launchers, plus a scannable Wi-Fi Phone Remote QR code and one-click OBS Browser Source URL copy.</sub>
      <br/><br/>
      <img src="docs/screenshots/11-companions-remote-qr.png" alt="Desktop Companions, System Tray and Phone LAN Web Remote QR Code"/>
    </td>
    <td width="50%">
      <strong>Home Feed, Frosted Track Grid &amp; Up Next Queue</strong><br/>
      <sub>Multi-column frosted Liquid Glass song tiles, Artist Release Radar, one-click shelf <em>Play All</em>, clickable Artist &amp; Album links, live radio tuning chips, and seamless glass title bar.</sub>
      <br/><br/>
      <img src="docs/screenshots/01-home.png" alt="Home Feed and Up Next Queue Drawer"/>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <strong>Immersive Now Playing, Visualizers &amp; Synced Lyrics</strong><br/>
      <sub>Dynamically scaling high-res artwork (up to 1200px), Song ↔ Music Video toggle, 5 GPU visualizers (including Circular Halo &amp; Aurora Ribbons), and synced karaoke lyrics with Romaji/Korean romanization.</sub>
      <br/><br/>
      <img src="docs/screenshots/02-now-playing.png" alt="Immersive Now Playing with Spectrum Visualizer and Synced Lyrics"/>
    </td>
    <td width="50%">
      <strong>Album &amp; Playlist Detail Views</strong><br/>
      <sub>Dynamic Liquid Glass backdrop tinted live from album cover art, right-click context menus, instant track filtering &amp; sorting, offline pinning, playlist deduplication, and M3U/CSV export.</sub>
      <br/><br/>
      <img src="docs/screenshots/03-album-detail.png" alt="Album Detail View"/>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <strong>Explore — New Releases, Charts &amp; Moods</strong><br/>
      <sub>Borderless cover cards, Artist Release Radar, compact Moods &amp; Genres glass tiles, and official YouTube Music prioritization over YouTube music videos.</sub>
      <br/><br/>
      <img src="docs/screenshots/04-explore.png" alt="Explore Page"/>
    </td>
    <td width="50%">
      <strong>Always-On Local Recap &amp; Listen Together Jam Rooms</strong><br/>
      <sub>Private SQLite listening analytics (streaks, 24-hour heatmap, day-of-week chart, Top Tracks &amp; Top Artists) plus built-in WebSocket Jam Rooms for synced group listening.</sub>
      <br/><br/>
      <img src="docs/screenshots/06-recap.png" alt="Always-On Local Recap Dashboard"/>
    </td>
  </tr>
</table>

---

## Key Features

### Optical Liquid Glass Interface & Visualizer Studio
- **GPU-Accelerated Liquid Glass (`rust-glass` + `wgpu`)**: Real-time multi-pass optical blur and refraction dynamically tinted from the active album art palette, **5 Glass Studio Theme Presets**, Backdrop Intensity & Specular Rim Glow sliders, Adaptive GPU Quality modes (`Auto`, `Full Liquid Glass`, `Balanced`, `Eco`), Light & Dark themes, and `Comfortable` / `Compact` track list density.
- **WGSL Generative Graphic Visualizer Studio (`gt-visualizer`)**: 10 reactive GPU shaders with ping-pong feedback render targets, 64-band FFT & beat-energy tracking, custom preset persistence, and True Full-Screen Cinema Mode (`F11`).
- **Seamless Frameless Glass Chrome & Power-User Controls**: Custom Liquid Glass title bar on Windows 11/10 (native rounded corners, drop shadows, Aero Snap), native **mouse Back/Forward side-button** history navigation, **Right-Click Context Menus**, **Drag-and-Drop Queue Reordering**, and **Live Animated 3-Bar EQ Indicators**.
- **Native Google Sign-In & Multi-Account Support**: Ephemeral private-mode native WebView sign-in (`--auth-webview`, releases 100% of WebView memory on close) + DevTools cookie paste fallback, automatic rotating cookie persistence, OS Keyring credential encryption (Windows Credential Manager, macOS Keychain, Linux Secret Service), Brand Account switcher, and Guest Preview mode.

### Native Rust Audio Engine, Bit-Perfect Output & Studio Sound Lab
- **Pure-Rust Streaming & Playback (`symphonia` + `cpal` + `rtrb`)**: Direct range-chunked streaming with instant live-timestamp scrubbing, gapless next-track preloading, 4-point Hermite cubic resampling, loudness normalization (`loudnessDb`), and clickless **A–B Section Looping** (`[` / `]`).
- **Bit-Perfect Exclusive Mode & Per-Device AutoEq**: Per-track native sample-rate locking with unity-gain (`1.0`) DSP bypass, interactive Signal Path & Output Device switcher popover, and **automatic per-device Sound Lab / AutoEq profile switching** stored in SQLite.
- **Studio Sound Lab**:
  - Real-time logarithmic **EQ Frequency Response Graph** (`20 Hz → 20 kHz`)
  - **10-Band Graphic EQ** (22 studio presets), **24-Band Parametric EQ**, searchable **AutoEq Headphone/IEM profiles**, and **Equalizer APO / Peace** import & export
  - **Independent WSOLA Time-Stretcher (`0.5×–2.0×`) & Pitch Shifter (`-6..+6` st)**, **Podcast Skip Silence DSP**, **Podcast/DJ Mix Auto-Resume Memory**, live **Slowed + Reverb**, **Nightcore**, **Sub-Bass Boost**, **Headphone Crossfeed**, and bass-preserving **Mid/Side Vocal Remover (Karaoke)**
  - **BPM & Camelot Wheel Key Analyzer**, **Auto-DJ Harmonic Queue Sort**, **AutoMix** (Smooth Crossfade & DJ Bass Swap), and **Per-Track Overrides** (trim start/end, per-song gain dB)

### Desktop Companions, Phone LAN Remote & Streamer Ecosystem
- **Native System Tray & Close-to-Tray**: Native tray icon (Win32 Shell_NotifyIcon, macOS NSStatusItem, pure-Rust Linux `ksni` D-Bus StatusNotifierItem) with full playback/companion menu and optional background minimize on close.
- **Floating Liquid Glass Mini-Player (`--mini-player`)**: Frameless, always-on-top `418×128` pill window with album art, transport controls, live seek bar, and 16-bar FFT spectrum.
- **Desktop Floating Karaoke Lyrics (`--desktop-lyrics`)**: Always-on-top synced two-line lyric bar with click-through lock mode (`WS_EX_TRANSPARENT`) unlockable from System Tray or Settings.
- **Phone LAN Web Remote & OBS / Twitch Overlay**: Scannable QR code in Settings pairs any phone/tablet on your local Wi-Fi (playback, seek, volume, queue jump, live YTM Search & Play, optional PIN), plus a transparent Liquid Glass **OBS Browser Source** (`/overlay`) and `/api/now-playing` JSON API.

### Discovery, Local Hi-Res Library & Social Ecosystem
- **Playlist Importer & Artist Release Radar**: Import playlists from **Spotify**, **Apple Music**, **CSV**, **M3U**, or plain text with interactive YouTube Music fuzzy matching, and follow new drops from your favorite artists with **Release Radar**.
- **Local Hi-Res Scanner (`lofty`) & Smart Hybrid FLAC Matching**: Indexes FLAC, ALAC, WAV, AIFF, MP3, M4A, and OGG folders (`24b/192kHz`), transparently upgrading cloud YTM tracks to your matching local lossless files on the fly.
- **Offline Cache, Smart Playlists & Playlist Tools**: Pinned offline downloads, predictive next-track pre-caching with LRU disk quota, SQLite **Smart Playlists**, **Deduplication**, and **M3U / CSV** export.
- **Immersive Now Playing, Synced Lyrics, Music Videos & SponsorBlock**: 3-tier synced karaoke lyrics (Custom SQLite LRC → LRCLIB → YTM) with Japanese Romaji & Korean Hangul romanization, clock-synced Music Video mode (`360p–1080p` via optional `ffmpeg`), SponsorBlock auto-skip, chapters, and Return YouTube Dislike ratings.
- **Command Palette, Discord RPC, Scrobbling, Local Recap & Jam Rooms**: Floating `Ctrl+K` Command Palette (paste any YouTube / `glasstube://` URL), Windows SMTC / Linux MPRIS2 / macOS Now Playing, Discord Rich Presence, **Last.fm** (two-way Love sync) / **ListenBrainz** / **Maloja** scrobbling with offline SQLite retry queue, private **Local Recap** analytics, built-in **Listen Together Jam Rooms**, AccessKit labels, and **7 UI languages**.

---

## Installation & Building

### Prebuilt Binaries
Download the latest release for **Windows** (`.zip`), **Linux** (`.tar.gz` / `.deb`), or **macOS** (Apple Silicon & Intel `.dmg`) from [**GitHub Releases**](https://github.com/albatrossSKY/glasstube/releases).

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
cargo build --release -p gt-app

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
| `Right-Click` | Open Liquid Glass Context Menu on any track, cover card, or queue item |
| `Space` | Play / Pause |
| `N` / `P` | Next / Previous Track |
| `←` / `→` | Seek −5s / +5s |
| `[` / `]` | Set A–B Loop Start / End marker (press again to clear) |
| `M` / `S` / `R` | Mute / Toggle Shuffle / Cycle Repeat |
| `Q` | Toggle Up Next Queue Drawer (with Drag-and-Drop & Auto-DJ Sort) |
| `V` | Open Generative Visualizer Studio |
| `F11` | Toggle True Full-Screen Visualizer Cinema Mode (`Esc` to exit) |
| `L` or `F` | Toggle Immersive Now Playing, Lyrics & Visualizers (`Esc` to close) |
| `Ctrl+Alt+Space/←/→` | Global Media Hotkeys (Windows) |

---

## Architecture (19 Pure-Rust Crates)

| Crate | Purpose |
|---|---|
| `gt-core` | Shared domain models, events, DSP/local/ecosystem/theme types, 7-language `i18n` |
| `gt-config` | OS-native `ProjectDirs` paths & atomic TOML configuration |
| `gt-db` | Async SQLite (`sqlx`) migrations (`0001..0006`), device AutoEq profiles, resume memory, release radar, Recap & scrobble queue |
| `gt-auth` | `SAPISIDHASH` signer, cookie parser/rotator, chunked OS Keyring store, ephemeral incognito WebView sign-in |
| `gt-innertube` | `WEB_REMIX` InnerTube API client, Spotify/Apple Music/CSV Playlist Importer, Artist Release Radar & mutations |
| `gt-artwork` | Async CDN-upgrading artwork fetcher/resizer with SHA-256 disk cache & vibrant palette extractor |
| `gt-resolver` | Expiry-aware multi-client stream resolver (`IOS_PRODUCER` → `IOS` → `ANDROID_VR` → `WEB_REMIX` + `yt-dlp` fallback) |
| `gt-dsp` | Biquad EQ, AutoEq/APO import/export, WSOLA Time-Stretch & Pitch Shifter, Podcast Skip Silence, Freeverb, Vocal Remover, BPM/Camelot Key analyzer & Auto-DJ harmonic sorter |
| `gt-output` | `cpal` audio device enumeration, wait-free `rtrb` ring buffer & Bit-Perfect rate locking |
| `gt-audio` | Chunked HTTP range streamer, Symphonia decoder, cubic resampler, gapless engine, A–B loop & 64-band FFT/beat/BPM analyzer |
| `gt-lyrics` | Synced/Enhanced LRC parser, Japanese/Korean romanizer, LRCLIB/YTM waterfall, SponsorBlock & chapters |
| `gt-video` | Video stream variant selector & A/V clock-synced `ffmpeg` frame pipeline |
| `gt-local` | `lofty` Hi-Res scanner, Smart Hybrid FLAC matcher, LRU offline cache & M3U/CSV/dedup tools |
| `gt-platform` | Frameless Windows glass chrome & mouse back/forward hook, cross-platform System Tray (`tray-icon` + `ksni`), `souvlaki` OS media controls, deep links & single-instance IPC |
| `gt-integrations` | Local WebSocket `ControlBus`, Phone LAN Web Remote + QR code generator, OBS Streamer Overlay server, Discord RPC IPC, Last.fm/ListenBrainz/Maloja scrobbler, Jam Rooms & GitHub updater |
| `gt-visualizer` | `wgpu` WGSL ping-pong feedback Generative Graphic Visualizer engine (10 presets + GPU thumbnail generator + multi-threaded CPU fallback) |
| `gt-ui` | `rust-glass` GPU Liquid Glass UI, Glass Studio themes, Visualizer Studio, Context Menus, Drag-and-Drop Queue, Playlist Importer, Sound Lab, Immersive Overlay, Recap & Settings |
| `gt-app` | Binary entrypoint (`glasstube`), `--mini-player` & `--desktop-lyrics` companion windows, Tokio runtime, playback controller & OS/social bridge |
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

Dual-licensed under **MIT** ([`LICENSE-MIT`](LICENSE-MIT)) or **Apache-2.0**, at your option.

> **Disclaimer:** GlassTube is an independent, unofficial open-source desktop client and is not affiliated with, endorsed by, or sponsored by Google LLC or YouTube.
