# Changelog

All notable changes are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [1.0.0] - 2026-12-30

**What's new in 1.0:** the first feature-complete Couchfin. The interface speaks 简体中文,
繁體中文, Bahasa Melayu and 日本語; titles with several versions let you choose; subtitles can be
downloaded while watching; Bluetooth speakers, headphones and game controllers pair from
Settings, with their batteries shown; and on a Raspberry Pi the sound follows whichever speaker
you connect, in every app. It also recovers on its own from a server that's away, a sign-in
that expired and a Wi-Fi drop, and updates itself from Settings, with a way back.

### Added

- **Turn off idle speakers** (Settings → Bluetooth): a Bluetooth speaker that plays nothing for
  5, 15 or 30 minutes is disconnected, so a speaker on battery can switch itself off; Couchfin
  says why it went. Off by default; needs the PipeWire setup
- **Several Jellyfin servers on the network**: Couchfin lists them and you pick one, instead of
  taking whichever answered first
- **A way out when the server can't be reached**: after three tries Couchfin says which server,
  keeps trying, and offers Try again and Change server, all with the remote
- **Signed out by the server**: if the server ends this TV's sign-in, Couchfin goes back to the
  sign-in page and says why, instead of showing errors
- **Going back after an update**: updates keep the version before, and
  `sudo couchfin-update --rollback` brings it back
- **A Raspberry Pi guide from a blank SD card**: getting the files, packages, autologin and a
  small `couchfin-session` loop, so Couchfin starts at boot

- **Volume bar**: the volume keys show Couchfin's own bar, with the level and where the
  sound goes, instead of a separate overlay; over a video, a line in the picture. Kiosk
  setups bind the keys to the new `couchfin --volume up|down|mute`, which works with
  PipeWire or plain ALSA. Each press lands on a round number (65, 70, 75…). The bar also
  shows over YouTube, games and other apps the kiosk opens
- **Raspberry Pi sound through PipeWire**: connect a speaker and the sound moves to it at
  once in every app, mid-film or mid-game, YouTube and RetroArch included (before, only
  Couchfin followed; other apps kept playing where they started). The limiter, the output
  choice in Settings and the volume keys work as before. `tv-audio-mode alsa` switches back
- **Bluetooth speakers stay connected**: the Raspberry Pi setup keeps a speaker's audio stream
  open for 5 minutes after the last sound. Closing it between interface sounds made some
  speakers (Logitech X50) refuse the reopen, and the connection dropped within a minute
- **Batteries**: connected speakers and controllers show their charge next to the clock, and
  Couchfin says when one runs low: at 35% to charge it when you finish, at 20% that it is low
- **Any sound card, plugged in and used**: the Raspberry Pi audio helper lists USB sound
  cards and headsets and add-on boards as well as the jack, HDMI and Bluetooth. Automatic
  switches to whatever was connected last, sets a new card's own volume once, the first time
  it is seen (USB cards often start at -20 dB, and at full volume many distort on loud music,
  so it starts at -12 dB; a level tuned by hand is kept), keeps a headset mic's playback off, so it can't hiss or howl
  through the speaker, and Couchfin says where the sound went
- **Game controllers**: Settings → Bluetooth finds and pairs Bluetooth gamepads (Low Energy
  ones such as newer Xbox pads too), with their own icon. Any pad, wired or Bluetooth, works
  as a remote in Couchfin (D-pad or stick to move, A for OK, B for Back, Home for Home, the
  shoulders to skip), and is handed over untouched to a game or other app in front of
  Couchfin. See docs/bluetooth.md
- **Subtitle size in Settings → Language**, so it can be set before a video starts, not only
  from the control bar while watching. Display's Size is now called **Menu size**
- **Back 30 s and Forward 10 s** as choices for a remote button during a video (Settings →
  Remote)
- **Sign out asks first** (Stay signed in is highlighted), like Forget learned buttons: one
  stray OK no longer signs the TV out
- **The interface in 简体中文, 繁體中文, Bahasa Melayu and 日本語** (Settings → Language →
  Interface language; Automatic follows the system's language). Menus, settings, the player's
  control bar and messages are translated; titles and descriptions come from your Jellyfin
  server in its own metadata language. Translations are gettext `.po` files in `lang/`, shared
  by the Slint interface and the Rust code, so a new language is one file; see CONTRIBUTING.md
- **Match frame rate** (Settings → Playback, off by default): while a video plays, the TV
  switches to a refresh rate that shows every frame evenly (25 fps at 50 Hz; 23.976 fps at
  23.976 Hz, or 59.94 Hz when the TV has no 24 Hz mode), and back when it ends. The resolution
  stays as it is. Needs the sway compositor, as on the Raspberry Pi kiosk
- **Find subtitles online while watching**: the control bar's **Aa** panel has a new row,
  Find subtitles online, and a video with no subtitles at all offers it straight away. Results
  come from the subtitle plugins on your Jellyfin server (such as OpenSubtitles), in your first
  two subtitle languages, files made for this exact video first. OK downloads one to the server,
  where it stays with the video, and switches it on
- **Settings → Language**: the subtitle and audio a video starts with, a second choice for
  each, and the top line of the second subtitle, without editing `config.json`. 简体中文 and
  繁體中文 are told apart by the track's language code, title or file name (`chs`, `cht`,
  `简体`, `Traditional`, `.sc.ass`…); 中文 (any) takes either. The `zh-Hans` and `zh-Hant`
  entries in `config.json` now mean that script only
- **Which version?** A title with several versions (a 4K and a 1080p file, a director's cut)
  asks which one to play, each named with its resolution, codec, HDR and size. Before, the
  first one always played
- **Audio delay**, for sound that doesn't match the lips (Bluetooth speakers play late): under
  the control bar's Sound button in 25 ms steps while watching, or Settings → Sound → Audio
  delay. Kept for each sound output separately, so the speaker's delay doesn't follow you
  back to the TV
- **Update from Settings.** Couchfin looks for a new release once a day; Home says once when
  one is out, and Settings → About → Version installs it with OK, then restarts Couchfin. The
  install is done by `couchfin-update`, a small service that takes no input: it fetches the
  newest release itself and checks it against its `.sha256`. A polkit rule lets the person at
  the screen start it. The `.deb` sets it all up; hand installs in `/usr/local/bin` need three
  commands (README). Releases now carry a `.sha256` for every file

### Changed

- **Releases** check that the tag matches the version and that the tests pass before
  publishing, publish once, and ship `THIRD-PARTY-LICENSES.html` with every crate's licence
- **Release binaries are distributed under the GPLv3** as a whole, because they include the
  Slint toolkit under that licence; Couchfin's own source stays MIT or Apache-2.0

- **Clearer Settings words**, from a review by first-time users: a subtitle chosen by a word in
  its name shows as *Name has “study”* (was *Tagged*); Bluetooth's button is *Find speakers or
  headphones*; Set up remote says *Not set up* and what it is for; Restart or turn off says to
  unplug the box when even the remote doesn't respond
- **Settings buttons look like buttons.** Rows that do something now (Preview screensaver, Set
  up remote, Find speakers, Sign out, Restart or turn off, Version) are outlined, with an icon,
  and sit a little apart from the settings above them.
- **Icons on the Settings categories**, and on the Remote page a *During a video* section with
  Up, Down, Left, Right and OK, each with its remote key.
- **An icon on every Settings row**, not only Bluetooth's.
- **Settings → Language is in sections**: *Subtitles* and *Audio*, each with *First choice* and
  *If not available* (instead of two rows both called "Then").
- **The Settings categories wrap around**: ▼ on About goes to Playback, ▲ on Playback to About.
- **Japanese uses kanji where Japanese menus do**: 音声 (Sound), 機器 (device), 入/切 (On/Off),
  初期化 (Reset), 夜間モード, 声の強調 and more, so the categories and their pages agree. The
  player's track button is now "Audio track" (音声切替), apart from Sound.
- **Subtitle preferences written by hand** in `config.json` (a file tag such as `study` in
  `ep.study.ja.ass`, or a word in the track title such as `中英`) show in Settings as
  *Name has “study”*, so they are not taken for a language. Subtitle labels' tags (Study, Forced,
  Signs, Bilingual…) are translated too.
- **Chinese and Japanese each get their own font.** Simplified and Traditional Chinese were
  drawn in the Japanese variant of Noto Sans CJK, whose characters differ in many small ways.
  The interface and the player's control bar now use Noto Sans CJK SC, TC or JP for the
  interface language, and plain-text subtitles (SRT, WebVTT) use the one for the track's language.
- **Malay uses everyday tech words** the way Malaysian apps do: remote, speaker, volume,
  delay, screensaver and TV box instead of alat kawalan jauh, pembesar suara, kelantangan…
### Fixed

- **Your sign-in no longer reaches the player's log.** The access token went to mpv inside the
  video and subtitle addresses, and mpv wrote them to `mpv.log` when a file failed to open;
  it now travels as a header, and the log is readable only by you
- **A dropped connection no longer marks an episode watched** or starts the next one: mpv
  reports a broken stream as the end of the file, so only an end near the real end counts
- **A video that can't be played says why**, instead of going back to the menus without a word
- **A settings file with a mistake in it is kept** as `config.json.bad-…`, not replaced by a
  fresh one, and Couchfin says so
- **Signing in with a password** no longer brings back sign-ins from a previous server
- **Quick Connect keeps its code** through a short Wi-Fi drop
- **Updates**: a stable version is no longer offered test versions, and beta.10 counts as newer
  than beta.9. Updates wait for another apt run to finish instead of failing
- **Volume keys**: Up stops at 100%, so it never adds gain after the limiter, and no longer
  turns down a volume someone set higher
- **Interface sounds let go of the speaker** after a quiet minute, so a Bluetooth speaker or the
  TV's audio can sleep
- **Big libraries**: posters no longer all load again from time to time while scrolling
- **Raspberry Pi sound setup**: a USB sound card's own level is really left alone now (the rule
  matched the wrong thing, and loud music distorted again); a missing limiter plugin no longer
  stops all sound; a stuck Bluetooth service can't freeze the output helper; Bluetooth speakers
  work even when nobody is logged in on the TV; users other than `pi` work; Settings shows the
  output the sound really went to; boards without a "Headphones" card (Raspberry Pi 5) work in
  the ALSA setup
- The restart and power-off rule allows members of the `couchfin` group, not only a user
  named `pi`

- **A new sound output is used at once**: choosing a Bluetooth speaker (or one connecting
  under Automatic) moved only the next video's sound; the interface sounds stayed on the old
  output until Couchfin restarted. Now the interface sounds and a playing video follow within
  a couple of seconds
- **Long choice lists show ▲ ▼** when some choices are out of view, so the subtitle languages
  above a choice near the end are no longer missed
- **Settings rows no longer slide over the page title and clock** when a long page scrolls
- **Long values are no longer cut short** (Sound output's "Speakers (3.5 mm jack)"): a value
  may use the room its label leaves
- **The screen froze for about half a minute after the first key press** following a start. The
  first interface sound opened the audio device on the interface thread, and on a Raspberry Pi
  that takes ALSA around 35 seconds. Sounds now play on their own thread, which opens the device
  in the background at start-up.
- **mpv's logo flashed up when a video opened** ("Drop files or URLs to play here"). The player
  window opens before the file loads; it is now black until the picture starts.
- **The last Settings row was cut off** when the list scrolled (Settings → Remote → Forget
  learned buttons): scrolling now leaves room for the whole row.
- **Untranslated choices** in Settings → Sound → Video sound (Off, Night mode, Clear voices) and
  in the remote's key actions. A test now checks every row, value and choice in Settings, in
  every language.
- **Untranslated English** on the power menu ("Restart it when something is stuck…") and in
  the update progress ("Downloading…", "Installing…", "… is installed"), and the sound
  outputs' names ("Speakers (3.5 mm jack)", "TV over HDMI").

## [0.8.0] - 2026-12-20

### Added

- **Bluetooth speakers and headphones** in Settings → Bluetooth: switch Bluetooth on, find
  speakers in pairing mode, pair and connect, disconnect or forget them, all with the remote.
  Couchfin talks to BlueZ, so it works on any Linux distribution; PipeWire then sends the
  sound to the speaker by itself, and boxes with plain ALSA get `tv-audio-follow` and an ALSA
  template with a limiter (contrib/raspberry-pi/bluetooth, [docs/bluetooth.md](docs/bluetooth.md)).
  Speakers are listed under My devices with a picture of what they are (speaker, headphones,
  earbuds, soundbar, car), whether they play, and their battery; long lists scroll
- **Sound output** in Settings → Sound: the 3.5 mm jack, the TV over HDMI, a Bluetooth speaker,
  or Automatic (a Bluetooth speaker while one is connected). A connected speaker also offers
  "Play the sound here". Shown on boxes with the `tv-audio-follow` helper, for every app on
  the box
- **Restart or turn off** the box from Settings → About
  ([#2](https://github.com/chengkangzai/couchfin/issues/2)). The commands are the `reboot` and
  `poweroff` hooks (default `systemctl reboot` and `systemctl poweroff`). The remote's power
  button is left to the system (on a TV box, typically the TV on or off over HDMI-CEC)

## [0.7.0] - 2026-12-17

### Added

- **Control Couchfin from the Jellyfin apps.** Couchfin now shows up as a player in the
  official Jellyfin apps (phone, tablet, web): pick it with the cast button to play a title on
  the TV (from where you choose), then pause, seek, skip, stop and change the volume from the
  phone. In the menus the app's arrows, OK, Back and Home move around Couchfin like the remote,
  and text typed on the phone opens Search with it. Messages sent from the Jellyfin dashboard
  appear on the TV. The sign-in, PIN and profile screens stay with whoever is at the TV
- [Troubleshooting and FAQ](docs/troubleshooting.md), and README screenshots of the player,
  Sound panel, subtitle picker, movie page and Settings

### Changed

- The subtitle picker (Bottom / Top columns, with the second subtitle on) is now a
  see-through panel over the right half of the picture, top to bottom, and the control bar
  steps aside while it's open, so you can watch the subtitles change as you pick. It shows up
  to 11 tracks and scrolls for more

### Fixed

- The bottom subtitle line no longer sits on the control bar's buttons: it moves up while
  the bar is open and goes back when it closes (your chosen height is kept)
- With many subtitle tracks the picker went off the top of the screen, hiding its title, the
  Bottom / Top headings and the first tracks

## [0.6.0] - 2026-12-15

### Added

- **Video sound** in Settings → Sound and in the control bar's new **Sound** panel:
  **Night mode** evens out the volume (quiet speech comes up, explosions and music come
  down) and **Clear voices** lifts the dialogue (the centre channel of surround tracks, the
  middle of stereo ones) over music and effects. Light enough for a Raspberry Pi 4 (mpv
  audio filters: `dynaudnorm`, plus a dialogue-first downmix and presence lift for Clear
  voices)
- **Volume boost** up to +20 dB, like Kodi's volume amplification, for quiet speakers or
  quietly mixed videos: Settings → Sound, or the Sound panel in 1 dB steps. A limiter keeps
  loud scenes from crackling
- The Sound panel (OK on the wave icon, like the subtitle **Aa** panel) changes both while
  the video plays, and the choices are kept for the next video

### Changed

- Settings → Remote: **Forget learned buttons** moved to the bottom under its own **Reset**
  heading, in red, and asks first (**Keep them** is highlighted). It used to forget every
  learned button at once on OK. With nothing learned it says so and does nothing

## [0.5.0] - 2026-12-04

### Added

- `.deb` packages for `amd64` and `arm64` with every release: Couchfin, the remote helper
  (enabled), an app menu entry and the icon, pulling in mpv. Installs on Debian 12,
  Ubuntu 24.04, Raspberry Pi OS (bookworm) and newer
- Sign in on screen: **Sign in with a password** (user name and password, with an on-screen
  keyboard or a real one) and **Change server** under the Quick Connect code. When no server
  answers on the network, Couchfin asks for its address instead of pointing at the terminal
- Mouse support for PCs and laptops: click a card, row or button to open it, right-click to go
  back, scroll with the wheel. F11 switches between a window and full screen
- Settings → Remote: a drawn remote asks you to press each button once, and buttons that
  reach Couchfin as something else (Select for OK, Android Back, Homepage, Menu, media keys)
  are turned into the keys Couchfin and mpv understand. Needs the new `couchfin-remote`
  helper (contrib/couchfin-remote.service), which changes buttons only while Couchfin is
  open. The playback button choices moved from Playback to this category
- `COUCHFIN_LOG_KEYS=1` prints every key Couchfin receives, to see what a remote sends
- Up next: when an episode's end credits start (or 30 s before the end, without credit
  markers), a card counts down to the next episode, with Play now and Cancel. Settings →
  Playback has switches for the card and for autoplay
- A show remembers the subtitle you switch to while watching (or turning subtitles off) and
  starts its next episodes with it, even when their tracks are in another order
- Hooks: shell commands run when a video starts, when the screensaver starts and when it
  ends (`"hooks"` in the config), for example to wake the TV over HDMI-CEC
- A menu for every title (the Menu key, OK on an episode, or "Show options" on a show's
  page): play or resume, start over, Favourites, mark watched or unwatched, go to the series,
  remove from Continue Watching or from History. Removing a half-watched title forgets its
  resume point on the server; a show's next episode is hidden on this device (Jellyfin can't
  hide Next Up episodes); a title taken off History stays marked as watched
- Favourites: a heart on favourite posters and a Favourites row on Home
- Movie page: cast & crew (OK opens everything with that person), More like this, and a
  Trailer button (trailer files on the server, or YouTube trailers through yt-dlp)
- Library Filter menu: not watched, in progress, watched, favourites, or a genre
- Skip intro / recap / preview / credits from Jellyfin media segments (10.10+, for example
  with the Intro Skipper plugin). During the credits the button plays the next episode
- Control bar timeline: ▲ from the buttons, ◀ ▶ to move (faster while held), OK to jump; shows
  Jellyfin's trickplay preview pictures when the server has them
- Control bar "Aa" panel: subtitle size, height and timing. Size and height are saved
  (`subScale`, `subPos`)
- Server conversion: Jellyfin converts videos the device can't play smoothly to H.264 (HLS).
  On a Raspberry Pi that is RealVideo and AV1 above 720p (10-bit H.264 plays well enough
  without it, and a conversion takes a while to start on a NAS without a GPU). Settings →
  Playback → Server conversion: Automatic, Always, Never. The conversion is stopped when you
  stop watching
- Screensaver: backdrops of random titles with the clock (Settings → Display; off, or after
  5–30 minutes; 10 by default), or a Night clock (Settings → Display → Screensaver style):
  a dim clock and date on black that moves every minute so nothing burns in, dimmer from
  10 pm to 6 am, and needs no server. Settings → Display → Preview screensaver shows it at once (without
  running the screensaver hooks, so the TV isn't put to sleep)
- Second subtitle: Settings → Playback → Second subtitle (on / off). While watching, the
  subtitle menu (▲) lists every track with a Bottom and a Top column: any track can go on
  either line, whatever its language, and each show remembers its pair.
  `secondarySubtitlePrefs` in config.json picks the top line for a show's first episode, as an ordered list
- Profiles (Settings → Account → Profiles, off by default): every sign-in is remembered (each
  as its own device, so they stay signed in), and a profile button on Home opens "Who's
  watching?" to switch between them without signing in again, or add one with Quick Connect.
  A profile can have a 4-digit PIN, asked before anyone switches to it (kept on the TV only)

- Library views: Grid, List (poster, details, description) and Showcase (the focused
  title's backdrop fills the screen with its details, over rows of posters). Switch with the
  View buttons (Up from the top row); the choice is remembered per library and for History
- Image cache on disk (`~/.cache/couchfin/images`, 400 MB cap, least recently used removed
  first). Image URLs carry Jellyfin's image tag, so a changed picture is fetched again
- Posters are requested at 280×420 (was 168×252) so they stay sharp at larger sizes
- Library header: Search button plus Sort ▾ and View ▾ dropdown menus, each sized to its label
- Settings: ◀ ▶ only move between the panels; OK flips On/Off switches or opens a list of
  choices (▲ ▼ to choose, OK to pick, Back to cancel), so browsing can't change a value
- A stronger focus border: a blue halo outside and a white line inside the picture
- The header no longer shows the Jellyfin user name next to the clock (it is in Settings → Account)
- Showcase view is now Netflix-style: banner over the focused title's backdrop, and rows of
  16:9 cards (Continue watching, Newly added, Top rated, Not watched yet, genres, all titles)
- Library sorting (A–Z, newly added, year, rating), remembered per library. A–Z orders
  Chinese by pinyin among Latin titles, then Korean (ㄱ–ㅎ), Japanese kana (あ–わ); digits go
  under #. An A–Z rail (Right at the end of a row) jumps to a letter
- Search inside a library: instant, and matches pinyin / romanised titles and initials
- List view posters are bigger
- Settings → Display → Size (Standard / Large / Extra large) scales text and posters for
  small TVs or far-away couches; library grids and showcase rows fit as many columns as the
  size allows and stretch posters to fill the row
- Pictures on the Apps row: an `icon` per app (file or installed icon name), found
  automatically by app name when unset, with a coloured name tile as the fallback

### Fixed

- A slow server no longer keeps the screen black for up to 20 s after a video, nor holds
  up the player's controls while it starts
- Subtitles going away as a video stops are no longer remembered as "subtitles off"
- mpv's log really holds its warnings now (mpv prints them on standard output, which was
  thrown away)
- With Quick Connect switched off on the server, the sign-in screen no longer asks for a new
  code over and over; it says so and offers the password sign-in
- A remote's single play/pause button now pauses as well as plays (it reaches mpv as
  "Play", which only resumed)
- A video that stops on its own now says why: mpv's warnings and errors go to its log (it
  ran fully silent before), the log moved to `~/.local/state/couchfin/` so a reboot doesn't
  wipe it, the previous video's log is kept as `mpv.log.1`, and Couchfin notes how each
  video ended

## [0.4.0] - 2026-12-02

### Added

- Home screen banner: the focused item's backdrop, title, year, running time, rating, genres
  and description. The backdrop loads once focus rests, so fast scrolling stays smooth
- Movie page: backdrop, poster, details, description; Play / Resume / Start over and
  Mark watched / unwatched

### Changed

- Control bar buttons are icons (drawn as shapes, no font needed); the focused one is named
  underneath

### Fixed

From a code review by Codex:

- The access token no longer appears on mpv's command line (visible to other local users):
  mpv starts idle and gets the stream over its private IPC socket
- mpv's socket, input.conf, control-bar script and log live in a private per-user folder
  (`$XDG_RUNTIME_DIR/couchfin`), not in shared `/tmp`
- `config.json` (it holds the token) is created owner-only
- Changing `--server` forgets the old sign-in instead of sending its token to the new server
- mpv could fire `file-loaded` before Couchfin connected, skipping subtitles and track choice
- A failed IPC write no longer skips the stop report and clean-up
- Slow replies can no longer replace a page you've already left (home, library, series,
  history, search, movie page)
- Crashes: Left from lower search results, OK with no search results, OK on an empty row
- External subtitles are matched by file, not by title (an embedded track can share a title)
- Images that failed to load are retried on the next visit
- The home banner could stay blank after coming back to the home screen
- Movies opened from a library now show their description and genres
- Shows with many seasons: the season list scrolls
- Library grids no longer copy the whole library on every key press
- Continue Watching compares dates as instants (Jellyfin varies the fraction digits)
- Titles with `{` or `\` show correctly in the control bar
- Raspberry Pi mpv settings only apply on a Raspberry Pi under Wayland; other Linux machines
  get mpv's defaults (fixes playback under X11)
- Removed an `INFO` key binding mpv doesn't know (it logged "Unknown key" on every start)
- History page (header button): everything you've played, newest first, marked
  "Today", "Yesterday" or the date

### Changed

- "Continue Watching" now also holds the next episode of each show, ordered by when you last
  watched it, one card per show. The separate "Next Up" row is gone
- Episodes in poster-shaped slots (search, history) show the show's poster

## [0.3.0] - 2026-12-02

### Added

- Control bar during playback (OK or Menu): title, progress, « 10 s, play/pause, 30 s »,
  subtitles, audio, next episode, stop. Hides after 6 seconds unless paused
- Remote buttons during playback are configurable (`playerKeys`, Settings → Playback):
  control bar, subtitle/audio menus, cycle tracks, volume, seek, play/pause, chapters
- Settings page in the style of Kodi: categories on the left, options on the right
- Interface sounds for move, select and back, synthesised in code; on/off and volume in Settings
- "Search" and "Settings" buttons in the home screen header (↑ from the top row)
- Optional "Apps" row on the home screen (`apps` in config.json): launch other programs,
  for example to hand the TV over to Kodi or a YouTube app in a kiosk setup

## [0.2.0] - 2026-12-02

### Added

- Search: on-screen keyboard for the remote, results as you type. Open it with ↑ on the
  top row of the home screen, or by typing a letter on a keyboard
- Subtitle and audio menus during playback (↑ / ↓), using mpv's track menu in a TV-sized font
- The next episode plays by itself after a 10-second countdown; any key stops it
- `COUCHFIN_KEYS` replays key presses at start-up, for scripted UI tests and screenshots

### Changed

- Subtitle names: "study" becomes "Study · 日本語"; numbers are only added when two names clash

## [0.1.0] - 2026-12-02

First public release.

### Added

- Home screen with Continue Watching, Next Up, libraries and the latest items per library
- Library grid and series page (seasons and episodes)
- Resume / start over, and next episode when one ends
- Playback in mpv with per-codec hardware decoding choices for the Raspberry Pi
- Switch subtitles (↑) and audio (↓) while the video plays, with readable track names
- Subtitle and audio preferences from the Jellyfin profile or `config.json`
- Server discovery on the local network, Quick Connect, and `--user` password sign-in
- Progress reporting to Jellyfin

[Unreleased]: https://github.com/chengkangzai/couchfin/compare/v1.0.0...HEAD
[1.0.0]: https://github.com/chengkangzai/couchfin/compare/v0.8.0...v1.0.0
[0.8.0]: https://github.com/chengkangzai/couchfin/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/chengkangzai/couchfin/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/chengkangzai/couchfin/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/chengkangzai/couchfin/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/chengkangzai/couchfin/releases/tag/v0.4.0
[0.3.0]: https://github.com/chengkangzai/couchfin/releases/tag/v0.3.0
[0.2.0]: https://github.com/chengkangzai/couchfin/releases/tag/v0.2.0
[0.1.0]: https://github.com/chengkangzai/couchfin/releases/tag/v0.1.0
