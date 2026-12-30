<div align="center">

<img src="assets/icon.svg" alt="" width="112">

# Couchfin

**A fast Jellyfin client for the TV. Made for the Raspberry Pi and a remote, at home on any Linux box.**

[![CI](https://github.com/chengkangzai/couchfin/actions/workflows/ci.yml/badge.svg)](https://github.com/chengkangzai/couchfin/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/chengkangzai/couchfin?include_prereleases&label=release)](https://github.com/chengkangzai/couchfin/releases)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![Made with Slint](https://img.shields.io/badge/UI-Slint-2379F4.svg)](https://slint.dev)

<img src="docs/img/home.png" alt="Home screen with Continue Watching and Next Up" width="49%"> <img src="docs/img/player.png" alt="The control bar during a video" width="49%">

[Install](#install) · [Tour](#a-quick-tour) · [Features](docs/features.md) · [Remote setup](#remotes) · [Raspberry Pi guide](docs/raspberry-pi.md) · [Configuration](docs/configuration.md) · [Troubleshooting](docs/troubleshooting.md)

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
| **Sound** | Night mode (even volume), Clear voices (dialogue over music and effects) and a volume boost up to +20 dB, changed live while watching; pair Bluetooth speakers and headphones in Settings |
| **The couch** | Profiles with optional PINs, a screensaver (backdrops or a night clock), soft interface sounds, HDMI-CEC hooks for the TV |
| **Remotes** | Teach it any remote's buttons with a drawn remote in Settings → Remote, or use the Jellyfin app on your phone as the remote |
| **Around the box** | Bluetooth speakers, headphones and game controllers paired from Settings, with their battery next to the clock; sound follows the speaker connected last; updates from Settings |
| **Languages** | The interface in English, 简体中文, 繁體中文, Bahasa Melayu and 日本語; subtitle and audio language preferences |

Everything, in detail: [docs/features.md](docs/features.md).

## A quick tour

<table>
<tr>
<td width="50%"><img src="docs/img/movie.png" alt="Movie page"><br><b>Movie pages</b> with cast, similar titles and the trailer</td>
<td width="50%"><img src="docs/img/search.png" alt="Search"><br><b>Search</b> with an on-screen keyboard made for arrows, or just type</td>
</tr>
<tr>
<td><img src="docs/img/subtitles.png" alt="Subtitle picker with Bottom and Top columns"><br><b>Two subtitles at once</b>: put any track on the bottom or top line, with the video still in view</td>
<td><img src="docs/img/sound.png" alt="Sound panel"><br><b>Sound panel</b>: Night mode, Clear voices and a volume boost, without stopping the video</td>
</tr>
<tr>
<td><img src="docs/img/settings.png" alt="Settings"><br><b>Settings</b> in the style of Kodi; moving around never changes anything by accident</td>
<td><img src="docs/img/night-clock.png" alt="Night clock screensaver"><br><b>Screensaver</b>: backdrops, or a dim night clock that drifts around a black screen</td>
</tr>
</table>

<sub>Screenshots from the public [Jellyfin demo server](https://demo.jellyfin.org/stable). Video frames:
[Caminandes](https://caminandes.com) © Blender Foundation, CC BY; the subtitles are made up for the picture.</sub>

**Who it's for:** anyone with a Jellyfin server who wants a TV box that feels like an appliance:
a Raspberry Pi 4 or a small PC on Linux, driven by a remote. **What it doesn't do (yet):** music
libraries and Live TV; macOS builds are from source only; there is no ready-made SD-card image,
so the Pi is set up by following [the guide](docs/raspberry-pi.md).

## Install

### Debian, Ubuntu, Raspberry Pi OS

Download the `.deb` for your machine (`amd64` for a PC, `arm64` for a Raspberry Pi or other
64-bit ARM board) from the [latest release](https://github.com/chengkangzai/couchfin/releases), then:

```sh
sudo apt install ./couchfin_*.deb
sudo usermod -aG input $USER   # lets Settings → Remote talk to the remote helper; log in again
```

That brings in mpv, puts Couchfin in `/usr/bin` and your app menu, and starts the remote
helper. Runs on 64-bit Debian 12, Ubuntu 24.04, Raspberry Pi OS (bookworm) and newer; release
builds are 64-bit only (`amd64`, `arm64`), so on 32-bit Raspberry Pi OS build from source.
For a Raspberry Pi TV box, follow the [Raspberry Pi guide](docs/raspberry-pi.md): Debian 13 /
Raspberry Pi OS trixie is recommended, for its PipeWire sound setup.

Couchfin looks for new versions once a day. When one is out, Home says so once, and
**Settings → About → Version** installs it with OK and restarts Couchfin.

### Other Linux

Each release also has a `.tar.gz` with the programs (`couchfin`, `couchfin-remote`,
`couchfin-update`) for `x86_64` and `aarch64`, and the `contrib/` folder (service files and
the Raspberry Pi setup). You need mpv installed. Put the programs in `/usr/local/bin` and
install the updater (below) to update from Settings like the `.deb` does. Use one or the
other, not both: with the `.deb` installed too, the updater updates `/usr/bin` while
`/usr/local/bin` comes first on the `PATH`, so the old copy keeps running.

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

<img src="docs/img/signin.png" alt="Signing in with Quick Connect" width="60%">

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

**From your phone:** Couchfin shows up as a player in the official Jellyfin apps (signed in to
the same server). Tap the cast icon, pick Couchfin, and play anything on the TV; the phone
then pauses, seeks, stops and changes the volume, and its remote arrows and keyboard work in
the menus.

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

<details>
<summary>Updating from Settings with a hand install (/usr/local/bin)</summary>

```sh
sudo install -m 755 couchfin-update /usr/local/bin/
sudo cp contrib/couchfin-update.service /etc/systemd/system/
sudo cp contrib/couchfin-update.rules /etc/polkit-1/rules.d/50-couchfin-update.rules
sudo systemctl daemon-reload
```

The rule lets the person at the screen start this one service, which takes no input: it
installs the newest release from GitHub after checking its SHA-256, keeps the old programs in
`/var/lib/couchfin-update/previous` (`sudo couchfin-update --rollback` puts them back), and
Couchfin restarts into the new one. Without it, Settings → About still says
when a new version is out.

</details>

## Raspberry Pi TV box

[docs/raspberry-pi.md](docs/raspberry-pi.md) turns a Raspberry Pi 4 or 5 into a Couchfin TV
box: a sway kiosk session, the GPU setting that triples UI speed, HDMI-CEC, and the right mpv
video output for each codec.

## Troubleshooting

Server not found, stutter, no sound, buttons that do nothing, phone can't see the TV:
[docs/troubleshooting.md](docs/troubleshooting.md) has the fixes and a short FAQ.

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

**In 1.0:** everything above: audio delay, choosing between versions of a title (4K or 1080p,
cuts), subtitle and audio language preferences, downloading subtitles while watching, matching
the TV's refresh rate to the video, four interface languages, `.deb` packages and updates from
Settings.
**For 1.1:** music libraries, Flatpak and AUR packages, a ready-made Raspberry Pi image.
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
and Couchfin's code can be combined with any of them. **The release binaries** (the `.deb`
packages and tarballs) are built with Slint under the
[GNU GPLv3](https://www.gnu.org/licenses/gpl-3.0.html), so as a whole they are distributed under
the GPLv3; their source is this repository. The licences of every crate inside them are in
`THIRD-PARTY-LICENSES.html`, shipped with each release. Couchfin is an independent project,
not affiliated with Jellyfin.
