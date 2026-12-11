<div align="center">
  <img src="assets/icon.svg" width="84" height="84" alt="KeyFrameXL icon">
  <h1>KeyFrameXL</h1>
  <p>Native pattern-based music sequencer and audio workstation for Linux and Windows, written in Rust</p>

<!-- readme-gen:start:badges -->
<p>
  <a href="https://github.com/mallardask-ops/keyframexl/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/mallardask-ops/keyframexl/ci.yml?style=flat-square&logo=githubactions&logoColor=white" alt="CI"></a>
  <img src="https://img.shields.io/github/license/mallardask-ops/keyframexl?style=flat-square" alt="License: MIT">
  <img src="https://img.shields.io/badge/version-0.2.2--dev-informational?style=flat-square" alt="Version 0.2.2-dev">
  <img src="https://img.shields.io/badge/platform-Linux%20%C2%B7%20Windows-lightgrey?style=flat-square" alt="Platform: Linux and Windows">
</p>
<!-- readme-gen:end:badges -->
</div>

> [!IMPORTANT]
> **This application is vibecoded.**
> KeyFrameXL is an experimental native DAW and pattern sequencer for Linux and Windows built through AI-assisted vibecoding. Expect rough edges, rapid iteration, and unconventional internals — use it for experimenting, making beats, and exploring ideas, not as a battle-tested studio replacement.

KeyFrameXL is built with `eframe`/`egui` + `egui_dock`, inspired by classic pattern-centric DAW workflows and tactile hardware sequencers.

![Playlist and channel rack: the 32-bar demo song in Song mode, with section markers and automation](docs/screenshots/workspace.png)

| | |
| --- | --- |
| ![Mixer: eleven inserts with effects, sends and a sidechain](docs/screenshots/mixer.png) | ![Piano roll of the vocal channel: notes with lyrics](docs/screenshots/roll.png) |
| ![KeyFrame Tide synth on the Wide Pad preset](docs/screenshots/tide.png) | ![Forge game-sound designer on the Charge recipe](docs/screenshots/forge.png) |
| ![Sampler with two looping zones](docs/screenshots/sampler.png) | ![Welcome screen, Genres tab](docs/screenshots/genres.png) |

All screenshots show the built-in demo song (`keyframexl write-demo demo.kfxl`; `keyframexl render-demo-song demo.wav` renders it, and a `.ogg` output name renders the same song as Ogg Vorbis) and are captured with `scripts/ux/shots.sh` (`--2x` for 2× captures into `docs/screenshots/2x/`). Release archives also bundle the rendered song as `keyframexl-demo.ogg`, published standalone next to the app archives.

## Features

### Sequencing & Arrangement
- **Channel Rack (`F6`)** — step sequencer with beat groups, per-step velocity (Shift+click), mute/solo, step operations, and inline note previews.
- **Piano Roll (`F7`)** — chromatic MIDI note editor with Draw (`P`), Paint (`B`), Delete (`D`), Mute (`T`), Slice (`C`), Select (`E`), Zoom (`Z`), and Slide (`S`) tools, snapping (`1/16`, `1/4`, `Bar`, or free with `Alt`), scale highlighting, scroll-safe marquee selection, velocity/property lanes, note tools, and a built-in **Riff Machine**.
- **Playlist (`F5`)** — multi-track arrangement for pattern, audio, and automation clips, **Tempo automation lane**, right-drag marquee selection (quick right-click deletes), multi-clip move/duplicate, and song markers.
- **Transport Deck & Live Monitor** — pattern selector with mouse-wheel switching and double-click rename, master VU meter, and live **Oscilloscope / Spectrum Analyzer** (`VIEW → Deck monitor`).
- **Dockable Workspaces** — every editor is a tab that can be docked side-by-side, stacked, or floated into its own window. Combined tab groups and floating windows can be dragged and docked together via their grip handle (`⋮⋮`) or empty tab bar. Three workspace presets (`Arrange`, `Compose`, `Edit` via `Alt+1..3`), floating window relative positions across UI scaling, and main window size persist automatically.
- **Welcome Screen & Localization** — startup hub with recent projects, 6 starter templates, 7 genre starters (lo-fi, trap, house, synthwave, chiptune, drum & bass, ambient), and searchable KeyFrame Tide / Forge preset launchers. A 32-bar demo song opens from `Help → Demo song`. Complete **English & Ukrainian** UI and offline user manual (`Settings → General → Language`).

### Built-in Instruments
- **Multi-zone Sampler** — DirectWave-inspired sampler with **native `.dwp` reader** (no external converter required), key/velocity zone mapping, round-robin / random trigger groups, DAHDSR envelopes, forward/sustain/ping-pong loops, dual filters, dual LFOs, program LFOs & sends, per-voice FX (Bitcrusher, Ring Mod, Quantizer, Decimator, Phaser), and a 16-slot modulation matrix.
- **KeyFrame Tide** — built-in polyphonic synthesizer with 105 factory presets in ten categories (bass, lead, pad, keys, pluck, bell, arp, FX, drum-synth, chiptune).
- **Built-in drum kits** — KFX Core (808/909-style) and KFX Chip, synthesised by Forge (no sample files); new projects start on Core, `Add channel → Drum kit` adds a whole kit.
- **Forge (Game SFX Designer)** — procedural sound designer with 51 recipes in ten categories (UI, footsteps, weapons, magic, pickups, doors, ambience…), each made at its category's level so an exported set stays balanced; up to 6 layers (oscillators, noise, samples, Tide synth), drawn pitch/volume/filter curves, 4 character knobs (*Size, Energy, Dirt, Space*), style presets (*Retro, Cartoon, Heavy, Sci-fi*), **Mutate** variations, and batch stereo/mono WAV/OGG export. See [docs/forge.md](docs/forge.md).
- **Vocal (UTAU Singing Channels)** — singing synthesis powered by the WORLD vocoder (`rsworld-sys`) using UTAU voicebanks (including one-click official Kasane Teto download) with per-note lyrics directly in the piano roll. See [docs/vocal.md](docs/vocal.md).

### Mixer & 32 Built-in Effects
The Mixer (`F9`) ships with **32 native DSP effects** with custom visual faces and A/B presets:
- **EQ & Filters:** Parametric EQ 2, 3-band EQ, Tilt EQ, Filter
- **Dynamics:** Compressor, Multiband Compressor, Limiter, Squeeze, Soft Clipper, Noise Gate, Transient Shaper
- **Delay & Reverb:** Reverb, Room Reverb, Convolution Reverb, Bloom, Delay, Stereo Delay
- **Distortion & Color:** Drive, Wavefolder, Bitcrusher
- **Modulation & Time:** Chorus, Hyper Chorus, Phaser, Tremolo, Auto Pan, Ring Modulator, Time
- **Stereo & Vocal:** Stereo, Stereo Shaper, Mid / Side, Balance, Vocoder

### Plugin Hosting & FL Studio Interop
- **CLAP 1.2, VST3 & VST2 Hosting** — native Linux and Windows CLAP 1.2, VST3 & VST2 support, out-of-process crash-isolated plugin bridge (`src/bridge/`, Unix shared memory on Linux / Named Pipes + Job Object on Windows), embedded editor windows (X11/XWayland on Linux, native child `HWND` on Windows), and Wine/yabridge support for Windows plugins on Linux.
- **FL Studio Interop** — imports `.flp` projects (`src/flp.rs`, `src/flp_fx.rs`) with native sample/pack lookup on Windows and Wine lookup on Linux, plus optional FL Link / channel freezing workflows on Linux.

### Audio, MIDI, Export & Updates
- **Shared Real-Time Engine** — real-time playback via `cpal` 0.18 (native PipeWire node with ALSA fallback on Linux; **WASAPI** and **ASIO** on Windows; automatic hot-reconnect, and a lock-free `rtrb` live parameter queue) and offline rendering share one voice engine (`src/engine.rs`).
- **MIDI & Recording** — live MIDI input (`midir`), MIDI Clock Master/Slave & MIDI Out, MIDI file import/export (with mix volume/pan, automation, slides, and markers), and in-app audio recording.
- **Cross-OS Projects, Bundles & Export** — saves self-contained `.kfxl` projects (matching plugins across Linux and Windows by CLAP ID, bundle stem, or name) and shareable `.zip` **Project Bundles** (*Collect all & save*), exports to **WAV** (16/24-bit, 32-bit float), **FLAC** (16/24-bit), and **MP3** (128/192/320 kbps, statically linked LAME — no external encoder needed), plus WAV/OGG batch export in Forge.
- **Self-Updater** — non-blocking GitHub Releases check (`HELP → Check for updates…`) that downloads the OS-appropriate archive (`.tar.gz` on Linux, `.zip` on Windows), SHA-256-verifies and installs the new build in place, then restarts. Follows **Nightly builds** (a prerelease for every push to `main`) or stable releases only (*Settings → General*). Builds run from a cargo `target/` directory are updated from source instead.

## Quick Start

### Platform Support

- **Linux (`x86_64`)** — first-class native support (PipeWire / ALSA, X11 / XWayland / Wayland, CLAP / VST3 / VST2, optional Wine/yabridge & FL Link).
- **Windows (`x86_64`)** — first-class native support (WASAPI & ASIO, CLAP / VST3 / VST2 with embedded Win32 `HWND` editors and out-of-process bridge, user-scope installer & portable `.zip`).
- **macOS** — not yet supported.

### Install a release

- **Windows:** Download `keyframexl-windows-x86_64-setup.exe` from [Releases](https://github.com/mallardask-ops/keyframexl/releases) to install into `%LOCALAPPDATA%\Programs\KeyFrameXL` (no administrator rights needed, registers `.kfxl` files and a Start Menu shortcut), or unpack the portable `keyframexl-windows-x86_64.zip` anywhere and run `keyframexl.exe`.
- **Linux:** Download `keyframexl-linux-x86_64.tar.gz` from [Releases](https://github.com/mallardask-ops/keyframexl/releases), unpack it and run `./install.sh`: the binary goes to `~/.local/bin`, the launcher and icons to `~/.local/share` (set `PREFIX` for another place).

After installing a release, the app updates itself in place.

### System Requirements

- **OS:** 64-bit **Linux** (`x86_64`) or 64-bit **Windows 10/11** (`x86_64`)
- **Graphics:** OpenGL-capable GPU & drivers (for `eframe` / `glow`)
- **Audio:**
  - Linux: **PipeWire** (native node) or **ALSA**
  - Windows: **WASAPI** (built-in) or **ASIO** (for low-latency audio interfaces)
- **Display (Linux):** X11, or Wayland with **XWayland** (runs on X11/XWayland by default so embedded VST/CLAP plugin GUIs work; pure Wayland is supported via `KFXL_X11=0` without X11 plugin embedding)
- **Display Resolution:** `1180×680` minimum (`1366×768` or higher recommended)
- **Building from source:**
  - **Rust** toolchain (Edition 2024 / recent stable `rustc` + `cargo`)
  - **Windows:** Visual Studio Build Tools (MSVC) and LLVM/Clang (for `cpal`/`asio-sys` bindgen)
  - **Linux:** C/C++ compiler (`gcc` or `clang`), `pkg-config`, and ALSA / PipeWire / X11 / XCB / Fontconfig dev libraries:
    - Debian / Ubuntu: `sudo apt install build-essential pkg-config libasound2-dev libpipewire-0.3-dev libclang-dev libxcb1-dev libx11-dev fontconfig`
    - Arch Linux: `sudo pacman -S base-devel pkgconf alsa-lib pipewire clang libxcb libx11 fontconfig`
    - Fedora: `sudo dnf install gcc gcc-c++ pkgconf-pkg-config alsa-lib-devel pipewire-devel clang-devel libxcb-devel libX11-devel fontconfig`
  - **File dialogs (Linux):** XDG desktop portal (`xdg-desktop-portal`) or GTK3/zenity/kdialog for `rfd` open/save dialogs

### Build & Run

```sh
# Run with the demo beat & bass slide
cargo run -- --demo

# Run an optimized release build (recommended for live playback & DSP)
cargo run --release

# Open an existing KeyFrameXL or FL Studio project directly
cargo run --release -- path/to/project.kfxl
cargo run --release -- path/to/project.flp
```

### Useful CLI Commands

```sh
# Render the built-in demo directly to WAV
cargo run -- render-demo demo.wav

# Play the built-in demo via PipeWire (pw-cat)
cargo run -- play-demo

# Scan CLAP / VST3 / VST2 folders and print plugin status
cargo run -- plugin-scan
```

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `Space` | Play / Stop (with rewind) |
| `Ctrl+Space` | Pause in place |
| `L` | Switch Pattern / Song mode |
| `F5` / `F6` / `F7` / `F9` | Open or focus Playlist / Channel Rack / Piano Roll / Mixer |
| `Alt+F8` | Show / hide Browser |
| `Alt+1` / `Alt+2` / `Alt+3` | Switch Workspace (`Arrange` / `Compose` / `Edit`) |
| `Ctrl+Z` / `Ctrl+Y` | Undo / Redo |
| `Ctrl+Shift+N` / `Ctrl+O` / `Ctrl+S` | New / Open / Save project |
| `Ctrl+Shift+S` | Save As |
| `Ctrl+Shift+Ins` / `F4` | New pattern / Next empty pattern |
| `F2` / Double-click Pattern | Rename current pattern (scroll wheel switches patterns) |
| `P` / `S` / `E` (Piano Roll & Playlist) | Draw / Slide / Select tool (`RMB drag` selects in Playlist) |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | Scale UI larger / smaller / reset |

## Optional Integrations

- **DirectWave `.dwp` presets:** parsed natively in Rust (`src/dwp.rs`) with embedded samples and zone/DSP parameters. [ConvertWithMoss](https://www.mossgrabers.de/Software/ConvertWithMoss/ConvertWithMoss.html) (20.2+) is supported as an optional fallback via `PATH` or `KEYFRAMEXL_CONVERTER`.
- **Windows plugins on Linux:** configure Wine / yabridge paths in **Options → Settings → Plugins**. Native X11 window embedding is enabled automatically (via XWayland on Wayland sessions; override with `KFXL_X11=0`). On Windows, plugins load natively with embedded Win32 editors.
- **UTAU voicebanks:** install `.zip` voicebanks or use the built-in one-click installer inside a Vocal channel.

## Project Structure

<!-- readme-gen:start:tree -->
```text
assets/          App icon, brand lockup SVG, Windows Inno Setup script, bundled IBM Plex fonts
docs/            User manual (EN/UK), feature guides (Forge, Vocal, UI rules, roadmap, DWP validation)
scripts/         Fixture generators and live/UX helper scripts
src/
  bridge/        Out-of-process CLAP / VST3 / VST2 plugin host & cross-OS IPC (Linux shm/futex, Windows pipes/events)
  engine/        Shared real-time & offline audio engine (lock-free rtrb param queue)
  flp/           FL Studio .flp project importer
  forge/         Procedural game SFX synthesizer & batch exporter
  fx/            32 built-in native audio effects + presets
  i18n/          English & Ukrainian UI localization
  platform/      OS integration (Linux / Windows desktop, theme, locale, fonts, logging)
  plugins/       VST3 / CLAP / VST2 scanning, hosting, and embedded X11 / Win32 editors
  ui/            egui/eframe shell, dockable editors, welcome screen, custom widgets
  vocal/         UTAU voicebank parser, lyric mapper, WORLD vocoder renderer
  dwp.rs         Native DirectWave .dwp preset & sample parser
  sampler.rs     Multi-zone sampler engine (DirectWave DSP, round-robin, per-voice FX)
  synth.rs       KeyFrame Tide synthesizer
  updater.rs     GitHub Releases update checker and in-place self-installer (.tar.gz / .zip)
  clap.rs        Native CLAP 1.2 C ABI loader & host callbacks
tests/           Integration tests and audio fixtures
vendor/          Patched or vendored dependencies (egui_dock, vst3-host, winit, Signalsmith Stretch)
```
<!-- readme-gen:end:tree -->

## Documentation

- [User manual](docs/manual/README.md) (also *Help → Manual* in the program)
- [Forge — Game SFX Designer](docs/forge.md)
- [Vocal — UTAU Singing Channels](docs/vocal.md)
- [UI Rules & Component Reference](docs/ui-rules.md)
- [Roadmap](docs/roadmap.md)
- [DirectWave (DWP) Validation](docs/dwp-validation.md)

## License & Attribution

MIT — see `Cargo.toml`.

ASIO is a trademark and software of Steinberg Media Technologies GmbH.
