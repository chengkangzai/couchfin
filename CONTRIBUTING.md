# Contributing to Couchfin

Thanks for helping! Couchfin is small, so every bug report, idea and pull request counts.

## Reporting a bug

Open an [issue](https://github.com/chengkangzai/couchfin/issues/new/choose) and include:

- your device (for example "Raspberry Pi 4, Raspberry Pi OS bookworm, sway 1.7") and Jellyfin server version
- what you did, what you expected, and what happened
- the output of `couchfin` in a terminal, and mpv's log (`~/.local/state/couchfin/mpv.log`, or `$XDG_STATE_HOME/couchfin/mpv.log`; the previous video's is `mpv.log.1`) for playback problems. Couchfin's own output says how each video ended (`[player] stopped …`, `reached the end …`, `couldn't play the file …`)
- for playback problems: the video codec, resolution and bit depth (Jellyfin → the item → Media info)

## Development

You need Rust 1.88+, mpv, and on Linux the fontconfig and xkbcommon headers
(`sudo apt install libfontconfig-dev libxkbcommon-dev libasound2-dev`).

```sh
cargo run -- --server https://demo.jellyfin.org/stable --user demo   # password: empty (press Enter)
```

The public Jellyfin demo server is handy for UI work. In a desktop window, the arrow keys,
Enter and Esc stand in for the remote. To script a flow (for a screenshot or a bug report),
set `COUCHFIN_KEYS`, for example `COUCHFIN_KEYS="wait:2000 up ok char:p char:i"`.

Before opening a pull request:

```sh
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test
```

CI runs the same checks on Linux (x86_64 and aarch64) and macOS.

### Tests

**A bug fix starts with a test that fails without the fix.** Two kinds of test cover most of
the app:

- **Plain functions** (track choice, filters, the PIN pad, conversion rules): call them
  directly, like the tests at the bottom of `src/player.rs`.
- **The app itself, driven by the remote**: tests at the bottom of `src/main.rs` build the
  real `App` on Slint's headless testing backend and press keys, then check the page state:

  ```rust
  let mut a = app(cfg(true));                       // signed in, profiles on
  keys(&mut a, "up right right right ok left ok");  // open "Who's watching?", pick kodi
  assert!(a.pin.is_some());                         // its PIN is asked first
  ```

  Nothing is fetched in tests: `spawn` has no runtime there, so set up the page you need
  (`show_home`, `Page::Grid { … }`) and call what a server reply would trigger (for example
  `patch_item`) yourself. Tests never write the config file.

### Where things live

| Path | What |
|---|---|
| `src/api.rs` | Jellyfin HTTP client: sign-in, browsing, playback info, progress reports |
| `src/main.rs` | App state, navigation between pages, image loading and caching |
| `src/player.rs` | mpv process and JSON IPC, subtitle/audio track choice |
| `ui/app.slint` | The UI. It is laid out for 1280×720 and scaled to the screen |
| `assets/mpv-input.conf` | Remote buttons during playback |
| `lang/` | Interface translations (gettext `.po`), see below |

### Translations

The interface's sentences are in `lang/<locale>/LC_MESSAGES/couchfin.po`, one file per
language (`fr`, `zh_CN`, `zh_TW`, `ms`, `ja`). The same file serves the Slint interface
(`@tr()`), the Rust code (`tr()` / `trf()` in `src/i18n.rs`) and the player's control bar
(`T()` in `assets/couchfin.lua`).

- **Fix or finish a translation:** edit its `msgstr` lines in any text editor or Poedit. Keep
  `{name}` and `{}` placeholders, symbols such as ▲ ▼ ◀ ▶ and the key name `OK` as they are;
  a TV is read from across the room, so keep sentences about as short as the English.
- **Add a language:** copy `lang/couchfin.pot` to `lang/<locale>/LC_MESSAGES/couchfin.po` (or
  put an empty file there and run `contrib/i18n-extract.py`: it writes every `msgid` for you),
  add the language to `CATALOGS` and `LANGUAGES` in `src/i18n.rs`, give it a line in `resolve()`
  so a system locale (`LANG=fr_FR.UTF-8`) finds it, and translate every sentence.
- **Changed or added an English sentence in the code?** Run `python3 contrib/i18n-extract.py`:
  it updates every `.po` file (keeping existing translations) and CI checks that it was run.
  English kept in a table and translated later is marked `n_!("…")` in Rust and `N_("…")` in
  Lua so the script finds it.
- **Two tests guard this** (`src/i18n/audit.rs`): every sentence must be translated in every
  language, and no English sentence may reach the screen without `tr()`, `@tr()` or `T()`.
  Text that is never shown or must stay English (a language's own name, a server key) goes in
  the test's `ALLOWED` list with the reason.
- **Japanese:** prefer kanji where a natural word exists (音声, 機器, 初期化, 入/切), and keep the
  usual loanwords where it does not (リモコン, ボタン, ダウンロード).
- **Malay:** use the word Malaysians say in TV and phone apps. Keep the everyday English for
  tech words (remote, speaker, volume, delay, screensaver, headphone, TV box) and standard
  Malay where apps use it (Tetapan, Sari kata, Langkau, Pelayan, Log masuk, Muat turun).
- **French:** address the viewer as *vous* (a TV is shared). Keep the button names in English
  (`OK`, `Back`, `Home`, `Menu`, `Pause`) and the names `Quick Connect` and `couchfin-remote`,
  and put a space before `:` `;` `!` `?`. The words used here: sous-titre, télécommande, barre
  de commandes, boîtier TV, favoris, Réglages, bibliothèque, économiseur d'écran.

### Guidelines

- **Everything must work with arrow keys, OK and Back.** Mouse and keyboard are bonuses.
- **Keep it fast on a Raspberry Pi 4.** Load only what is on screen, request images at the
  size they are drawn, and never block the UI thread on the network.
- Keep pull requests focused. For a big change, open an issue first so we can agree on the
  approach.
- If you change a measured claim (fps, CPU, dropped frames), say what hardware and file you
  measured with.

## License

By contributing, you agree that your contributions are dual-licensed under the MIT and
Apache-2.0 licenses, like the rest of the project.
