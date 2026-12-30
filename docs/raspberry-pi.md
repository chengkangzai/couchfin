# Raspberry Pi TV box

This guide turns a Raspberry Pi 4 or 5 into a TV box that boots straight into Couchfin.
It was written on a Raspberry Pi 4 (8 GB) running Debian 13 (trixie); Raspberry Pi OS Lite
(trixie) works the same way. Use a 64-bit system: release builds are for 64-bit ARM
(`arm64`) and 64-bit PCs (`amd64`) only. Raspberry Pi OS bookworm and Debian 12 work too,
with the [plain ALSA sound setup](bluetooth.md#plain-alsa-bluez-alsa-and-tv-audio-follow)
instead of PipeWire (step 7).

The setup is a [sway](https://swaywm.org) session that shows one fullscreen app. Couchfin
draws the menus; mpv plays the video directly on the GPU.

Run the commands below over SSH or at the Pi's console, as the user the TV will run as
(`pi` in the examples).

## 1. Get the files

The steps below copy files from Couchfin's `contrib/` folder. Get it one of two ways:

- **The release tarball**: download `couchfin-v<version>-linux-aarch64.tar.gz` from the
  [latest release](https://github.com/chengkangzai/couchfin/releases) and unpack it:
  `tar xzf couchfin-v*-linux-aarch64.tar.gz && cd couchfin-v*-linux-aarch64`
- **The repository**: `git clone https://github.com/chengkangzai/couchfin && cd couchfin`

The commands below run from that folder.

## 2. Packages and Couchfin

```sh
sudo apt install sway mpv fonts-noto-cjk python3 alsa-utils
```

`fonts-noto-cjk` is only needed if your library has Chinese, Japanese or Korean titles or
subtitles. For YouTube trailers on movie pages, also install
[yt-dlp](https://github.com/yt-dlp/yt-dlp) (the standalone `yt-dlp_linux_aarch64` release
as `/usr/local/bin/yt-dlp`; Debian's package is often too old for YouTube) and let it update
itself now and then with `yt-dlp -U`.

Then install Couchfin from the `.deb` of the same release (`couchfin_<version>-1_arm64.deb`):

```sh
sudo apt install ./couchfin_*_arm64.deb
```

That puts `couchfin` in `/usr/bin`, starts the remote helper, and lets Settings → About
install new versions. Install it **one way only**: don't also copy the tarball's programs to
`/usr/local/bin`. The updater updates the `.deb`'s copy, while `/usr/local/bin` comes first
on the `PATH`, so the old copy would keep running. (Without the `.deb`, put the tarball's
programs in `/usr/local/bin` as in the [README](../README.md#other-linux), and not the `.deb`.)

The TV's user needs these groups; `couchfin` lets it restart and turn off the box from
Couchfin's power menu (with the rule in step 4):

```sh
sudo groupadd --system --force couchfin
sudo usermod -aG video,render,input,audio,couchfin pi
```

## 3. The GPU setting that matters most

On the Pi 4, sway by default points Wayland apps at the display device (`vc4`) instead of
the 3D GPU (`v3d`). Apps then fall back to software rendering (`llvmpipe`). The UI runs at
about 20 fps instead of 60, and the CPU does work the GPU should do.

These two variables, set **before** sway starts, fix it (`couchfin-session` in step 4 sets
them):

```sh
export WLR_RENDERER=gles2
export WLR_RENDER_DRM_DEVICE=/dev/dri/renderD128
```

To check it worked, run `eglinfo -B -p wayland` (from `mesa-utils`) inside the session.
The renderer should say **V3D**, not llvmpipe.

## 4. Start at boot

The box logs the TV's user in on the first console (tty1) at boot, and that login starts
`couchfin-session`: sway with the kiosk config, started again whenever it ends.

```sh
# the session and its sway config
sudo install -m 755 contrib/raspberry-pi/couchfin-session /usr/local/bin/
mkdir -p ~/.config/sway
cp contrib/raspberry-pi/sway-kiosk.conf ~/.config/sway/couchfin.conf
cp contrib/raspberry-pi/remote-back.xkb contrib/raspberry-pi/couchfin-bg.png ~/.config/sway/
# log in on tty1 at boot, and start the session from that login
sudo mkdir -p /etc/systemd/system/getty@tty1.service.d
sed "s/--autologin pi/--autologin $USER/" contrib/raspberry-pi/autologin.conf |
    sudo tee /etc/systemd/system/getty@tty1.service.d/autologin.conf >/dev/null
echo '[ "$(tty)" = /dev/tty1 ] && exec couchfin-session' >> ~/.profile
# let Couchfin's power menu restart and turn off the box
sudo cp contrib/raspberry-pi/couchfin-power.rules /etc/polkit-1/rules.d/50-couchfin-power.rules
sudo reboot
```

(If you have a `~/.bash_profile`, bash reads it instead of `~/.profile`: put the line there.)

The kiosk config ([`sway-kiosk.conf`](../contrib/raspberry-pi/sway-kiosk.conf)):

- runs Couchfin fullscreen and leaves sway when Couchfin exits (the session starts it again)
- hides the mouse pointer
- maps the remote's Android-style **Back** and **Exit** keys to Esc (see below)
- sends the volume keys to Couchfin

Ctrl+Alt+Backspace leaves sway from a keyboard. For a shell, use SSH or another console
(Ctrl+Alt+F2). The session's output, Couchfin's included, goes to
`~/.local/state/couchfin/session.log`.

## 5. Remotes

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

## 6. Which mpv video output Couchfin uses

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

## 7. Sound

mpv uses PulseAudio or PipeWire when they are running; otherwise ALSA. For HDMI audio
without a sound server, set `COUCHFIN_MPV_ARGS="--ao=alsa --audio-device=alsa/hdmi:CARD=vc4hdmi0"`
(`mpv --audio-device=help` lists the names).

For Bluetooth speakers, USB sound cards, and a limiter so the volume keys never crackle,
set up [PipeWire and tv-audio-follow](bluetooth.md#a-tv-box-pipewire-and-tv-audio-follow):
PipeWire as the TV's user, so a speaker that connects takes the sound at once in every app.
That needs WirePlumber 0.5 or newer (Debian 13 / Raspberry Pi OS trixie); on Debian 12 /
bookworm, use the [plain ALSA setup](bluetooth.md#plain-alsa-bluez-alsa-and-tv-audio-follow).

**Volume keys**: the kiosk config ([sway-kiosk.conf](../contrib/raspberry-pi/sway-kiosk.conf))
sends them to `couchfin --volume up|down|mute`. Couchfin changes the volume and shows a bar
with the level and the output (over a video, a line from mpv; over another app such as
YouTube or RetroArch, a small overlay of its own). Each press goes to the next multiple
of 5. It turns PipeWire's default
speaker when there is one, else the first ALSA control of Master, Boost, PCM…; set
`"volumeControl"` in config.json to name another.

## Troubleshooting

- **The menus are slow**: check step 3 (`eglinfo` must say V3D).
- **Video plays but the screen is black**: make sure nothing else is drawn on top of mpv,
  and that your sway build has the `dmabuf-wayland` protocols (sway 1.8 or newer).
- **Back does nothing**: run `evtest`, find the key your remote sends, and add it to
  `remote-back.xkb`.
- **Nothing starts at boot**: log in on the console and run `couchfin-session` by hand to see
  the error; `~/.local/state/couchfin/session.log` has the last session's output.
- **Logs**: Couchfin writes to stderr, which `couchfin-session` puts in
  `~/.local/state/couchfin/session.log` (the session before: `session.log.1`), and
  mpv's log of the last video is `~/.local/state/couchfin/mpv.log` (the one before is `mpv.log.1`).
- **More**: [Troubleshooting and FAQ](troubleshooting.md).
