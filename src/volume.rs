//! The box's own volume, for the remote's volume keys.
//!
//! A desktop shows its own volume bar, but a TV box running only Couchfin (the sway kiosk)
//! has none, so Couchfin changes the volume itself and shows it: its own bar over the menus,
//! or mpv's on-screen text over a video. The keys reach Couchfin through the kiosk's
//! compositor, which runs `couchfin --volume up|down|mute`; that hands the key to the running
//! Couchfin over a socket (see [`listen`]), or just changes the volume when Couchfin isn't
//! running.
//!
//! Two ways to change it, whichever the box has: PipeWire's `wpctl` (the default speaker), or
//! ALSA's `amixer` on the first of a few usual controls. Settings → config.json
//! `volumeControl` names another ALSA control.

use std::process::Command;
use std::sync::{Mutex, OnceLock};

/// How much one press changes the volume, in percent.
pub const STEP: i32 = 5;

#[derive(Clone, Debug, PartialEq)]
pub enum Backend {
    Wpctl,
    /// an ALSA control on the default card
    Amixer(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Level {
    /// 0–100 (PipeWire allows up to 150; shown as is)
    pub percent: u8,
    pub muted: bool,
}

/// ALSA controls tried in order. "Boost" is the Raspberry Pi kiosk's own volume, the one
/// every output goes through (contrib/raspberry-pi/bluetooth/asound.conf.in).
const CONTROLS: &[&str] = &["Master", "Boost", "PCM", "Speaker", "Headphone"];

static BACKEND: OnceLock<Option<Backend>> = OnceLock::new();
/// A control without a mute switch (a softvol one) is muted by turning it to 0; this is the
/// level it comes back to.
static UNMUTE_TO: Mutex<Option<u8>> = Mutex::new(None);

fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Which way this box changes its volume (asked once). `control` is config's `volumeControl`.
pub fn backend(control: &str) -> Option<Backend> {
    BACKEND
        .get_or_init(|| {
            if !control.is_empty() {
                return Some(Backend::Amixer(control.to_string()));
            }
            if run("wpctl", &["get-volume", "@DEFAULT_AUDIO_SINK@"]).is_some() {
                return Some(Backend::Wpctl);
            }
            CONTROLS
                .iter()
                .find(|c| run("amixer", &["sget", c]).is_some_and(|o| parse_amixer(&o).is_some()))
                .map(|c| Backend::Amixer((*c).to_string()))
        })
        .clone()
}

/// `wpctl get-volume`: "Volume: 0.45" or "Volume: 0.45 [MUTED]".
pub fn parse_wpctl(s: &str) -> Option<Level> {
    let v: f32 = s.split_whitespace().nth(1)?.parse().ok()?;
    Some(Level { percent: (v * 100.0).round().clamp(0.0, 255.0) as u8, muted: s.contains("[MUTED]") })
}

/// `amixer sget X`: the first channel's "[NN%]", and "[off]" when its switch is off. A softvol
/// control's level lines don't say "Playback" ("Front Left: 185 [73%] [-14.00dB]").
pub fn parse_amixer(s: &str) -> Option<Level> {
    let line = s.lines().find(|l| l.contains(':') && l.contains("%]"))?;
    let pct = line.split('[').nth(1)?.split('%').next()?.trim().parse().ok()?;
    Some(Level { percent: pct, muted: line.contains("[off]") })
}

pub fn get(b: &Backend) -> Option<Level> {
    let lv = match b {
        Backend::Wpctl => parse_wpctl(&run("wpctl", &["get-volume", "@DEFAULT_AUDIO_SINK@"])?),
        Backend::Amixer(c) => parse_amixer(&run("amixer", &["-M", "sget", c])?),
    }?;
    // a softvol control muted by turning it down
    let soft_muted = matches!(b, Backend::Amixer(_)) && UNMUTE_TO.lock().ok()?.is_some();
    Some(Level { muted: lv.muted || soft_muted, ..lv })
}

/// One press: "up", "down" or "mute". Up while muted unmutes, as on a TV.
pub fn press(b: &Backend, key: &str) -> Option<Level> {
    let now = get(b)?;
    match (b, key) {
        (_, "up" | "down") if now.muted => toggle_mute(b, now),
        (_, "up" | "down") => {
            // to a round number: 68 goes up to 75 and down to 65, then on in steps of 5
            let to = step(now.percent, key == "up", max_percent(b));
            match b {
                Backend::Wpctl => run("wpctl", &["set-volume", "@DEFAULT_AUDIO_SINK@", &format!("{to}%")]),
                Backend::Amixer(c) => run("amixer", &["-q", "-M", "sset", c, &format!("{to}%")]),
            }?;
            // the mixer may store a hair off (255 steps); show the round number that was asked for
            return Some(Level { percent: to, muted: false });
        }
        (_, "mute") => toggle_mute(b, now),
        _ => None,
    }?;
    get(b)
}

/// The loudest a press goes: 100%. PipeWire allows up to 150%, but past 100% it adds gain after
/// the limiter, and loud music clips (Settings → Sound → Volume boost is the clean way louder).
pub fn max_percent(_: &Backend) -> u8 {
    100
}

/// The next round level from `p`, up or down: the nearest multiple of [`STEP`] first. Up never
/// goes past `max`, and never lowers a level that is already above it.
pub fn step(p: u8, up: bool, max: u8) -> u8 {
    let (p, max) = (i32::from(p), i32::from(max));
    let snapped = (p + STEP / 2) / STEP * STEP;
    let to = match (up, snapped.cmp(&p)) {
        (true, std::cmp::Ordering::Greater) | (false, std::cmp::Ordering::Less) => snapped,
        (true, _) => snapped + STEP,
        (false, _) => snapped - STEP,
    };
    let to = if up { to.min(max).max(p) } else { to };
    to.clamp(0, 255) as u8
}

fn toggle_mute(b: &Backend, now: Level) -> Option<()> {
    match b {
        Backend::Wpctl => run("wpctl", &["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]).map(|_| ()),
        Backend::Amixer(c) => {
            // a control with a switch
            if run("amixer", &["-q", "sset", c, "toggle"]).is_some() && get_switch(c) {
                return Some(());
            }
            let mut back = UNMUTE_TO.lock().ok()?;
            let to = match back.take() {
                Some(p) => p,
                None => {
                    *back = Some(now.percent.max(STEP as u8));
                    0
                }
            };
            run("amixer", &["-q", "-M", "sset", c, &format!("{to}%")]).map(|_| ())
        }
    }
}

/// Whether the control has a mute switch that `toggle` just used.
fn get_switch(c: &str) -> bool {
    run("amixer", &["sget", c]).is_some_and(|o| o.contains("[on]") || o.contains("[off]"))
}

/// The bar drawn as text, for mpv's on-screen display: "▮▮▮▮▮▯▯▯▯▯".
pub fn bar(percent: u8) -> String {
    let n = (usize::from(percent.min(100)) + 5) / 10;
    format!("{}{}", "▮".repeat(n), "▯".repeat(10 - n))
}

// ------------------------------------------------------------------------------------------
// `couchfin --volume …` → the running Couchfin

/// The socket a running Couchfin listens on, for `--volume`: in `$XDG_RUNTIME_DIR`, else in a
/// private folder of the user's own (never a shared /tmp, where anyone could take the name).
pub fn sock_path() -> std::path::PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(d) if !d.is_empty() => std::path::PathBuf::from(d).join("couchfin.sock"),
        _ => {
            let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| ".".into()));
            private_dir(&home.join(".cache/couchfin/run")).join("couchfin.sock")
        }
    }
}

/// Creates `dir` if needed and makes it the owner's only (0700).
fn private_dir(dir: &std::path::Path) -> std::path::PathBuf {
    let _ = std::fs::create_dir_all(dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    dir.to_path_buf()
}

/// Hands a key to the running Couchfin. False when none is listening.
#[cfg(unix)]
pub fn send(key: &str) -> bool {
    use std::io::Write;
    std::os::unix::net::UnixStream::connect(sock_path()).and_then(|mut s| writeln!(s, "volume {key}")).is_ok()
}

#[cfg(not(unix))]
pub fn send(_key: &str) -> bool {
    false
}

/// Listens for `--volume` keys and calls `on_key` with "up", "down" or "mute".
#[cfg(unix)]
pub async fn listen(on_key: impl Fn(&'static str) + Send + Sync + 'static) {
    use tokio::io::AsyncBufReadExt;
    let path = sock_path();
    let _ = std::fs::remove_file(&path);
    let Ok(l) = tokio::net::UnixListener::bind(&path) else {
        eprintln!("[volume] can't listen on {}", path.display());
        return;
    };
    let on_key = std::sync::Arc::new(on_key);
    loop {
        let Ok((s, _)) = l.accept().await else { continue };
        let on_key = on_key.clone();
        tokio::spawn(async move {
            let mut lines = tokio::io::BufReader::new(s).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(k) = parse_line(&line) {
                    on_key(k);
                }
            }
        });
    }
}

#[cfg(not(unix))]
pub async fn listen(_on_key: impl Fn(&'static str) + Send + Sync + 'static) {}

pub fn parse_line(line: &str) -> Option<&'static str> {
    match line.trim() {
        "volume up" => Some("up"),
        "volume down" => Some("down"),
        "volume mute" => Some("mute"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_wpctl_and_amixer_print() {
        assert_eq!(parse_wpctl("Volume: 0.45\n"), Some(Level { percent: 45, muted: false }));
        assert_eq!(parse_wpctl("Volume: 0.30 [MUTED]\n"), Some(Level { percent: 30, muted: true }));
        // as the Pi prints its softvol control: no "Playback" on the level lines
        let softvol = "Simple mixer control 'Boost',0\n  Capabilities: volume\n  Playback channels: Front Left - Front Right\n  Capture channels: Front Left - Front Right\n  Limits: 0 - 255\n  Front Left: 185 [73%] [-14.00dB]\n  Front Right: 185 [73%] [-14.00dB]\n";
        assert_eq!(parse_amixer(softvol), Some(Level { percent: 73, muted: false }));
        let usb = "Simple mixer control 'Speaker',0\n  Capabilities: pvolume pswitch pswitch-joined\n  Limits: Playback 0 - 37\n  Mono:\n  Front Left: Playback 17 [46%] [-20.00dB] [on]\n";
        assert_eq!(parse_amixer(usb), Some(Level { percent: 46, muted: false }));
        let master = "Simple mixer control 'Master',0\n  Mono: Playback 40 [62%] [-12.00dB] [off]\n";
        assert_eq!(parse_amixer(master), Some(Level { percent: 62, muted: true }));
        assert_eq!(parse_amixer("nothing here"), None);
    }

    #[test]
    fn presses_land_on_round_numbers() {
        assert_eq!(step(68, true, 100), 70);
        assert_eq!(step(68, false, 100), 65);
        assert_eq!(step(70, true, 100), 75);
        assert_eq!(step(70, false, 100), 65);
        assert_eq!(step(72, true, 100), 75);
        assert_eq!(step(72, false, 100), 70);
        assert_eq!(step(98, true, 100), 100);
        assert_eq!(step(100, true, 100), 100);
        assert_eq!(step(2, false, 100), 0);
        assert_eq!(step(0, false, 100), 0);
    }

    #[test]
    fn up_never_turns_a_boosted_volume_down() {
        // PipeWire above 100%: up goes on up to 150, down comes down
        assert_eq!(step(120, true, 150), 125);
        assert_eq!(step(120, false, 150), 115);
        assert_eq!(step(150, true, 150), 150);
        assert_eq!(step(100, true, 150), 105);
        // set louder elsewhere than a press would go: up leaves it
        assert_eq!(step(160, true, 150), 160);
        assert_eq!(step(120, true, 100), 120);
        assert_eq!(max_percent(&Backend::Wpctl), 100, "no gain past the limiter");
        assert_eq!(max_percent(&Backend::Amixer("Master".into())), 100);
    }

    #[cfg(unix)]
    #[test]
    fn the_private_socket_folder_is_the_owners_only() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("cf-vol-{}/run", std::process::id()));
        let got = private_dir(&d);
        assert_eq!(std::fs::metadata(&got).unwrap().permissions().mode() & 0o777, 0o700);
        std::fs::remove_dir_all(d.parent().unwrap()).unwrap();
    }

    #[test]
    fn the_bar_has_ten_steps_and_only_volume_lines_count() {
        assert_eq!(bar(0), "▯▯▯▯▯▯▯▯▯▯");
        assert_eq!(bar(45), "▮▮▮▮▮▯▯▯▯▯");
        assert_eq!(bar(100), "▮▮▮▮▮▮▮▮▮▮");
        assert_eq!(bar(150), "▮▮▮▮▮▮▮▮▮▮");
        assert_eq!(parse_line("volume up\n"), Some("up"));
        assert_eq!(parse_line("volume mute"), Some("mute"));
        assert_eq!(parse_line("rm -rf /"), None);
    }
}
