<div align="center">

<img src="assets/icon.svg" alt="" width="112">

# Couchfin

**A fast Jellyfin client for the TV that you drive with a remote, built for the Raspberry Pi.**

[![CI](https://github.com/chengkangzai/couchfin/actions/workflows/ci.yml/badge.svg)](https://github.com/chengkangzai/couchfin/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![Made with Slint](https://img.shields.io/badge/UI-Slint-2379F4.svg)](https://slint.dev)

<img src="docs/img/home.png" alt="Couchfin home screen" width="49%"> <img src="docs/img/search.png" alt="Search with the on-screen keyboard" width="49%">

<sub>Screenshots: the public [Jellyfin demo server](https://demo.jellyfin.org/stable).</sub>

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

## Why we built Couchfin

We wanted a TV box that did three things well:

1. **Ran on hardware we already had**: a Raspberry Pi 4 behind the TV, and no new purchases.
2. **Worked with the TV remote alone**: arrows, OK and Back. No mouse, no keyboard.
3. **Made subtitles easy**: open a video with the right subtitles already on, and switch
   them while it plays. We watch with Chinese and Japanese subtitles (and our own
   language-study subtitles), so CJK text has to look right.

Before writing any code, we spent a night trying the Jellyfin clients that already run on
Linux. Each is a good app made for different hardware or a different setup, and none fit
all three goals on our Pi 4:

| Client | What we liked | Why it didn't fit our Pi 4 setup |
|---|---|---|
| [Kodi](https://github.com/xbmc/xbmc) + [Jellyfin for Kodi](https://github.com/jellyfin/jellyfin-kodi) | Very complete, and works well with remotes | Felt slow to navigate on our Pi |
| [Jellyfin Desktop](https://github.com/jellyfin/jellyfin-desktop) | The full official Jellyfin interface | It is the web interface in a browser engine; scrolling ran at about 12 fps on the Pi |
| [Switchfin](https://github.com/dragonflylee/switchfin) | Beautiful console-style UI at a smooth 60 fps | On the Pi, playback was smooth only with software decoding (~145 % CPU); its Flatpak build had no sound in our session, and our remote's Back key wasn't recognised |
| [Moonfin](https://github.com/Moonfin-Client/Moonfin-Core) | Runs on almost every platform, polished design | Menus ran at 24–37 fps on the Pi, Chinese titles showed as empty boxes, and we couldn't reach the player's subtitle menu with the remote |

These results come from one Raspberry Pi 4 with one remote, tested in December 2026.
On a stronger device, or with a different setup, these clients may work very well. Try them!

So we built a small client that does only what a remote on a TV needs, and leaves the
heavy lifting to the Pi's video hardware through mpv.

## Features

- Home screen: Continue Watching, Next Up, Favourites, your libraries, and the latest items
  in each library
- **A menu for every title** (the Menu key, OK on an episode, or "Show options" on a show's
  page): play or resume, add to Favourites, mark watched or unwatched, go to the series, and
  remove it from Continue Watching or History
- Libraries in three views, remembered per library: **Grid** (posters), **List** (poster,
  details and description) or **Showcase**, laid out like Netflix: the focused title's
  backdrop and details fill the top, over rows of landscape cards (Continue watching, Newly
  added, Top rated, Not watched yet, one row per genre, then everything). Press Up from the
  top row for the Search button and the Filter ▾, Sort ▾ and View ▾ menus
- Filter a library to what you haven't watched, what's in progress, what you have watched,
  your favourites, or one genre
- Sort each library A–Z, by date added, year or rating. A–Z works across scripts the way phone
  contact lists do: Chinese titles sort by pinyin among the Latin ones (北京 under B), Korean
  titles follow in 가나다 order under ㄱ–ㅎ, Japanese kana under あ–わ, digits under #.
  Press Right at the end of a row for the A–Z rail and jump straight to a letter
- Posters and backdrops are kept on disk (`~/.cache/couchfin/images`, up to 400 MB), so
  pages fill in at once after a restart; a picture is downloaded again only when it changes
  on the server
- Search inside a library (the Search button, or just start typing on a library page). It
  matches romanised titles too: "zmlx" finds 咱们裸熊, "sarang" finds 사랑
- A series page with seasons and episodes
- A movie page with cast & crew (open someone to see everything they're in), "More like this",
  and the trailer (a trailer file on the server, or YouTube through
  [yt-dlp](https://github.com/yt-dlp/yt-dlp) when it is installed)
- Resume or start over
- Watch progress is reported to Jellyfin, so it stays in sync with your other devices
- **Subtitles you can switch while the video plays**: press ↑ for a large on-screen menu
  (↓ for audio). External subtitle files get readable names (`中文`, `English · SDH`,
  `Study · 日本語`) instead of file names
- **Up next**: when the end credits start, a card counts down to the next episode (Play now,
  or Cancel to watch the credits); both the card and autoplay can be switched off
- **Each show remembers its subtitle**: switch once during an episode, and the next episodes
  start with the same one
- **A control bar** on OK during playback: play/pause, seek, subtitles, audio, next episode.
  Press ▲ for the timeline: move with ◀ ▶ (faster while held) and OK jumps there, with a
  preview picture of each moment when the server has made them (Jellyfin "trickplay" images)
- **Skip intro / Skip credits**: a button appears during intros, recaps and credits, and OK
  skips them (during the credits it plays the next episode). Needs a server that knows where
  they are, such as one with the [Intro Skipper](https://github.com/intro-skipper/intro-skipper) plugin
- **Subtitle size, height and timing** from the control bar's **Aa** button; size and height
  are kept for the next video
- **Two subtitles at once** (optional, Settings → Playback → Second subtitle): while watching,
  the subtitle menu (▲) lists every track with a **Bottom** and a **Top** column, so any track
  can go on either line — Simplified over Traditional Chinese, Japanese over English, two
  tracks in the same language. Each show remembers its pair
- **Server conversion**: videos the device can't play smoothly by itself are converted to
  H.264 by Jellyfin.
  Only RealVideo and AV1 above 720p are converted automatically on a Raspberry Pi; choose
  Always or Never in Settings → Playback
- **Screensaver**: a slideshow of backdrops with the clock after a few idle minutes, or a
  dim **night clock** that drifts around a black screen
- **Profiles** (opt-in): everyone who signs in is remembered; a profile button on Home
  switches between them without signing in again, and a profile can be locked with a PIN
- **Search** with an on-screen keyboard built for the remote (or just type on a keyboard)
- **Settings** page in the style of Kodi: remote buttons during playback, sounds, size and account. ▲ ▼ move,
  ◀ ▶ switch between the category and option panels, OK flips a switch or opens a list of
  choices, so moving around never changes a setting by accident
- **Soft interface sounds** when you move, select and go back (generated in code; can be
  turned off)
- **Next episode plays by itself** after a 10-second countdown; any key stops it
- Picks subtitle and audio tracks from your Jellyfin language settings or your own ordered list
- Finds Jellyfin servers on your network by itself; sign in with Quick Connect (no typing)
- Chooses the best mpv video path for each codec on the Raspberry Pi (see
  [docs/raspberry-pi.md](docs/raspberry-pi.md))

> **Status: beta.** Couchfin is usable every day on our TV, but it's young. Beta releases (0.x) are marked "Pre-release" on GitHub; 1.0
> will be the first feature-complete version. See the [roadmap](#roadmap).

## Remote controls

| Key | Browsing | During playback |
|---|---|---|
| Arrows | Move | ← back 10 s, → forward 30 s, ↑ subtitle menu, ↓ audio menu |
| OK / Enter | Open or play | Control bar (play/pause, seek, subtitles, audio, next episode, stop); "Skip intro" when it shows |
| Back / Esc / Backspace | Go back | Stop and go back |
| Home | Go to the home screen | |
| Letters, or ↑ on the top row then OK | Search | |
| Menu | The focused title's menu | Control bar |
| Info | | Show the title and position |

The arrows and OK during playback can be changed in **Settings → Remote**, for example to
make ↑ / ↓ change the volume. HDMI-CEC TV remotes, "air mouse" remotes and keyboards all work.

### A remote whose buttons don't work

Many remotes send something apps never see for OK, Back, Home, Menu or play/pause (for
example `KEY_SELECT`, an Android-style Back, `KEY_HOMEPAGE`). **Settings → Remote → Set up
remote** shows a drawing of a remote and asks you to press each button once; buttons that
arrive as something else are then turned into the key Couchfin expects. Once OK is learned,
pressing it skips a button your remote doesn't have, and the summary at the end is driven
with the buttons you just taught it.

This needs the small `couchfin-remote` helper (Linux), which reads the remotes below the
apps. It changes buttons only while Couchfin is open, so Kodi, a browser or anything else
gets the remote exactly as before:

```sh
sudo install -m 755 target/release/couchfin-remote /usr/local/bin/
sudo cp contrib/couchfin-remote.service /etc/systemd/system/
sudo systemctl enable --now couchfin-remote
# the user running Couchfin must be in the "input" group
```

Learned buttons are kept in `/etc/couchfin/remote.json`. **Settings → Remote → Forget learned
buttons** undoes them; over SSH, `sudo couchfin-remote --reset && sudo systemctl restart
couchfin-remote` does the same.

## Install

Couchfin runs on Linux (Wayland or X11) and macOS. You need:

- **mpv**, for playback
- **Rust 1.88 or newer** ([rustup.rs](https://rustup.rs)), to build it
- **fontconfig** headers on Linux

```sh
# Debian / Ubuntu / Raspberry Pi OS
sudo apt install mpv libfontconfig-dev libxkbcommon-dev libxkbcommon-x11-0 libasound2-dev build-essential pkg-config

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
  // With the second subtitle on: what goes on top in a show's first episode, same kind of
  // entries (later episodes use what you picked). Leave it out to choose it while watching.
  "secondarySubtitlePrefs": ["ja"],
  // Audio languages, in order of preference. Leave it out to use your Jellyfin profile's setting.
  "audioPrefs": ["ja", "en"],
  // Remote buttons during playback (also in Settings → Remote). Actions: controls,
  // subtitles, audio, cycle-subtitles, cycle-audio, play-pause, seek-back, seek-forward,
  // volume-up, volume-down, chapter-next, chapter-prev, none.
  "playerKeys": { "up": "subtitles", "down": "audio", "left": "seek-back", "right": "seek-forward", "ok": "controls" },
  // Interface sounds (also in Settings → Sound)
  "sounds": true,
  "soundVolume": 0.3,
  // Optional "Apps" row on the home screen, for kiosk setups. Each command runs with sh -c.
  // "icon" is a PNG, JPEG or SVG file, or an installed icon name. Without it, Couchfin looks
  // for ~/.config/couchfin/icons/<name>.svg/.png, then the system icon named after the app
  // (Kodi's own icon is found this way), and otherwise shows the name on a coloured tile.
  // Size of text and posters (Settings → Display → Size): 1.0 Standard, 1.2 Large,
  // 1.4 Extra large. Use Large or bigger on a TV under ~32" or when you sit far away.
  "uiScale": 1.0,
  // How each library is sorted: "name", "added", "year" or "rating" (set from the Sort button)
  "librarySorts": { "<library id>": "name" },
  // How each library is shown: "grid", "list" or "showcase" (set from the View buttons)
  "libraryViews": { "<library id>": "showcase" },
  // When Jellyfin converts a video for this device: "auto", "always" or "never"
  // (Settings → Playback → Server conversion)
  "serverConversion": "auto",
  // Minutes without a key press before the screensaver, 0 = never (Settings → Display)
  "screensaverMinutes": 10,
  // "backdrops" or "clock" (Settings → Display → Screensaver style)
  "screensaverStyle": "backdrops",
  // Subtitle size (1.0 = as made) and height (100 = bottom), set from the control bar
  "subScale": 1.0,
  "subPos": 100,
  // Shell commands run (sh -c, not waited for) when something happens, to wire Couchfin to
  // the rest of a TV box: "play" (a video starts), "screensaver" (it starts), "wake" (a key
  // press ends it). For example, wake the TV over HDMI-CEC when a video starts:
  "hooks": { "play": "cec-ctl --to 0 --image-view-on" },
  "apps": [
    { "name": "Kodi", "command": "touch /tmp/want-kodi; swaymsg exit" },
    { "name": "AirPlay", "command": "touch /tmp/want-airplay; swaymsg exit", "icon": "~/Pictures/airplay.svg" }
  ]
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

**0.x (beta).** Daily use on a TV, collecting feedback:

- [x] Home, libraries, series and episodes, resume, next episode
- [x] Hardware-decoded playback on the Raspberry Pi, subtitle and audio switching
- [x] Server discovery, Quick Connect and password sign-in
- [x] Search (0.2)
- [x] On-screen subtitle and audio menu during playback (0.2)
- [x] Play the next episode automatically, with a countdown (0.2)
- [x] Control bar during playback, configurable remote buttons, settings page, interface sounds (0.3)
- [x] History, movie page, merged Continue Watching (0.4)
- [x] Library views, sorting and filters, favourites, title menu, cast and similar titles,
      skip intro, seek previews, server conversion, screensaver, user switching

**1.0 (feature complete):**

- [ ] Subtitle and audio language preferences in Settings
- [ ] Music libraries
- [ ] Packages (`.deb`, Flatpak)

**Ideas (not planned yet):** themes, so the whole UI can look like Kodi, Netflix or Windows
Metro.

Ideas and pull requests are welcome; see [CONTRIBUTING.md](CONTRIBUTING.md).

## Credits

Couchfin stands on the work of many people:

- **[Jellyfin](https://github.com/jellyfin/jellyfin)**: the free media server that makes all
  of this possible, and its well-documented API.
- **[mpv](https://github.com/mpv-player/mpv)**: plays every video. Couchfin only tells it
  what to play.
- **[Slint](https://github.com/slint-ui/slint)**: the UI toolkit. It is fast enough to stay at
  60 fps on a Raspberry Pi.
- **[Swiftfin](https://github.com/jellyfin/Swiftfin), [Switchfin](https://github.com/dragonflylee/switchfin)
  and [Moonfin](https://github.com/Moonfin-Client/Moonfin-Core)**: our name follows their
  "-fin" tradition. Switchfin showed us how good a native, console-style Jellyfin UI can feel.
- **[Jellyfin for Android TV](https://github.com/jellyfin/jellyfin-androidtv)** and
  **[Jellyfin for Kodi](https://github.com/jellyfin/jellyfin-kodi)**: the home screen rows
  (Continue Watching, Next Up, Latest) follow the layout their users already know.
- The Rust crates underneath: [tokio](https://github.com/tokio-rs/tokio),
  [reqwest](https://github.com/seanmonstar/reqwest), [serde](https://github.com/serde-rs/serde)
  and [image](https://github.com/image-rs/image).

Thank you to everyone who builds and maintains them.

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
