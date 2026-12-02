# Contributing to Couchfin

Thanks for helping! Couchfin is small, so every bug report, idea and pull request counts.

## Reporting a bug

Open an [issue](https://github.com/chengkangzai/couchfin/issues/new/choose) and include:

- your device (for example "Raspberry Pi 4, Raspberry Pi OS bookworm, sway 1.7") and Jellyfin server version
- what you did, what you expected, and what happened
- the output of `couchfin` in a terminal, and mpv's log (`$XDG_RUNTIME_DIR/couchfin/mpv.log`, usually `/run/user/1000/couchfin/mpv.log`; on macOS `~/.cache/couchfin/run/mpv.log`) for playback problems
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

### Where things live

| Path | What |
|---|---|
| `src/api.rs` | Jellyfin HTTP client: sign-in, browsing, playback info, progress reports |
| `src/main.rs` | App state, navigation between pages, image loading and caching |
| `src/player.rs` | mpv process and JSON IPC, subtitle/audio track choice |
| `ui/app.slint` | The UI. It is laid out for 1280×720 and scaled to the screen |
| `assets/mpv-input.conf` | Remote buttons during playback |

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
