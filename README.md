<div align="center">

# GlassTube

**A 100% pure-Rust, cross-platform native desktop client for YouTube Music with an optical Liquid Glass GPU interface.**

[![CI](https://github.com/albatrossSKY/glasstube/actions/workflows/ci.yml/badge.svg)](https://github.com/albatrossSKY/glasstube/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/albatrossSKY/glasstube?display_name=tag&color=e53935)](https://github.com/albatrossSKY/glasstube/releases)
[![Rust](https://img.shields.io/badge/Rust-100%25%20Pure%20Rust-orange?logo=rust)](https://www.rust-lang.org/)
[![Platforms](https://img.shields.io/badge/Platforms-Windows%20%7C%20Linux%20%7C%20macOS-blue)](https://github.com/albatrossSKY/glasstube/releases)
[![License](https://img.shields.io/badge/License-MIT%20%2F%20Apache--2.0-green)](LICENSE-MIT)

*Zero Electron. Zero Node.js. Zero Chromium runtime bloat. Built on `wgpu`, `rust-glass`, `symphonia`, `cpal`, and `tokio`.*

<br/>

<img src="docs/screenshots/01-home.png" alt="GlassTube Home Feed, Frosted Track Grid & Up Next Queue" width="100%"/>

</div>

---

## Screenshots

<table>
  <tr>
    <td width="50%">
      <strong>Home Feed, Frosted Track Grid &amp; Up Next Queue</strong><br/>
      <sub>Multi-column frosted Liquid Glass song tiles, one-click shelf <em>Play All</em>, clickable Artist &amp; Album links, live radio tuning chips, seamless glass title bar, and extended seek &amp; volume controls.</sub>
      <br/><br/>
      <img src="docs/screenshots/01-home.png" alt="Home Feed and Up Next Queue Drawer"/>
    </td>
    <td width="50%">
      <strong>Immersive Now Playing, Visualizers &amp; Synced Lyrics</strong><br/>
      <sub>Dynamically scaling high-res artwork (up to 1200px), Song ↔ Music Video toggle, mirrored GPU Spectrum / Oscilloscope / Ambient visualizers, and smooth synced lyrics with Romaji/Korean romanization &amp; inline LRC editor.</sub>
      <br/><br/>
      <img src="docs/screenshots/02-now-playing.png" alt="Immersive Now Playing with Spectrum Visualizer and Synced Lyrics"/>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <strong>Album &amp; Playlist Detail Views</strong><br/>
      <sub>Dynamic Liquid Glass backdrop tinted live from album cover art, instant track filtering &amp; sorting, offline pinning, playlist deduplication, and M3U/CSV export.</sub>
      <br/><br/>
      <img src="docs/screenshots/03-album-detail.png" alt="Album Detail View"/>
    </td>
    <td width="50%">
      <strong>Explore — New Releases, Charts &amp; Moods</strong><br/>
      <sub>Borderless cover cards, compact Moods &amp; Genres glass tiles, and official YouTube Music prioritization over YouTube music videos.</sub>
      <br/><br/>
      <img src="docs/screenshots/04-explore.png" alt="Explore Page"/>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <strong>Studio Sound Lab &amp; AutoEq Headphone Correction</strong><br/>
      <sub>Real-time logarithmic EQ frequency response curve, 10-Band Graphic &amp; 24-Band Parametric EQ, searchable AutoEq database, Equalizer APO import/export, Bit-Perfect output, Slowed + Reverb, Nightcore, and Vocal Remover.</sub>
      <br/><br/>
      <img src="docs/screenshots/05-sound-lab.png" alt="Studio Sound Lab Equalizer and Effects"/>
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

### Optical Liquid Glass Desktop Interface
- **GPU-Accelerated Liquid Glass (`rust-glass` + `wgpu`)**: Real-time multi-pass optical blur and refraction dynamically tinted from the active album art palette, with Adaptive GPU Quality modes (`Auto`, `Full Liquid Glass`, `Balanced`, `Eco`), Light & Dark themes, 5 accent presets, and `Comfortable` / `Compact` track list density.
- **Seamless Frameless Glass Chrome & Native Navigation**: Custom Liquid Glass title bar on Windows 11/10 (preserving native rounded corners, drop shadows, Aero Snap, and edge resizing), native **mouse Back/Forward side-button** history navigation, plus `Alt+←` / `Alt+→` shortcuts.
- **Space-Efficient Discovery Layouts**: Auto-paginated Home feed (loads 4 batches by default), responsive 1–3 column frosted glass track grids with hover Play badges, one-click shelf **Play All**, clickable Artist & Album links, and full-text hover tooltips everywhere.
- **Native Google Sign-In & Multi-Account Support**: Ephemeral private-mode native WebView sign-in (`--auth-webview`, releases 100% of WebView memory on close) + DevTools cookie paste fallback, automatic rotating cookie persistence, OS Keyring credential encryption (Windows Credential Manager, macOS Keychain, Linux Secret Service), Brand Account switcher, and Guest Preview mode.

### Native Rust Audio Engine, Bit-Perfect Output & Studio Sound Lab
- **Pure-Rust Streaming & Playback (`symphonia` + `cpal` + `rtrb`)**: Direct range-chunked streaming with instant live-timestamp scrubbing, gapless next-track preloading, 4-point Hermite cubic resampling, and loudness normalization (`loudnessDb`).
- **Bit-Perfect Exclusive Mode**: Per-track native sample-rate locking with unity-gain (`1.0`) DSP bypass and an interactive Signal Path & Output Device switcher popover right in the player bar.
- **Studio Sound Lab**:
  - Real-time logarithmic **EQ Frequency Response Graph** (`20 Hz → 20 kHz`)
  - **10-Band Graphic EQ** (22 studio presets), **24-Band Parametric EQ**, searchable **AutoEq Headphone/IEM profiles**, and **Equalizer APO / Peace** import & export
  - Live **Slowed + Reverb**, **Sped Up / Nightcore**, **Sub-Bass Boost**, **Headphone Crossfeed**, and bass-preserving **Mid/Side Vocal Remover (Karaoke)**
  - **BPM & Camelot Wheel Key Analyzer** + **AutoMix** (Smooth Crossfade & DJ Bass Swap)
  - **Per-Track Overrides** (trim start/end, per-song gain dB) saved in SQLite

### Immersive Now Playing, Synced Lyrics, Music Videos & SponsorBlock
- **Synced Word-by-Word Karaoke Lyrics**: 3-tier waterfall (local custom SQLite LRC → LRCLIB → YouTube Music official lyrics), measured smooth auto-scroll that yields immediately on manual wheel scroll, inline Custom LRC editor, and pure-Rust **Japanese Romaji** & **Korean Hangul Romanization**.
- **Song ↔ Music Video Mode & GPU Visualizers**: Clock-synced video playback (`360p–1080p` via optional `ffmpeg` on `PATH`, graceful audio fallback if absent) alongside 3 smooth GPU audio visualizers (**Spectrum Bars** with peak-hold LEDs & reflections, **Oscilloscope**, and **Ambient Pulse**).
- **SponsorBlock, Chapters & Engagement**: Automatic intro/outro/non-music segment skipping with scrub-bar markers, DJ mix/podcast chapter jumps, Return YouTube Dislike ratings, and on-demand comments.

### Local Hi-Res Library, Hybrid FLAC Matching & Offline Cache
- **Local Hi-Res Scanner (`lofty`)**: Indexes FLAC, ALAC, WAV, AIFF, MP3, M4A, and OGG folders with exact bit depth & sample rate (`24b/192kHz`), plus drag-and-drop audio file playback.
- **Smart Hybrid Hi-Res Matching**: Automatically upgrades cloud YouTube Music tracks to your matching local lossless FLAC/ALAC file on the fly.
- **Offline Cache & Playlist Power Tools**: Pinned offline downloads, predictive next-track pre-caching with LRU disk quota management, dynamic SQLite **Smart Playlists**, playlist **Deduplication**, and **M3U / CSV** export.

### Native OS Integration, Command Palette & Social Ecosystem
- **Floating Command Palette (`Ctrl+K` / `Cmd+K`)**: Fuzzy-search navigation, EQ presets, output devices, local Hi-Res tracks, queue items, or **paste any YouTube / YouTube Music / `glasstube://` URL** for instant playback.
- **OS Media Controls & Ergonomics**: Windows SMTC + Global Hotkeys (`Ctrl+Alt+Space/←/→`), Linux MPRIS2 (`zbus`), macOS `MPNowPlayingInfoCenter`, single-instance lock with IPC deep-link forwarding, and `glasstube://` URL scheme registration.
- **Discord Rich Presence & Scrobbling**: Non-blocking pure-Rust Discord IPC ("Listening to..." + live artwork + timestamps) plus **Last.fm** (with two-way Love/Like sync), **ListenBrainz**, and **Maloja** scrobbling backed by a SQLite offline retry queue.
- **Always-On Local Recap & Listen Together (Jam Rooms)**: 100% private local SQLite listening stats + built-in WebSocket Jam Room host/client for synchronized group playback.
- **Accessibility & Localization**: AccessKit screen-reader labels, full keyboard navigation, and **7 UI languages** (`English`, `Español`, `Français`, `Deutsch`, `日本語`, `한국어`, `Português (BR)`).

---

## Installation & Building

### Prebuilt Binaries
Download the latest release for **Windows** (`.zip`), **Linux** (`.tar.gz` / `.deb`), or **macOS** (Apple Silicon & Intel `.dmg`) from [**GitHub Releases**](https://github.com/albatrossSKY/glasstube/releases).

### Build from Source

#### Prerequisites
- **Rust 1.90+** (`rustup update stable`)
- **Linux only:**
  ```bash
  sudo apt-get install -y \
    libasound2-dev libxkbcommon-dev libxkbcommon-x11-0 \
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
| `Alt+1` … `Alt+7` | Jump directly to Home / Explore / Search / Library / Sound Lab / Recap / Settings |
| `Space` | Play / Pause |
| `N` / `P` | Next / Previous Track |
| `←` / `→` | Seek −5s / +5s |
| `M` / `S` / `R` | Mute / Toggle Shuffle / Cycle Repeat |
| `Q` | Toggle Up Next Queue Drawer |
| `L` or `F` | Toggle Immersive Now Playing, Lyrics & Visualizers (`Esc` to close) |
| `Ctrl+Alt+Space/←/→` | Global Media Hotkeys (Windows) |

---

## Architecture (18 Pure-Rust Crates)

| Crate | Purpose |
|---|---|
| `gt-core` | Shared domain models, events, DSP/local/ecosystem types, 7-language `i18n` |
| `gt-config` | OS-native `ProjectDirs` paths & atomic TOML configuration |
| `gt-db` | Async SQLite (`sqlx`) migrations (`0001..0004`), overrides, Smart Playlists, Recap & scrobble queue |
| `gt-auth` | `SAPISIDHASH` signer, cookie parser/rotator, chunked OS Keyring store, ephemeral incognito WebView sign-in |
| `gt-innertube` | `WEB_REMIX` InnerTube API client (Home, Explore, Search, Library, Detail, `/next`, official music priority, mutations) |
| `gt-artwork` | Async CDN-upgrading artwork fetcher/resizer with SHA-256 disk cache & vibrant palette extractor |
| `gt-resolver` | Expiry-aware multi-client stream resolver (`IOS_PRODUCER` → `IOS` → `ANDROID_VR` → `WEB_REMIX` + `yt-dlp` fallback) |
| `gt-dsp` | Biquad EQ, AutoEq/APO import/export, Freeverb, vocal remover, BPM/Key analyzer & AutoMix |
| `gt-output` | `cpal` audio device enumeration, wait-free `rtrb` ring buffer & Bit-Perfect rate locking |
| `gt-audio` | Chunked HTTP range streamer, Symphonia decoder, cubic resampler, gapless engine & FFT analyzer |
| `gt-lyrics` | Synced/Enhanced LRC parser, Japanese/Korean romanizer, LRCLIB/YTM waterfall, SponsorBlock & chapters |
| `gt-video` | Video stream variant selector & A/V clock-synced `ffmpeg` frame pipeline |
| `gt-local` | `lofty` Hi-Res scanner, Smart Hybrid FLAC matcher, LRU offline cache & M3U/CSV/dedup tools |
| `gt-platform` | Frameless Windows glass chrome & mouse back/forward hook, `souvlaki` OS media controls, deep links & single-instance IPC |
| `gt-integrations` | Dedicated-thread Discord RPC IPC, Last.fm/ListenBrainz/Maloja scrobbler, WebSocket Jam Rooms & GitHub updater |
| `gt-ui` | `rust-glass` GPU Liquid Glass UI, frosted track grids, Command Palette, Sound Lab, Immersive Overlay & Recap |
| `gt-app` | Binary entrypoint (`glasstube`), Tokio runtime, playback controller & OS/social bridge |
| `gt-tests` | Cross-crate integration, DSP soak, zero-flicker layout regression & headless GPU screenshot suite |

---

## Development & Verification

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

To regenerate the 6 documentation screenshots locally using `rust-glass`'s headless `wgpu` renderer:
```bash
cargo test -p gt-tests --test capture_screenshots -- --ignored --nocapture
```

## License

Dual-licensed under **MIT** ([`LICENSE-MIT`](LICENSE-MIT)) or **Apache-2.0**, at your option.

> **Disclaimer:** GlassTube is an independent, unofficial open-source desktop client and is not affiliated with, endorsed by, or sponsored by Google LLC or YouTube.
