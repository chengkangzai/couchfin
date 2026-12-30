# Bluetooth speakers, headphones and controllers

**Settings → Bluetooth** pairs and connects Bluetooth speakers, headphones and game controllers
with the remote:

1. Switch **Bluetooth** on.
2. Put the speaker in pairing mode (usually a long press on its Bluetooth button) and choose
   **Find speakers, headphones or controllers**. It shows up in the list within a few seconds.
3. Choose it, then **Pair and connect**. Next time it reconnects by itself when it's switched
   on; choose it again to **Disconnect** or **Forget** it.

Your speakers are listed under **My devices**, each with a picture of what it is (speaker,
headphones, earbuds, soundbar, car or game controller), whether it's connected, and its battery when it
reports one. **Add a device** holds the search and whatever it found.

## Game controllers

The same page pairs Bluetooth game controllers (Xbox, PlayStation, Switch Pro, 8BitDo and
other gamepads). Hold the pad's pairing button (on many, Home together with Share or Select)
and choose **Find speakers, headphones or controllers**. A paired pad reconnects when you
press its Home button.

A pad works as a remote for Couchfin: the D-pad or left stick moves, A (the bottom button)
is OK, B is Back, Y or Select opens the menu, X or Start plays and pauses, the shoulder
buttons skip back and forward, and the Home/Guide button goes Home. The couchfin-remote
helper does this, and only while Couchfin is on screen: when another app (a game,
RetroArch) is in front, the helper lets go, so the game gets the pad as it is.

## Batteries

A connected speaker, headphones or controller that reports its charge shows it next to the
clock, and in Settings → Bluetooth. At 35% Couchfin says to charge it when you finish, and at
20% that it is low; each once per charge, over a film as a line in the picture. Speakers and
Xbox controllers report through BlueZ; PlayStation and Switch controllers through their Linux
driver. A speaker that reports nothing (many only tell a phone, over the hands-free profile)
shows no level.

## Idle speakers

Settings → Bluetooth → **Turn off idle speakers** (Never, or after 5, 15 or 30 minutes): a
speaker that plays nothing for that long is disconnected, and Couchfin says so. Speakers on
battery switch themselves off some minutes after they lose their connection (a Logitech X50
after 15), but never while connected, so this is what lets them sleep. Turn the speaker on
again and it reconnects. It needs the PipeWire setup below (`tv-audio-follow` asks PipeWire
whether anything plays); off by default, because a film paused for longer than that loses
its speaker.

## Choosing where the sound goes

**Settings → Sound → Sound output** picks the output: this box's own speakers (the 3.5 mm
jack), the TV over HDMI, a USB sound card or headset, an add-on sound board, or a connected
Bluetooth speaker. **Automatic** (the default) uses whatever was plugged in or connected
last, like a phone, and goes back to the one before when it's unplugged; with nothing
extra connected, the built-in output. Couchfin says where the sound went ("Sound now plays
through …"). Nothing is set up per device. A connected
speaker that isn't playing also offers **Play the sound here** in Settings → Bluetooth.

The change is heard within a couple of seconds. With the PipeWire setup below, every app's
sound moves at once, playing or not: Couchfin, a video, YouTube, a game. (With the plain ALSA
setup, Couchfin moves at once and other apps from their next video.) If the chosen speaker
is off, sound goes to the built-in output until it's back.

This row only appears on boxes with the `tv-audio-follow` helper below; on a desktop, use
the desktop's own sound settings.

Only things that play sound are listed (no phones or keyboards), and Couchfin only accepts a
pairing it started itself, so nobody nearby can pair with the TV on their own.

## Who does what

Couchfin talks to **BlueZ**, the Bluetooth service of every Linux distribution, over D-Bus.
That part is the same on Debian, Ubuntu, Fedora, Arch and Raspberry Pi OS.

Where the sound goes once a speaker is connected is up to the system's audio setup, not
Couchfin, so it works the same for every app on the box:

- **PipeWire** (the default on current desktop distributions, Ubuntu 22.10+, Fedora,
  Debian 12+ desktops): nothing to do. It moves the sound to a speaker as soon as it
  connects, and back when it disconnects. Install `libspa-0.2-bluetooth` (Debian/Ubuntu) if
  pairing works but there's no sound.
- **A TV box with no desktop** (such as the [Raspberry Pi setup](raspberry-pi.md)): PipeWire
  as the TV's user plus the small `tv-audio-follow` helper, below. That is what the Raspberry
  Pi setup uses on Debian 13 / Raspberry Pi OS trixie; it needs WirePlumber 0.5 or newer.
  On Debian 12 / Raspberry Pi OS bookworm (WirePlumber 0.4), use plain ALSA with
  [bluez-alsa](https://github.com/arkq/bluez-alsa) instead, which has one limit: apps other
  than Couchfin move to a new speaker only when they open the sound again.

If **Pair and connect** says the device has no Bluetooth audio service, neither of these is
installed.

## A TV box: PipeWire and tv-audio-follow

For Debian 13 (trixie), Raspberry Pi OS trixie and newer: this needs WirePlumber 0.5 or newer
(`wireplumber --version`), and `tv-audio-mode` refuses older ones. On Debian 12 / bookworm,
use [plain ALSA](#plain-alsa-bluez-alsa-and-tv-audio-follow) instead. Run these from the
Couchfin files ([get them](raspberry-pi.md#1-get-the-files): the repository or the release
tarball, which has `contrib/`):

```sh
sudo apt install bluez pipewire pipewire-pulse pipewire-alsa wireplumber \
    libspa-0.2-bluetooth swh-plugins python3 alsa-utils
sudo rfkill unblock bluetooth
sudo mkdir -p /etc/tv-audio /etc/pipewire/pipewire.conf.d /etc/wireplumber/wireplumber.conf.d
sudo cp contrib/raspberry-pi/pipewire/60-tv-limiter.conf /etc/pipewire/pipewire.conf.d/
sudo cp contrib/raspberry-pi/pipewire/50-tv.conf /etc/wireplumber/wireplumber.conf.d/
sudo cp contrib/raspberry-pi/bluetooth/asound.conf.in /etc/tv-audio/
sudo install -m 755 contrib/raspberry-pi/bluetooth/tv-audio-follow /usr/local/bin/
sudo install -m 755 contrib/raspberry-pi/pipewire/tv-audio-mode /usr/local/bin/
sudo cp contrib/raspberry-pi/bluetooth/tv-audio-follow.service /etc/systemd/system/
sudo systemctl enable tv-audio-follow
sudo PW_USER=pi tv-audio-mode pipewire     # pi: the TV's user
```

PipeWire runs as the TV's user and starts at boot (`loginctl enable-linger`), whether or not
anyone is logged in; `tv-audio-mode` remembers the user in `/etc/tv-audio/user` for the
helper. The helper picks the speaker (Settings → Sound → Sound output, or Automatic: the
one connected last) and makes it PipeWire's default; every app's sound, playing or not, moves there at once:
Couchfin, mpv, YouTube, games. On its way it passes the TV limiter (`60-tv-limiter.conf`,
a WirePlumber smart filter, +6 dB with peaks held at -1 dB), whichever speaker that is.
`50-tv.conf` keeps apps following the default, lets the TV's PipeWire use Bluetooth speakers
without an active login, keeps a speaker on music quality, starts a new speaker at 80% and
turns sound cards' volume in software, leaving the level the helper set once (below).
Changed a config file later? Run `sudo tv-audio-mode pipewire` again to apply it.

`sudo tv-audio-mode alsa` goes back to bluez-alsa and the ALSA template, and
`tv-audio-mode` says which is in use.

## Plain ALSA: bluez-alsa and tv-audio-follow

```sh
sudo apt install bluez bluez-alsa-utils swh-plugins python3 alsa-utils
sudo rfkill unblock bluetooth
sudo mkdir -p /etc/tv-audio
sudo cp contrib/raspberry-pi/bluetooth/asound.conf.in /etc/tv-audio/
sudo install -m 755 contrib/raspberry-pi/bluetooth/tv-audio-follow /usr/local/bin/
sudo cp contrib/raspberry-pi/bluetooth/tv-audio-follow.service /etc/systemd/system/
sudo systemctl enable --now tv-audio-follow
# keep a speaker's stream open between sounds (some speakers drop the link otherwise)
sudo mkdir -p /etc/systemd/system/bluealsa.service.d
sudo cp contrib/raspberry-pi/bluetooth/bluealsa-keep-alive.conf /etc/systemd/system/bluealsa.service.d/keep-alive.conf
sudo systemctl daemon-reload && sudo systemctl restart bluealsa
```

`tv-audio-follow` checks every two seconds what can play (the jack, an HDMI screen that
takes sound, any other sound card: USB or an add-on board, connected Bluetooth speakers) and which one Settings asked for, and writes
`/etc/asound.conf` from `/etc/tv-audio/asound.conf.in` (edit the template, not the result).
In the ALSA setup, apps pick the change up when they next open the sound device. Couchfin watches `current` and
reopens its own: the interface sounds' device, and mpv's (`ao-reload`) while a video plays.

It shares three small files with Couchfin in `/var/lib/tv-audio` (group `audio`, so the
TV user must be in that group):

| File | Written by | Holds |
|---|---|---|
| `outputs` | the helper | what can play now, one `id<TAB>name` per line |
| `current` | the helper | the id sound goes to now |
| `choice` | Couchfin | `auto`, or an id from `outputs` |

Ids are `jack`, `hdmi:<card>`, `usb:<card>`, `card:<card>` and `bt:<address>`. A sound
card seen for the first time has its own volume set once, to -12 dB (`CARD_LEVEL`): the
volume keys turn the template's one volume, which every output goes through, so a USB card
left at its usual -20 dB stays quiet, while at full volume many distort on loud music. Its
mic and line inputs are kept out of the speaker. A level tuned by hand is kept. Another distribution can offer the same
setting by keeping these files up to date its own way (`COUCHFIN_AUDIO_DIR` points Couchfin
at another folder).

The template also has a limiter: the volume keys can go 6 dB past full scale, and loud
peaks are squashed instead of crackling. `LOCAL_CARD` in the service's environment names the
built-in output's ALSA card (default `Headphones`, the Raspberry Pi 4's 3.5 mm jack; the
template's `@LOCAL_CARD@` becomes it), and `LOCAL_LABEL` what Settings calls it. A board
without that card (a Raspberry Pi 5 has no jack) sets it with
`sudo systemctl edit tv-audio-follow`:

```ini
[Service]
Environment=LOCAL_CARD=vc4hdmi0 "LOCAL_LABEL=TV (HDMI)"
```

(`aplay -l` lists the cards.)

## Good to know

- Bluetooth sound arrives a fraction of a second late (often 0.1–0.2 s). mpv keeps the
  picture in step on most speakers; if lips and voices drift, the speaker reports its delay
  wrongly.
- A speaker that's switched off while a video plays: a couple of seconds later the sound
  moves to the next output (the built-in one, if nothing else is connected). With the plain
  ALSA setup that is true in Couchfin; other apps stay silent until their next video.
- `bluetoothctl` does everything this page does, from a terminal.
