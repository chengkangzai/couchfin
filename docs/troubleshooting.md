# Troubleshooting and FAQ

Something not working? Find the symptom below. If it isn't here, see
[Reporting a problem](#reporting-a-problem) at the end.

- [Signing in](#signing-in)
- [Playback](#playback)
- [Sound](#sound)
- [Subtitles](#subtitles)
- [Remotes and keys](#remotes-and-keys)
- [Controlling Couchfin from your phone](#controlling-couchfin-from-your-phone)
- [Raspberry Pi](#raspberry-pi)
- [Questions](#questions)
- [Reporting a problem](#reporting-a-problem)

## Signing in

**Couchfin doesn't find my server.** Couchfin asks the local network (UDP port 7359) for
Jellyfin servers. That doesn't work when the server is on another network or VLAN, behind a
firewall that drops broadcasts, or in Docker without `--network host` (or `-p 7359:7359/udp`).
Choose **Change server** under the code and type the address, such as
`http://192.168.1.10:8096`, or start once with `couchfin --server http://192.168.1.10:8096`;
the address is remembered.

**"Quick Connect isn't available here."** Quick Connect is turned off on the server. An
admin can turn it on in the Jellyfin dashboard (General settings), or you can choose
**Sign in with a password** under the code.

**I entered the Quick Connect code but nothing happens.** Enter it while signed in as the
user you want on the TV, in the Jellyfin app or web page under Profile → Quick Connect.
Codes expire after a few minutes, and Couchfin then shows a new one by itself.

**Signing in on the TV signed me out somewhere else.** Each device needs its own device ID,
and Couchfin makes one per installation. If you copied `~/.config/couchfin/config.json` from
another machine, sign out (Settings → Account) and sign in again so this one gets its own.

**How do I start over?** Settings → Account → Sign out, or `couchfin --logout`. To reset
everything, delete `~/.config/couchfin/config.json`.

## Playback

**A video stutters, drops frames or stops by itself.** The device may not decode that format
well. In Settings → Playback, set **Server conversion** to **Always** and play it again:
Jellyfin then converts it to H.264. If that fixes it, keep Automatic for everything else.
On a Raspberry Pi, also check that the menus run at full speed
([GPU setting](raspberry-pi.md#3-the-gpu-setting-that-matters-most)): when the GPU isn't
used, video suffers too.

**Server conversion is slow or never starts.** Conversion happens on the server, so the
server needs the CPU (or a hardware encoder) to do it in real time, and Jellyfin's
transcoding must be allowed for your user.

**The picture is black but there is sound.** Something is drawn over mpv's video. On a
Raspberry Pi, see [Raspberry Pi](#raspberry-pi) below.

**Skip intro never shows up.** The server has to know where the intros are; install the
[Intro Skipper](https://github.com/intro-skipper/intro-skipper) plugin and let it scan your
shows.

**The trailer button doesn't play anything.** Trailers from YouTube need
[yt-dlp](https://github.com/yt-dlp/yt-dlp), recent enough for YouTube (`yt-dlp -U`).

**Resume starts from the wrong place.** Couchfin uses the position Jellyfin saved. If you
watched on another device since, that one's position wins. **Start over** on the movie page or
in a title's menu (Menu key) always starts from the beginning.

## Sound

**No sound at all.** mpv uses PipeWire or PulseAudio when one is running, otherwise ALSA.
Run `mpv --audio-device=help` to list the outputs and choose one with
`COUCHFIN_MPV_ARGS="--audio-device=…"`. For HDMI on a Raspberry Pi, see
[step 7 of the Pi guide](raspberry-pi.md#7-sound).

**Everything is too quiet.** Raise **Volume boost** (Settings → Sound, or the Sound button
on the control bar while watching): up to +20 dB, like Kodi's volume amplification. A
limiter stops loud scenes from crackling, so a big boost mostly lifts the quiet parts.

**I can't hear the dialogue / explosions wake the house.** Try the two sound modes, on the
same Sound panel:

- **Clear voices** lifts the dialogue over the music and effects (a 5.1 film is folded to
  stereo with the centre channel, where the voices are, turned up).
- **Night mode** evens out the volume: quiet speech comes up, loud bangs come down.

Both change instantly while the video plays, and your choice is kept for the next video.

**A Bluetooth speaker paired but plays nothing.** The system needs a Bluetooth audio
service: PipeWire with `libspa-0.2-bluetooth`, or bluez-alsa with `tv-audio-follow`; see
[bluetooth.md](bluetooth.md). If Couchfin says Bluetooth is switched off for the whole
system, run `sudo rfkill unblock bluetooth`.

**Interface clicks are annoying.** Settings → Sound → Interface sounds.

## Subtitles

**Chinese, Japanese or Korean text shows as boxes.** Install a CJK font, for example
`sudo apt install fonts-noto-cjk`.

**The wrong subtitle (or audio) track is picked.** Couchfin follows your Jellyfin user's
language settings. For finer control (a word in the track title such as `SDH` or `中英`, or
a tag in the file name), list your preferences in `subtitlePrefs` / `audioPrefs`; see
[configuration](configuration.md). A track you pick while watching is remembered for that
show.

**How do I show two subtitles at once?** Turn on Settings → Playback → **Second subtitle**.
While watching, press ▲: every track has a **Bottom** and a **Top** column.

**Subtitles are too small, too low or out of sync.** The **Aa** button on the control bar
sets size, height and timing.

**Find subtitles online says "Nothing found".** The search runs on your Jellyfin server, which
needs a subtitle plugin: install **Open Subtitles** under Dashboard → Plugins → Catalog and sign
it in with a free opensubtitles.com account. It searches your first two subtitle languages
(Settings → Language), or English if none are set.

**"This Jellyfin user may not download subtitles".** An admin can turn on **Allow subtitle
management** for that user under Dashboard → Users.

**A downloaded subtitle doesn't appear.** The server saves it next to the video and then rescans
it; on a slow server that can take longer than Couchfin waits. It is there the next time you
play the video.

## Remotes and keys

**Some buttons on my remote do nothing.** Many remotes send keys that apps never see. Open
Settings → Remote → **Set up remote** and press each button when it lights up. This needs
the `couchfin-remote` helper (installed by the `.deb`).

**"Learning buttons needs the couchfin-remote helper."** Check that the helper runs
(`systemctl status couchfin-remote`) and that your user is in the `input` group
(`sudo usermod -aG input $USER`, then log out and in again).

**The remote stopped working right after setup.** Settings → Remote → **Forget learned
buttons**, or over SSH:
`sudo couchfin-remote --reset && sudo systemctl restart couchfin-remote`.

**Update says "Couldn't update: … Interactive authentication required".** The polkit rule
that lets Couchfin start `couchfin-update` is missing, or Couchfin doesn't run in an active
local session (over SSH or as a system service it isn't one). Install
`contrib/couchfin-update.rules` as in the README, or update over SSH:
`sudo systemctl start couchfin-update; cat /var/lib/couchfin-update/status`.

**Couchfin won't start after an update.** Go back to the version you had: over SSH run
`sudo couchfin-update --rollback`, then restart the box (or the kiosk session). Each update
keeps the version it replaced in `/var/lib/couchfin-update/previous` for this. Please
[report](#reporting-a-problem) what went wrong; Couchfin offers the new version again later.

**Restart or Turn off says "Interactive authentication required".** The user Couchfin runs
as may not restart the box. Either allow it with a polkit rule (for a TV box, see
[contrib/raspberry-pi/couchfin-power.rules](../contrib/raspberry-pi/couchfin-power.rules),
which allows members of the `couchfin` group), or set the `reboot` and `poweroff` hooks to commands that are allowed
([configuration](configuration.md)).

**Back does nothing.** Some remotes send a Back key that the UI toolkit drops. Set the
remote up (above), or on a sway TV box use
[`remote-back.xkb`](../contrib/raspberry-pi/remote-back.xkb), which turns Back into Escape.

**Do learned buttons change my remote in other apps?** No. The helper only remaps while
Couchfin is open, so Kodi or a browser get the remote as before.

## Controlling Couchfin from your phone

**Couchfin doesn't show up in the phone app's cast list.** Check that:

1. Couchfin is on its home screen or further (it connects after signing in) and is version
   0.7 or newer.
2. The phone is signed in to the **same server**. With a different user, that user needs
   "Allow remote control of other users" in the Jellyfin dashboard (Users → the user).
3. The phone app is fully reloaded: some apps only refresh the device list when opened.

**Commands from the phone arrive late or not at all.** Couchfin keeps a connection open to
the server and reconnects by itself (within a minute) if the network drops. If it keeps
happening, check for a reverse proxy that closes idle WebSocket connections and allow
WebSockets on `/socket`.

**What can the phone do?** Play a title on the TV, pause, seek, skip back and forward, stop,
next episode, volume and mute, show a message, and use the remote arrows and
search keyboard in the menus. Picking audio or subtitle tracks from the phone is not
supported yet; use ▲ ▼ on the TV.

## Raspberry Pi

The [Raspberry Pi guide](raspberry-pi.md#troubleshooting) has its own list (slow menus,
black video, Back key, logs).

## Questions

**Does Couchfin work without a Raspberry Pi?** Yes: any Linux PC or ARM board with mpv,
and it builds on macOS. It is designed for a TV and a remote, but a mouse and keyboard work.

**Does it need a fast server?** No. Couchfin plays files as they are (direct play) whenever
the device can decode them, so the server only sends the file.

**Can I use it with Emby or Plex?** No, only Jellyfin.

**Where are the settings?** `~/.config/couchfin/config.json`; see
[configuration](configuration.md). Most of it is also in the Settings page.

## Reporting a problem

Open an [issue](https://github.com/chengkangzai/couchfin/issues/new/choose) with:

- `couchfin --version`, the device and the Linux distribution
- what you pressed and what happened
- the logs: Couchfin writes to its standard error (start it from a terminal to see it), and
  mpv's log of the last video is `~/.local/state/couchfin/mpv.log` (the one before is
  `mpv.log.1`)

Remove server addresses and user names from logs before posting them if you'd rather keep
them private.
