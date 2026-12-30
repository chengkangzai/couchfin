# Configuration

Settings are stored in `~/.config/couchfin/config.json`. Couchfin writes the server and
sign-in itself, and Settings → Language sets the track languages. You only edit the file for
what Settings doesn't offer, such as a word of a track's title or a file-name tag.

The example below explains each setting with `//` notes. The real file is plain JSON:
**leave the `//` notes out**, and keep the commas between entries. If Couchfin can't read the
file, it keeps it as `config.json.bad-<number>` next to it, says so on screen and starts
fresh, so nothing you wrote is lost.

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
  // Interface language: "" (Automatic: the system's LANG), "en", "zh-Hans", "zh-Hant", "ms"
  // or "ja". Settings → Language → Interface language.
  "uiLanguage": "",
  // Interface sounds (also in Settings → Sound)
  "sounds": true,
  "soundVolume": 0.3,
  // How videos sound: "off", "night" (even volume: quiet speech up, loud bangs down) or
  // "voice" (dialogue lifted over music and effects). Settings → Sound → Video sound, or the
  // control bar's Sound button while watching (that choice is kept for the next video).
  "soundMode": "off",
  // Extra loudness for videos in dB, 0 (off) to 20, like Kodi's volume amplification; a
  // limiter keeps loud scenes from crackling. Settings → Sound → Volume boost, or the
  // control bar's Sound panel in 1 dB steps (kept for the next video).
  "soundBoost": 0,
  // Switch the TV to a refresh rate that suits each video while it plays (a 25 fps film at
  // 50 Hz, 23.976 fps at 24 Hz, or 59.94 Hz when the TV has no 24 Hz), and back afterwards.
  // Settings → Playback → Match frame rate. Needs the sway compositor for now.
  "matchFrameRate": false,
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
  // press ends it). For example, wake the TV over HDMI-CEC when a video starts.
  // "reboot" and "poweroff" are what the power menu's Restart and Turn off run (default
  // "systemctl reboot" and "systemctl poweroff"; an error shows on screen):
  "hooks": { "play": "cec-ctl --to 0 --image-view-on", "poweroff": "cec-ctl --to 0 --standby; systemctl poweroff" },
  "apps": [
    { "name": "Kodi", "command": "touch /tmp/want-kodi; swaymsg exit" },
    { "name": "AirPlay", "command": "touch /tmp/want-airplay; swaymsg exit", "icon": "~/Pictures/airplay.svg" }
  ]
}
```

To pass extra options to mpv, set `COUCHFIN_MPV_ARGS`, for example
`COUCHFIN_MPV_ARGS="--ao=pulse"`.
