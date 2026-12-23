# Raspberry Pi TV box

This guide turns a Raspberry Pi 4 or 5 into a TV box that boots straight into Couchfin.
It was written on a Raspberry Pi 4 (8 GB) running Debian 13 (trixie); Raspberry Pi OS
Lite (bookworm or newer) works the same way.

The setup is a [sway](https://swaywm.org) session that shows one fullscreen app. Couchfin
draws the menus; mpv plays the video directly on the GPU.

## 1. Packages

```sh
sudo apt install sway mpv fonts-noto-cjk
```

`fonts-noto-cjk` is only needed if your library has Chinese, Japanese or Korean titles or
subtitles. For YouTube trailers on movie pages, also install
[yt-dlp](https://github.com/yt-dlp/yt-dlp) (the standalone `yt-dlp_linux_aarch64` release
as `/usr/local/bin/yt-dlp`; Debian's package is often too old for YouTube) and let it update
itself now and then with `yt-dlp -U`. Then install Couchfin itself, from a
[release](https://github.com/chengkangzai/couchfin/releases) or by building it (see the
README), to `/usr/local/bin/couchfin`.

## 2. The GPU setting that matters most

On the Pi 4, sway by default points Wayland apps at the display device (`vc4`) instead of
the 3D GPU (`v3d`). Apps then fall back to software rendering (`llvmpipe`). The UI runs at
about 20 fps instead of 60, and the CPU does work the GPU should do.

Set these two variables **before** starting sway:

```sh
export WLR_RENDERER=gles2
export WLR_RENDER_DRM_DEVICE=/dev/dri/renderD128
```

To check it worked, run `eglinfo -B -p wayland` (from `mesa-utils`) inside the session.
The renderer should say **V3D**, not llvmpipe.

## 3. Kiosk session

Copy [`contrib/raspberry-pi/sway-kiosk.conf`](../contrib/raspberry-pi/sway-kiosk.conf)
to `~/.config/sway/couchfin.conf`, and put
[`remote-back.xkb`](../contrib/raspberry-pi/remote-back.xkb) and
[`couchfin-bg.png`](../contrib/raspberry-pi/couchfin-bg.png) next to it. The config:

- runs Couchfin fullscreen and leaves sway when Couchfin exits
- hides the mouse pointer
- maps the remote's Android-style **Back** and **Exit** keys to Esc (see below)

Start it from a script that a systemd service or a TTY autologin runs:

```sh
#!/bin/sh
export XDG_RUNTIME_DIR=/run/user/$(id -u)
export WLR_RENDERER=gles2
export WLR_RENDER_DRM_DEVICE=/dev/dri/renderD128
exec sway -c ~/.config/sway/couchfin.conf
```

The user needs to be in the `video`, `render` and `input` groups.

## 4. Remotes

**HDMI-CEC (your TV's own remote).** CEC button presses arrive at the Pi as CEC messages,
not key presses. A small bridge has to turn them into key presses: run `cec-ctl --monitor`
from `v4l-utils`, read the "user control pressed" messages, and send the matching keys
through `/dev/uinput` (for example with python-evdev). Map OK → Enter, Exit → Backspace,
and the arrows to the arrow keys. Some TVs (Philips, for example) keep the Back button for
themselves; on those, use Exit.

**USB "air mouse" remotes** work as keyboards out of the box. Many send an Android-style
**Back** key (`KEY_BACK`). Slint and most desktop apps ignore it, so `remote-back.xkb` maps
it (and `KEY_EXIT`) to Esc inside the sway session:

```
input type:keyboard xkb_file ~/.config/sway/remote-back.xkb
```

To see what a button sends, run `sudo evtest` and press it.

## 5. Which mpv video output Couchfin uses

Couchfin picks mpv options per video codec. The choices come from measuring 1080p files on
a Pi 4:

| Video | mpv options | Result |
|---|---|---|
| H.264, 8-bit | `--vo=dmabuf-wayland --hwdec=v4l2m2m` | 0 dropped frames, ~8 % CPU |
| HEVC, 8 or 10-bit | `--vo=dmabuf-wayland --hwdec=drm` | 0–1 dropped frames, ~2 % CPU |
| Anything else (10-bit H.264, VC-1, RealVideo…) | `--vo=wlshm`, software decoding with fast flags | mostly smooth up to 1080p |

Avoid `--vo=gpu` on the Pi. With any hardware decoder it dropped about 15 frames per second
at 1080p.

`dmabuf-wayland` hands decoded frames straight to the compositor, so the video is never
copied by the CPU. For this reason, Couchfin hides its own window while mpv plays.

To override the options, set `COUCHFIN_MPV_ARGS` (they are added last, so they win).

## 6. Sound

mpv uses PulseAudio or PipeWire when they are running; otherwise ALSA. For HDMI audio
without a sound server, set `COUCHFIN_MPV_ARGS="--ao=alsa --audio-device=alsa/hdmi:CARD=vc4hdmi0"`
(`mpv --audio-device=help` lists the names).

For Bluetooth speakers, USB sound cards, and a limiter so the volume keys never crackle,
see [bluetooth.md](bluetooth.md#a-tv-box-pipewire-and-tv-audio-follow): PipeWire as the TV's
user, so a speaker that connects takes the sound at once in every app.

**Volume keys**: the kiosk config ([sway-kiosk.conf](../contrib/raspberry-pi/sway-kiosk.conf))
sends them to `couchfin --volume up|down|mute`. Couchfin changes the volume and shows a bar
with the level and the output (over a video, a line from mpv; over another app such as
YouTube or RetroArch, a small overlay of its own). Each press goes to the next multiple
of 5. It turns PipeWire's default
speaker when there is one, else the first ALSA control of Master, Boost, PCM…; set
`"volumeControl"` in config.json to name another.

## Troubleshooting

- **The menus are slow**: check step 2 (`eglinfo` must say V3D).
- **Video plays but the screen is black**: make sure nothing else is drawn on top of mpv,
  and that your sway build has the `dmabuf-wayland` protocols (sway 1.8 or newer).
- **Back does nothing**: run `evtest`, find the key your remote sends, and add it to
  `remote-back.xkb`.
- **Logs**: Couchfin writes to stderr (redirect it to a file in your start-up script), and
  mpv's log of the last video is `~/.local/state/couchfin/mpv.log` (the one before is `mpv.log.1`).
- **More**: [Troubleshooting and FAQ](troubleshooting.md).
