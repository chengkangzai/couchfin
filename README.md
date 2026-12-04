<div align="center">

<img src="assets/icon.svg" alt="" width="112">

# Couchfin

**A fast Jellyfin client for the TV. Made for the Raspberry Pi and a remote, at home on any Linux box.**

[![CI](https://github.com/chengkangzai/couchfin/actions/workflows/ci.yml/badge.svg)](https://github.com/chengkangzai/couchfin/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/chengkangzai/couchfin?include_prereleases&label=release)](https://github.com/chengkangzai/couchfin/releases)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![Made with Slint](https://img.shields.io/badge/UI-Slint-2379F4.svg)](https://slint.dev)

<img src="docs/img/home.png" alt="Home screen" width="49%"> <img src="docs/img/search.png" alt="Search with the on-screen keyboard" width="49%">
<img src="docs/img/signin.png" alt="Signing in with the remote" width="49%"> <img src="docs/img/night-clock.png" alt="Night clock screensaver" width="49%">

<sub>Screenshots: the public [Jellyfin demo server](https://demo.jellyfin.org/stable).</sub>

[Install](#install) · [Features](docs/features.md) · [Remote setup](#remotes) · [Raspberry Pi guide](docs/raspberry-pi.md) · [Configuration](docs/configuration.md)

</div>

## Why Couchfin

Most Jellyfin TV clients are web apps, and on a small ARM board they crawl. Couchfin is native:

- **Smooth on a Raspberry Pi 4.** The interface is Rust + [Slint](https://slint.dev), drawn on
  the GPU at 57–60 fps (the web-based clients we tried ran at 12–37 fps).
- **Hardware-decoded video.** Playback is [mpv](https://mpv.io): 1080p H.264 at ~8 % CPU with
  no dropped frames, and files play as they are, so the server doesn't transcode.
- **Made for a remote.** Arrows, OK and Back reach everything. A mouse and keyboard work too.

[How we compared the other clients →](docs/why.md)

## Highlights

|  |  |
|---|---|
| **Browse** | Continue Watching, Next Up, favourites, libraries in Grid, List or Netflix-style Showcase, A–Z that understands Chinese, Korean and Japanese titles, search that finds 咱们裸熊 from "zmlx" |
| **Watch** | Resume anywhere, Skip intro / credits, Up next with autoplay, a control bar with seek previews, server conversion only when the device can't cope |
| **Subtitles** | Switch while watching, two at once (any track on top or bottom), size / height / timing, and each show remembers its choice |
| **The couch** | Profiles with optional PINs, a screensaver (backdrops or a night clock), soft interface sounds, HDMI-CEC hooks for the TV |
| **Remotes** | Teach it any remote's buttons with a drawn remote in Settings → Remote |

Everything, in detail: [docs/features.md](docs/features.md).

> **Beta.** Couchfin is in daily use on our TV, but it's young: 0.x releases are pre-releases,
> and 1.0 will be the first feature-complete version.

## Install

### Debian, Ubuntu, Raspberry Pi OS

Download the `.deb` for your machine (`amd64` for a PC, `arm64` for a Raspberry Pi or other
64-bit ARM board) from the [latest release](https://github.com/chengkangzai/couchfin/releases), then:

```sh
sudo apt install ./couchfin_*.deb
sudo usermod -aG input $USER   # lets Settings → Remote talk to the remote helper; log in again
```

That brings in mpv, puts Couchfin in your app menu, and starts the remote helper. Runs on
Debian 12, Ubuntu 24.04, Raspberry Pi OS (bookworm) and newer.

### Other Linux

Each release also has a `.tar.gz` with the two programs (`couchfin`, `couchfin-remote`) for
`x86_64` and `aarch64`. You need mpv installed.

### From source

```sh
sudo apt install mpv libfontconfig-dev libxkbcommon-dev libxkbcommon-x11-0 libasound2-dev build-essential pkg-config
git clone https://github.com/chengkangzai/couchfin && cd couchfin
cargo build --release          # Rust 1.88 or newer
./target/release/couchfin
```

It builds on macOS too.

### First run

Couchfin looks for a Jellyfin server on your network and shows a **Quick Connect** code: enter
it in Jellyfin on your phone (Profile → Quick Connect). Prefer a password, or is your server
somewhere else? Choose **Sign in with a password** or **Change server** under the code.

`couchfin --fullscreen` starts full screen (F11 switches); `couchfin --help` lists the rest.

## Using it

| Key | Browsing | During playback |
|---|---|---|
| Arrows | Move | ◀ back 10 s, ▶ forward 30 s, ▲ subtitles, ▼ audio |
| OK / Enter | Open or play | Control bar; Skip intro when it shows |
| Back / Esc | Go back | Stop |
| Home | Home screen | |
| Menu | The focused title's menu | Control bar |
| Letters | Search | |
| Mouse | Click anything, right-click to go back, wheel to scroll | |

What the arrows and OK do while a video plays can be changed in Settings → Remote.

<a id="remotes"></a>
### Remotes

HDMI-CEC TV remotes, air mice and keyboards all work. If some buttons don't (many remotes
send keys apps never see), open **Settings → Remote → Set up remote**: a drawn remote lights
up each button in turn, you press it once, and Couchfin learns it.

This uses the `couchfin-remote` helper, which comes with the `.deb`. It only changes buttons
while Couchfin is open, so Kodi or a browser get your remote as before. To undo everything:
Settings → Remote → Forget learned buttons, or over SSH
`sudo couchfin-remote --reset && sudo systemctl restart couchfin-remote`.

<details>
<summary>Installing the helper by hand (from source or the .tar.gz)</summary>

```sh
sudo install -m 755 couchfin-remote /usr/local/bin/
sudo cp contrib/couchfin-remote.service /etc/systemd/system/
sudo systemctl enable --now couchfin-remote
```

</details>

## Raspberry Pi TV box

[docs/raspberry-pi.md](docs/raspberry-pi.md) turns a Raspberry Pi 4 or 5 into a Couchfin TV
box: a sway kiosk session, the GPU setting that triples UI speed, HDMI-CEC, and the right mpv
video output for each codec.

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

| | |
|---|---|
| `src/api.rs` | a small async Jellyfin client (reqwest + tokio) |
| `src/main.rs` | app state, navigation and image loading |
| `src/player.rs` | starts mpv, picks tracks, reports progress |
| `src/remote.rs`, `src/bin/couchfin-remote.rs` | remote setup and its helper |
| `ui/app.slint` | the whole interface, designed at 1280×720 and scaled |
| `assets/couchfin.lua` | the player's control bar, subtitle picker and Up next card |

Settings live in `~/.config/couchfin/config.json`; see [docs/configuration.md](docs/configuration.md).

## Roadmap

**Done in 0.x:** everything above, plus `.deb` packages.
**For 1.0:** subtitle and audio language preferences in Settings, music libraries, Flatpak and AUR packages.
**Ideas:** themes, so the whole UI can look like Kodi, Netflix or Windows Metro.

Ideas and pull requests are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md).

## Credits

Couchfin stands on [Jellyfin](https://github.com/jellyfin/jellyfin) and its well-documented API,
[mpv](https://github.com/mpv-player/mpv), which plays every video, and
[Slint](https://github.com/slint-ui/slint), fast enough for 60 fps on a Pi. The name follows
the "-fin" tradition of [Swiftfin](https://github.com/jellyfin/Swiftfin),
[Switchfin](https://github.com/dragonflylee/switchfin) and
[Moonfin](https://github.com/Moonfin-Client/Moonfin-Core); the home rows follow
[Jellyfin for Android TV](https://github.com/jellyfin/jellyfin-androidtv) and
[Jellyfin for Kodi](https://github.com/jellyfin/jellyfin-kodi). Thank you to everyone who
builds them, and the Rust crates underneath.

## License

MIT or Apache-2.0, at your option ([LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE)).
Contributions are dual licensed the same way unless you say otherwise.

The UI toolkit, [Slint](https://slint.dev), has its own terms for distributed binaries
(GPLv3, royalty-free or commercial; see [Slint's licensing](https://slint.dev/terms-and-conditions)),
and Couchfin's code can be combined with any of them. Couchfin is an independent project,
not affiliated with Jellyfin.
