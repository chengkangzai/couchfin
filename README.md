<div align="center">

# Couchfin

**A fast Jellyfin client for the TV that you drive with a remote, built for the Raspberry Pi.**

[![CI](https://github.com/chengkangzai/couchfin/actions/workflows/ci.yml/badge.svg)](https://github.com/chengkangzai/couchfin/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![Made with Slint](https://img.shields.io/badge/UI-Slint-2379F4.svg)](https://slint.dev)

![Couchfin home screen](docs/img/home.png)

<sub>Screenshot: the public [Jellyfin demo server](https://demo.jellyfin.org/stable).</sub>

</div>

On a small ARM board like the Raspberry Pi, many Jellyfin TV clients struggle: web-based
ones scroll at a few frames per second, and others decode video in software. Couchfin is a
native app built around what the Pi is good at:

- **The UI is Rust + [Slint](https://slint.dev)**, drawn on the GPU. It stays at 60 fps on a
  Raspberry Pi 4 and only loads the posters that are on screen.
- **Video plays in [mpv](https://mpv.io)** with hardware decoding. Files are played as they
  are (direct play), so the server never transcodes.
- **Everything works with a remote's arrow keys, OK and Back.** There is no mouse pointer and
  no on-screen keyboard to fight with.

Measured on a Raspberry Pi 4 (8 GB), 1080p, Debian 13:

| | Couchfin | Other clients we tried on the same Pi |
|---|---|---|
| Menu scrolling | 57–60 fps | 12–60 fps |
| 1080p H.264 playback | 0 dropped frames, ~8 % CPU (hardware decode) | smooth only with software decode, 145–160 % CPU |
| 1080p HEVC 10-bit¹ | 0–1 dropped frames, ~2 % CPU (hardware decode) | not measured |

<sub>¹ Measured with Couchfin's mpv settings, run directly in mpv.</sub>

## Features

- Home screen: Continue Watching, Next Up, your libraries, and the latest items in each library
- Library grid, and a series page with seasons and episodes
- Resume or start over, and continue to the next episode when one ends
- Watch progress is reported to Jellyfin, so it stays in sync with your other devices
- **Subtitles you can switch while the video plays** (press Up). External subtitle files get
  readable names (`中文`, `English · SDH`, `Study · 日本語`) instead of file names
- Picks subtitle and audio tracks from your Jellyfin language settings or your own ordered list
- Finds Jellyfin servers on your network by itself; sign in with Quick Connect (no typing)
- Chooses the best mpv video path for each codec on the Raspberry Pi (see
  [docs/raspberry-pi.md](docs/raspberry-pi.md))

Couchfin is young (v0.1). It has no search and no settings screen yet; see the
[roadmap](#roadmap).

## Remote controls

| Key | Browsing | During playback |
|---|---|---|
| Arrows | Move | ← back 10 s, → forward 30 s, ↑ next subtitle, ↓ next audio track |
| OK / Enter | Open or play | Pause / resume |
| Back / Esc / Backspace | Go back | Stop and go back |
| Home | Go to the home screen | |
| Menu / Info | | Show the title and position |

HDMI-CEC TV remotes, "air mouse" remotes and keyboards all work. Some remotes send an
Android-style **Back** key that desktop toolkits ignore; the Raspberry Pi guide shows how to
map it to Esc.

## Install

Couchfin runs on Linux (Wayland or X11) and macOS. You need:

- **mpv**, for playback
- **Rust 1.88 or newer** ([rustup.rs](https://rustup.rs)), to build it
- **fontconfig** headers on Linux

```sh
# Debian / Ubuntu / Raspberry Pi OS
sudo apt install mpv libfontconfig-dev libxkbcommon-dev build-essential pkg-config

git clone https://github.com/chengkangzai/couchfin
cd couchfin
cargo build --release
./target/release/couchfin --fullscreen
```

Ready-made `aarch64` and `x86_64`
Linux binaries are attached to each [release](https://github.com/chengkangzai/couchfin/releases).

### First run

1. Start `couchfin`. It looks for a Jellyfin server on your network. If it can't find one,
   run it once with `--server http://your-server:8096` (Couchfin remembers it).
2. A Quick Connect code appears on the TV. On your phone or computer, open Jellyfin →
   your profile → **Quick Connect** and enter the code.

If Quick Connect is turned off on your server, sign in from a terminal instead:

```sh
couchfin --server http://your-server:8096 --user alice   # asks for the password
```

Run `couchfin --help` for all options.

## Configuration

Settings are stored in `~/.config/couchfin/config.json`. Couchfin writes the server and
sign-in itself; you only edit the file to change track preferences:

```jsonc
{
  "server": "http://192.168.1.10:8096",
  // Subtitles, in order of preference. Each entry can be a language ("zh", "en", "jpn"),
  // a word in the track title ("SDH", "bilingual", "中英"), or a tag in the subtitle file
  // name ("study" matches "Episode 1.study.ja.ass"). Leave it out to use your Jellyfin
  // profile's "preferred subtitle language".
  "subtitlePrefs": ["en"],
  // Audio languages, in order of preference. Leave it out to use your Jellyfin profile's setting.
  "audioPrefs": ["ja", "en"]
}
```

To pass extra options to mpv, set `COUCHFIN_MPV_ARGS`, for example
`COUCHFIN_MPV_ARGS="--ao=pulse"`.

## Raspberry Pi TV box

[docs/raspberry-pi.md](docs/raspberry-pi.md) walks through turning a Raspberry Pi 4 or 5
into a Couchfin TV box. It covers the sway kiosk session, the GPU setting that triples UI
speed, HDMI-CEC remotes, and which mpv video output to use for each codec.

## How it works

```
┌──────────────┐  HTTP (JSON, posters)  ┌──────────────────┐
│ Couchfin UI  │ ─────────────────────▶ │ Jellyfin server  │
│ Rust + Slint │ ◀── progress reports ─ │                  │
└──────┬───────┘                        └────────▲─────────┘
       │ starts and controls (JSON IPC)          │ direct-play stream
┌──────▼───────┐                                 │
│     mpv      │ ────────────────────────────────┘
│ HW decoding  │
└──────────────┘
```

- `src/api.rs`: a small async Jellyfin client (reqwest + tokio)
- `src/main.rs`: app state, navigation, and image loading
- `src/player.rs`: launches mpv, adds external subtitles, picks tracks, and reports progress
- `ui/app.slint`: the whole UI, designed for 1280×720 and scaled to the screen

## Roadmap

- [ ] Search
- [ ] On-screen subtitle and audio picker (besides cycling with ↑/↓)
- [ ] Settings screen (server, account, track preferences)
- [ ] Movie detail page
- [ ] Play the next episode automatically, with a countdown
- [ ] Music libraries
- [ ] Packages (`.deb`, Flatpak)

Ideas and pull requests are welcome; see [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Couchfin is licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for
inclusion in this work by you, as defined in the Apache-2.0 license, shall be dual licensed
as above, without any additional terms or conditions.

The UI is built with [Slint](https://slint.dev), which has its own license terms for
distributed binaries (GPLv3, the Slint Royalty-free license, or a commercial license; see
[Slint's licensing](https://slint.dev/terms-and-conditions)). Couchfin's MIT/Apache code
can be combined with any of them.

Couchfin is an independent project and is not affiliated with the Jellyfin project.
