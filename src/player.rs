//! mpv as an external fullscreen process, driven over its JSON IPC socket.
//!
//! Video-output choice per codec comes from measurements on the Pi 4 (2026-12-02):
//!   H.264 8-bit  : dmabuf-wayland + v4l2m2m (zero-copy)  -> 0 drops, ~8% CPU
//!   HEVC 8/10    : dmabuf-wayland + drm (stateless)      -> 0-1 drops, ~2% CPU
//!   anything else: wlshm + fast software decode          -> RV40 0 drops; H.264 10-bit ~4 drops/27s
//!   (vo=gpu with any hwdec dropped ~15 fps at 1080p — never use it on the Pi.)

use crate::api::{Jellyfin, Playback, PlayerKeys, SubPick, SubTrack};
use crate::i18n::{tr, trf};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::process::Command;

const INPUT_CONF: &str = include_str!("../assets/mpv-input.conf");
const CONTROLS_LUA: &str = include_str!("../assets/couchfin.lua");

/// A per-user private folder for the mpv socket, input.conf, control-bar script and log:
/// `$XDG_RUNTIME_DIR/couchfin` (Linux) or `~/.cache/couchfin/run`. Never a shared /tmp path,
/// so another local user can't plant a script there or watch the socket.
fn run_dir() -> Result<std::path::PathBuf> {
    let dir = match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(d) if !d.is_empty() => std::path::PathBuf::from(d).join("couchfin"),
        _ => {
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| ".".into())).join(".cache/couchfin/run")
        }
    };
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}

/// Where mpv's log is kept: `$XDG_STATE_HOME/couchfin` or `~/.local/state/couchfin`. Not the
/// runtime folder, which is memory-backed and gone after a reboot — just when it's needed.
fn log_dir() -> std::path::PathBuf {
    let dir = match std::env::var_os("XDG_STATE_HOME") {
        Some(d) if !d.is_empty() => std::path::PathBuf::from(d).join("couchfin"),
        _ => std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| ".".into()))
            .join(".local/state/couchfin"),
    };
    if std::fs::create_dir_all(&dir).is_err() {
        return run_dir().unwrap_or_else(|_| std::env::temp_dir());
    }
    dir
}

/// A new, empty log file, readable by its owner only (it names what was played and from where);
/// the previous video's log is kept as `<name>.1`.
fn fresh_log(dir: &std::path::Path, name: &str) -> Result<std::fs::File> {
    let path = dir.join(name);
    if path.exists() {
        let _ = std::fs::rename(&path, dir.join(format!("{name}.1")));
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let f = opts.open(&path).with_context(|| format!("creating {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // logs written by older versions (0644) are tightened too
        let _ = f.set_permissions(std::fs::Permissions::from_mode(0o600));
        let _ = std::fs::set_permissions(dir.join(format!("{name}.1")), std::fs::Permissions::from_mode(0o600));
    }
    Ok(f)
}

/// Whether mpv's end of the file is the end of the video. mpv also says "eof" when the
/// connection drops mid-file, so that only counts near the end (or when the length is unknown).
fn reached_end(reason: &str, pos: f64, runtime: f64) -> bool {
    reason == "eof" && (runtime <= 0.0 || pos >= runtime * 0.9)
}

/// One line for couchfin.log saying how a video ended (mpv's end-file reason).
fn end_note(reason: &str, file_error: &Value, pos: f64) -> String {
    match reason {
        "eof" => format!("reached the end at {pos:.1}s"),
        "stop" | "quit" => format!("stopped (a key or Couchfin) at {pos:.1}s"),
        "error" => {
            let why = file_error.as_str().unwrap_or("unknown error");
            format!("couldn't play the file ({why}) at {pos:.1}s")
        }
        other => format!("ended ({other}) at {pos:.1}s"),
    }
}

/// Pi-specific mpv video settings only make sense on a Raspberry Pi under Wayland.
fn is_raspberry_pi_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
        && std::fs::read_to_string("/proc/device-tree/model").is_ok_and(|m| m.contains("Raspberry Pi"))
}

/// Whether this device should have the server convert the video, and to how many lines.
/// "auto" converts only what a Raspberry Pi is known not to manage by itself: RealVideo and
/// AV1 above 720p. H.264 (8-bit) and HEVC are decoded in hardware, and 10-bit H.264 in software
/// is mostly smooth at 1080p, so converting those would only add waiting: a software-only
/// NAS took 26 s to start a 1080p conversion and then ran at about 2× real time (2026-12-02).
pub fn conversion(p: &Playback, mode: &str) -> Option<i64> {
    if p.web {
        return None;
    }
    let pi = is_raspberry_pi_wayland();
    let max = if pi { 1080 } else { 2160 };
    match mode {
        "never" => None,
        "always" => Some(max),
        _ => {
            let too_heavy = p.video_codec.starts_with("rv") || p.video_codec == "av1";
            (pi && too_heavy && p.height > 720).then_some(max)
        }
    }
}

/// Web videos (YouTube trailers) need yt-dlp, which mpv runs by itself.
pub fn can_play_web() -> bool {
    static FOUND: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FOUND.get_or_init(|| {
        std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|d| d.join("yt-dlp").is_file()))
    })
}

/// What a remote button can do during playback: (id, label shown in Settings, mpv command).
pub const ACTIONS: &[(&str, &str, &str)] = &[
    ("controls", n_!("Show controls"), "script-binding couchfin/controls"),
    ("subtitles", n_!("Subtitle menu"), "script-binding couchfin/subtitles"),
    ("audio", n_!("Audio menu"), "script-binding select/select-aid"),
    ("cycle-subtitles", n_!("Next subtitle"), "cycle sub; show-text \"Subtitle: ${current-tracks/sub/title:off}\""),
    (
        "cycle-audio",
        n_!("Next audio track"),
        "cycle audio; show-text \"Audio: ${current-tracks/audio/lang:?} ${current-tracks/audio/title:}\"",
    ),
    ("play-pause", n_!("Play / pause"), "cycle pause; show-progress"),
    ("seek-back", n_!("Back 10 s"), "seek -10; show-progress"),
    ("seek-back-30", n_!("Back 30 s"), "seek -30; show-progress"),
    ("seek-forward", n_!("Forward 30 s"), "seek 30; show-progress"),
    ("seek-forward-10", n_!("Forward 10 s"), "seek 10; show-progress"),
    ("volume-up", n_!("Volume up"), "add volume 5; show-text \"Volume ${volume}%\""),
    ("volume-down", n_!("Volume down"), "add volume -5; show-text \"Volume ${volume}%\""),
    ("chapter-next", n_!("Next chapter"), "add chapter 1"),
    ("chapter-prev", n_!("Previous chapter"), "add chapter -1"),
    ("none", n_!("Nothing"), "ignore"),
];

pub fn action_label(id: &str) -> &'static str {
    tr(ACTIONS.iter().find(|a| a.0 == id).map_or(n_!("Nothing"), |a| a.1))
}

/// The input.conf mpv gets: fixed keys plus the user's choice for the D-pad and OK.
pub fn input_conf(keys: &PlayerKeys) -> String {
    let cmd = |id: &str| ACTIONS.iter().find(|a| a.0 == id).map_or("ignore", |a| a.2);
    let mut conf = INPUT_CONF.to_string();
    for (key, id) in [
        ("UP", &keys.up),
        ("DOWN", &keys.down),
        ("LEFT", &keys.left),
        ("RIGHT", &keys.right),
        ("ENTER", &keys.ok),
        ("KP_ENTER", &keys.ok),
    ] {
        conf.push_str(&format!("{key:<11} {}\n", cmd(id)));
    }
    conf
}

/// How a video can sound: (config value, label, mpv audio filter). Each filter is cheap enough
/// for a Raspberry Pi 4 and works on stereo and surround alike.
/// - night: `dynaudnorm` evens out loudness over ~0.2 s frames, so whispers come up and
///   explosions come down (small window: little delay when it's switched on mid-video).
/// - voice: downmixes to stereo with the centre channel (where films put dialogue) lifted and
///   the surrounds lowered, narrows stereo music, cuts rumble, adds a presence lift around
///   2.5 kHz, then evens out loudness a little.
pub const SOUND_MODES: [(&str, &str, &str); 3] = [
    ("off", n_!("Off"), ""),
    ("night", n_!("Night mode"), "lavfi=[dynaudnorm=f=200:g=5:m=8:p=0.9]"),
    (
        "voice",
        n_!("Clear voices"),
        "lavfi=[aresample=out_chlayout=stereo:clev=1.6:slev=0.5:lfe_mix_level=0.25,stereotools=slev=0.6,\
highpass=f=90,equalizer=f=2500:t=q:w=1.2:g=4,dynaudnorm=f=200:g=5:m=6:p=0.9]",
    ),
];
/// mpv's label for the sound filter, so it can be swapped while a video plays.
const SOUND_LABEL: &str = "cfsound";

/// The mpv audio filter for a sound mode; None for Off and for anything unknown.
pub fn sound_filter(mode: &str) -> Option<&'static str> {
    SOUND_MODES.iter().find(|m| m.0 == mode && !m.2.is_empty()).map(|m| m.2)
}

pub fn sound_label(mode: &str) -> &'static str {
    tr(SOUND_MODES.iter().find(|m| m.0 == mode).map_or(SOUND_MODES[0].1, |m| m.1))
}

/// Audio delay: the most either way, and the control bar's step (ms).
pub const DELAY_MAX_MS: i32 = 1000;
pub const DELAY_STEP_MS: i32 = 25;

/// "Off", "Sound 150 ms earlier" or "Sound 100 ms later" (mpv's audio-delay: + = later).
pub fn delay_label(ms: i32) -> String {
    match ms {
        0 => tr("Off").into(),
        m if m < 0 => trf("Sound {ms} ms earlier", &[("ms", &(-m).to_string())]),
        m => trf("Sound {ms} ms later", &[("ms", &m.to_string())]),
    }
}

/// The loudest volume boost, in dB.
pub const BOOST_MAX: i32 = 20;
/// The volume boost filter; `{db}` is the gain. The limiter (no auto-levelling) catches peaks
/// just under full scale, so a big boost makes loud scenes no louder, only quiet ones.
const BOOST_FILTER: &str = "lavfi=[volume={db}dB,alimiter=limit=0.95:level=disabled:attack=5:release=50]";
/// mpv's label for the boost filter. It always runs after the sound mode's (the control bar
/// puts the mode in front with `af pre`), or Night mode would level the boost away.
const BOOST_LABEL: &str = "cfboost";

pub fn boost_label(db: i32) -> String {
    if db <= 0 { tr("Off").into() } else { format!("+{db} dB") }
}

/// mpv's audio filter list for a sound mode and a boost; None when both are off.
fn sound_af(mode: &str, boost: i32) -> Option<String> {
    let mut list = vec![];
    if let Some(f) = sound_filter(mode) {
        list.push(format!("@{SOUND_LABEL}:{f}"));
    }
    if boost > 0 {
        let db = boost.min(BOOST_MAX).to_string();
        list.push(format!("@{BOOST_LABEL}:{}", BOOST_FILTER.replace("{db}", &db)));
    }
    (!list.is_empty()).then(|| list.join(","))
}

/// A command from a Jellyfin app → the mpv command doing it, during a video. Menu keys are
/// pressed in mpv as the remote's would be, so OK opens the control bar and the arrows drive it.
fn cast_to_mpv(c: &crate::cast::Cmd, has_next: bool) -> Option<Value> {
    use crate::cast::Cmd;
    Some(match c {
        Cmd::Pause => json!(["set_property", "pause", true]),
        Cmd::Unpause => json!(["set_property", "pause", false]),
        Cmd::PlayPause => json!(["cycle", "pause"]),
        Cmd::Stop => json!(["quit"]),
        Cmd::Seek(t) => json!(["seek", t, "absolute"]),
        Cmd::Rewind => json!(["seek", -10, "relative"]),
        Cmd::FastForward => json!(["seek", 30, "relative"]),
        Cmd::Previous => json!(["seek", 0, "absolute"]),
        Cmd::Next if has_next => json!(["quit"]),
        Cmd::Volume(v) => json!(["set_property", "volume", v]),
        Cmd::VolumeUp => json!(["add", "volume", 5]),
        Cmd::VolumeDown => json!(["add", "volume", -5]),
        Cmd::Mute(Some(m)) => json!(["set_property", "mute", m]),
        Cmd::Mute(None) => json!(["cycle", "mute"]),
        Cmd::Message(m) => json!(["show-text", m, 5000]),
        Cmd::Osd(m) => json!(["show-text", m, 1500]),
        Cmd::Key(k) => json!([
            "keypress",
            match *k {
                "up" => "UP",
                "down" => "DOWN",
                "left" => "LEFT",
                "right" => "RIGHT",
                "ok" => "ENTER",
                "back" => "ESC",
                _ => return None,
            }
        ]),
        _ => return None,
    })
}

#[derive(Default)]
pub struct Outcome {
    pub ended: bool,
    /// The viewer chose "Next episode" in the control bar.
    pub next_requested: bool,
    /// Subtitle size and height chosen in the control bar, to keep for the next video.
    pub sub_style: Option<(f32, i32)>,
    /// The sound mode chosen in the control bar, to keep for the next video.
    pub sound_mode: Option<String>,
    /// The volume boost (dB) chosen in the control bar.
    pub sound_boost: Option<i32>,
    /// The audio delay chosen in the control bar: (output it's for, ms).
    pub audio_delay: Option<(String, i32)>,
    /// The subtitle the viewer switched to while watching, if they did.
    pub sub_pick: Option<SubPick>,
    /// The same for the second (top) subtitle.
    pub top_pick: Option<SubPick>,
    /// Cancel was chosen on the "Up next" card: don't start the next episode by itself.
    pub autoplay_cancelled: bool,
    /// Why the video couldn't be played (mpv's reason), if it couldn't.
    pub error: Option<String>,
}

/// Seconds the "Up next" card counts down (in playback time) before the next episode starts.
pub const UP_NEXT_SECS: u32 = 10;

/// Called with "move" / "select" / "back" when the control bar wants an interface sound.
pub type SoundHook = std::sync::Arc<dyn Fn(&str) + Send + Sync>;

/// Normalises language codes so `zh`, `chi`, `zho`, `chs`, `zh-Hans`… compare equal.
pub fn lang_key(code: &str) -> String {
    let c = code.trim().to_lowercase();
    let k = match c.as_str() {
        "zh" | "chi" | "zho" | "chs" | "cht" | "zh-hans" | "zh-hant" | "zh-cn" | "zh-tw" | "zh-hk" | "cmn" | "yue" => {
            "zh"
        }
        "en" | "eng" | "en-us" | "en-gb" => "en",
        "ja" | "jpn" | "jp" => "ja",
        "ko" | "kor" => "ko",
        "fr" | "fre" | "fra" => "fr",
        "de" | "ger" | "deu" => "de",
        "es" | "spa" => "es",
        "it" | "ita" => "it",
        "pt" | "por" | "pt-br" => "pt",
        "ru" | "rus" => "ru",
        "nl" | "dut" | "nld" => "nl",
        "sv" | "swe" => "sv",
        "pl" | "pol" => "pl",
        "ar" | "ara" => "ar",
        "hi" | "hin" => "hi",
        "th" | "tha" => "th",
        "vi" | "vie" => "vi",
        "id" | "ind" => "id",
        "ms" | "may" | "msa" => "ms",
        _ => return c,
    };
    k.to_string()
}

pub(crate) fn lang_name(key: &str) -> Option<&'static str> {
    Some(match key {
        "en" => "English",
        "zh" => "中文",
        "zhe" => "中文 + English",
        "ja" => "日本語",
        "ko" => "한국어",
        "fr" => "Français",
        "de" => "Deutsch",
        "es" => "Español",
        "it" => "Italiano",
        "pt" => "Português",
        "ru" => "Русский",
        "nl" => "Nederlands",
        "th" => "ไทย",
        "vi" => "Tiếng Việt",
        "id" => "Bahasa Indonesia",
        "ms" => "Bahasa Melayu",
        _ => return None,
    })
}

/// Dot-separated tags in a sidecar file name: `Show.S01E01.study.ja.ass` -> `["s01e01", "study", "ja"]`.
fn path_tags(path: &str) -> Vec<String> {
    let file = path.rsplit(['/', '\\']).next().unwrap_or("").to_lowercase();
    let parts: Vec<&str> = file.split('.').collect();
    if parts.len() < 3 {
        return vec![];
    }
    parts[1..parts.len() - 1].iter().map(|t| t.to_string()).collect()
}

/// Does one preference token match this track? A token can be a language (`zh`, `eng`), a word of
/// the track title (`bilingual`, `SDH`, `中英`), or a file-name tag (`study` in `ep.study.ja.ass`).
pub fn pref_matches(token: &str, title: &str, lang: &str, path: &str) -> bool {
    let t = token.trim().to_lowercase();
    if t.is_empty() {
        return false;
    }
    // Simplified or Traditional Chinese specifically (plain `zh` takes either)
    if let Some(want) = match t.as_str() {
        "zh-hans" => Some('s'),
        "zh-hant" => Some('t'),
        _ => None,
    } {
        return chinese_script(title, lang, path) == Some(want);
    }
    if !lang.is_empty() && lang_key(lang) == lang_key(&t) {
        return true;
    }
    let title_l = title.to_lowercase();
    if !t.is_ascii() {
        if title_l.contains(&t) {
            return true;
        }
    } else if title_l
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| !w.is_empty() && (w == t || lang_key(w) == lang_key(&t)))
    {
        return true;
    }
    path_tags(path).iter().any(|tag| *tag == t || lang_key(tag) == lang_key(&t))
}

/// 's' (Simplified) or 't' (Traditional) for a Chinese track that says which: by its language
/// code, a word of its title, or a file-name tag.
fn chinese_script(title: &str, lang: &str, path: &str) -> Option<char> {
    const S: &[&str] = &["chs", "zh-hans", "zh-cn", "zh-sg", "sc", "gb", "simplified", "简体", "简中", "簡體", "简"];
    const T: &[&str] = &["cht", "zh-hant", "zh-tw", "zh-hk", "tc", "big5", "traditional", "繁體", "繁体", "繁中", "繁"];
    let l = lang.trim().to_lowercase();
    if S[..4].contains(&l.as_str()) {
        return Some('s');
    }
    if T[..4].contains(&l.as_str()) {
        return Some('t');
    }
    let title_l = title.to_lowercase();
    let words: Vec<&str> =
        title_l.split(|c: char| !c.is_alphanumeric() && c != '-').filter(|w| !w.is_empty()).collect();
    let tags = path_tags(path);
    let has = |list: &[&str]| {
        list.iter()
            .any(|k| if k.is_ascii() { words.contains(k) || tags.iter().any(|t| t == k) } else { title_l.contains(k) })
    };
    // "简繁" (both) says nothing
    match (has(S), has(T)) {
        (true, false) => Some('s'),
        (false, true) => Some('t'),
        _ => None,
    }
}

/// Higher is better; 0 = not wanted. Earlier preferences beat later ones, and a full subtitle
/// beats a signs/songs/forced-only track of the same preference.
pub fn sub_score(prefs: &[String], title: &str, lang: &str, path: &str) -> i32 {
    let Some(k) = prefs.iter().position(|p| pref_matches(p, title, lang, path)) else {
        return 0;
    };
    let base = (prefs.len() - k) as i32 * 10;
    let (title_l, tags) = (title.to_lowercase(), path_tags(path));
    let partial = ["sign", "song", "forced"]
        .iter()
        .any(|w| (title_l.contains(w) || tags.iter().any(|t| t.contains(w))) && !prefs[k].to_lowercase().contains(w));
    if partial { base - 5 } else { base }
}

/// File-name tags worth showing in a subtitle label (the rest is usually the video's own name).
const QUALIFIERS: &[(&str, &str)] = &[
    ("study", n_!("Study")),
    ("forced", n_!("Forced")),
    ("sdh", "SDH"),
    ("cc", "CC"),
    ("signs", n_!("Signs")),
    ("full", n_!("Full")),
    ("bilingual", n_!("Bilingual")),
    ("commentary", n_!("Commentary")),
];

/// Human label for an external subtitle file (sidecars often have no title).
fn sub_label(s: &SubTrack, n: usize) -> String {
    let t = s.title.trim();
    if !t.is_empty() {
        let mut label = if t.chars().all(|c| !c.is_uppercase()) {
            let mut c = t.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
        } else {
            t.to_string()
        };
        if let Some(name) = lang_name(&lang_key(&s.lang))
            && !label.to_lowercase().contains(&name.to_lowercase())
        {
            label = format!("{label} · {name}");
        }
        return label;
    }
    let mut words: Vec<String> = vec![];
    let mut lang_shown = false;
    for tag in path_tags(&s.path) {
        if let Some(name) = lang_name(&lang_key(&tag)) {
            if !lang_shown {
                words.push(name.to_string());
                lang_shown = true;
            }
        } else if let Some(q) = QUALIFIERS.iter().find(|(k, _)| *k == tag) {
            words.push(tr(q.1).to_string());
        }
    }
    if !lang_shown {
        if let Some(name) = lang_name(&lang_key(&s.lang)) {
            words.push(name.to_string());
        } else if !s.lang.is_empty() {
            words.push(s.lang.clone());
        }
    }
    if words.is_empty() { trf("Subtitles {number}", &[("number", &(n + 1).to_string())]) } else { words.join(" · ") }
}

/// Labels for external subtitles; a number is added only when two would read the same.
/// The label doubles as the track title mpv reports back, so it must be unique.
fn unique_labels(subs: &[SubTrack]) -> Vec<(String, &SubTrack)> {
    let mut out: Vec<(String, &SubTrack)> = vec![];
    for (n, s) in subs.iter().enumerate() {
        let base = sub_label(s, n);
        let mut label = base.clone();
        let mut k = 2;
        while out.iter().any(|(l, _)| *l == label) {
            label = format!("{base} {k}");
            k += 1;
        }
        out.push((label, s));
    }
    out
}

/// mpv's command line. The media URL (which carries the access token) is NOT here: it is sent
/// over the private IPC socket with `loadfile`, so it never shows up in process listings.
fn mpv_args(
    p: &Playback,
    start: f64,
    dir: &std::path::Path,
    keys: &PlayerKeys,
    sub_style: (f32, i32),
    sound: (&str, i32),
) -> Result<Vec<String>> {
    let mut a: Vec<String> = vec![
        "--fullscreen".into(),
        "--force-window=immediate".into(),
        "--keep-open=no".into(),
        "--idle=yes".into(), // wait for loadfile; Couchfin quits mpv when the file ends
        format!("--input-ipc-server={}", dir.join("mpv.sock").display()),
        "--input-default-bindings=no".into(),
        "--sub-ass-override=no".into(),
        "--sub-auto=no".into(),
        "--cache=yes".into(),
        "--demuxer-max-bytes=150MiB".into(),
        "--demuxer-readahead-secs=20".into(),
        "--osd-level=1".into(),
        "--osd-font-size=40".into(),
        // mpv's track menu (Up/Down) is read from the couch: make it large
        "--script-opts-append=console-font_size=44".into(),
        // the window opens before the file loads: black, not mpv's "Drop files or URLs" logo
        "--script-opts-append=osc-idlescreen=no".into(),
        "--cursor-autohide=always".into(),
        // no status line, but warnings and errors reach mpv.log: a video that stops on its own
        // must leave its reason behind
        "--quiet".into(),
        "--msg-level=all=warn".into(),
        format!("--start={start:.1}"),
        format!(
            "--force-media-title={}",
            if p.series.is_empty() { p.title.clone() } else { format!("{} — {}", p.series, p.title) }
        ),
    ];
    let (scale, pos) = sub_style;
    if (scale - 1.0).abs() > 0.01 {
        a.push(format!("--sub-scale={scale:.2}"));
    }
    if pos != 100 {
        a.push(format!("--sub-pos={pos}"));
    }
    if (scale - 1.0).abs() > 0.01 || pos != 100 {
        // styled (ASS) subtitles only follow size and height with this; their other styling stays
        a.push("--sub-ass-override=scale".into());
    }
    if let Some(af) = sound_af(sound.0, sound.1) {
        a.push(format!("--af={af}"));
    }
    if p.web {
        // H.264 up to 1080p: decoded in hardware on the Pi, and on nearly anything else
        a.push("--ytdl-format=bestvideo[vcodec^=avc1][height<=1080]+bestaudio[acodec^=mp4a]/best[height<=1080]".into());
    }
    let conf = dir.join("input.conf");
    std::fs::write(&conf, input_conf(keys)).with_context(|| format!("writing {}", conf.display()))?;
    // the control bar in the interface language's font (subtitles pick theirs by track, in the script)
    let font = crate::i18n::current_font();
    if !font.is_empty() {
        a.push(format!("--osd-font={font}"));
    }
    a.push(format!("--input-conf={}", conf.display()));
    // the control bar; its file name ("couchfin") is the script name for script-binding
    let lua = dir.join("couchfin.lua");
    std::fs::write(&lua, CONTROLS_LUA).with_context(|| format!("writing {}", lua.display()))?;
    a.push(format!("--script={}", lua.display()));

    if is_raspberry_pi_wayland() {
        let hw = (p.video_codec == "h264" && p.bit_depth <= 8) || p.video_codec == "hevc";
        if hw {
            a.extend(["--vo=dmabuf-wayland".into(), "--hwdec=v4l2m2m,drm".into()]);
        } else {
            a.extend([
                "--vo=wlshm".into(),
                "--hwdec=no".into(),
                "--vd-lavc-fast".into(),
                "--vd-lavc-skiploopfilter=all".into(),
                "--vd-lavc-threads=4".into(),
            ]);
        }
    } else {
        a.push("--hwdec=auto-safe".into());
    }
    if let Ok(extra) = std::env::var("COUCHFIN_MPV_ARGS") {
        a.extend(extra.split_whitespace().map(String::from));
    }
    Ok(a)
}

struct Ipc {
    w: tokio::net::unix::OwnedWriteHalf,
    next: u64,
    /// set once a write fails (mpv went away); later sends are skipped
    broken: bool,
}
impl Ipc {
    /// Sends a command; returns its request id, or None if mpv is gone. Never fails the caller,
    /// so playback always reaches its clean-up (wait for mpv, report the stop position).
    async fn cmd(&mut self, args: Value) -> Option<u64> {
        if self.broken {
            return None;
        }
        self.next += 1;
        let line = json!({ "command": args, "request_id": self.next }).to_string() + "\n";
        match self.w.write_all(line.as_bytes()).await {
            Ok(()) => Some(self.next),
            Err(_) => {
                self.broken = true;
                None
            }
        }
    }
}

/// The languages to look for subtitles in: the first two of the subtitle preferences that are
/// languages, else English.
pub fn search_langs(prefs: &[String]) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = vec![];
    for t in prefs {
        if let Some(l) = crate::api::lang3(t)
            && !out.contains(&l)
        {
            out.push(l);
        }
        if out.len() == 2 {
            break;
        }
    }
    if out.is_empty() {
        out.push("eng");
    }
    out
}

/// What the subtitle finder shows when the server says no.
/// What the subtitle finder shows when the server says no (`searching`: else downloading).
fn sub_error(e: &anyhow::Error, searching: bool) -> String {
    let m = e.to_string();
    if m.contains("HTTP 403") || m.contains("HTTP 401") {
        return tr("This Jellyfin user may not download subtitles. An admin can allow it: Dashboard › Users › \
            Allow subtitle management.")
        .into();
    }
    let error = [("error", m.rsplit(": ").next().unwrap_or(&m))];
    if searching { trf("Couldn't search: {error}", &error) } else { trf("Couldn't download it: {error}", &error) }
}

/// Searches the server's subtitle plugins: `{items:[{id,label,detail}]}` or `{error}`.
async fn find_subs(api: &Jellyfin, p: &Playback) -> Value {
    let langs = search_langs(&p.subtitle_prefs);
    let mut items = vec![];
    let mut err = None;
    for l in langs {
        match api.search_subtitles(&p.id, l).await {
            Ok(list) => items.extend(list),
            Err(e) => err = Some(e),
        }
    }
    if items.is_empty() {
        if let Some(e) = err {
            eprintln!("[player] subtitle search: {e:#}");
            return json!({ "error": sub_error(&e, true) });
        }
        return json!({ "error": tr("Nothing found. The Jellyfin server needs a subtitle plugin, such as \
                                    OpenSubtitles (Dashboard › Plugins).") });
    }
    items.sort_by(|a, b| b.hash_match.cmp(&a.hash_match).then(b.downloads.cmp(&a.downloads)));
    items.truncate(30);
    let list: Vec<Value> = items.iter().map(|r| json!({ "id": r.id, "label": r.label, "detail": r.detail })).collect();
    json!({ "items": list })
}

/// Has the server download a subtitle, waits for it to show up with the video, and adds it to
/// mpv, switched on: `{done: label}` or `{error}`.
async fn fetch_sub(
    api: &Jellyfin,
    p: &Playback,
    sub_id: &str,
    tx: &tokio::sync::mpsc::UnboundedSender<Value>,
) -> Value {
    let source = Some(p.media_source_id.as_str());
    let before: Vec<String> = match api.playback(&p.id, source).await {
        Ok(now) => now.subs.iter().map(|s| s.path.clone()).collect(),
        Err(_) => p.subs.iter().map(|s| s.path.clone()).collect(),
    };
    if let Err(e) = api.download_subtitle(&p.id, sub_id).await {
        eprintln!("[player] subtitle download: {e:#}");
        return json!({ "error": sub_error(&e, false) });
    }
    // the server saves the file, then rescans the video: give it a little while
    for _ in 0..12 {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let Ok(now) = api.playback(&p.id, source).await else { continue };
        if let Some(new) = now.subs.iter().find(|s| !before.contains(&s.path)) {
            let lang = lang_key(&new.lang);
            let title = if !new.title.is_empty() {
                new.title.clone()
            } else {
                lang_name(&lang).unwrap_or(tr("Downloaded")).to_string()
            };
            let _ = tx.send(json!(["sub-add", new.url, "select", title, new.lang]));
            return json!({ "done": title });
        }
    }
    json!({ "error": tr("Downloaded. It will be there the next time you play this.") })
}

pub async fn play(
    api: Jellyfin,
    p: Playback,
    start: f64,
    next: Option<String>,
    sound: SoundHook,
    mut ctl: tokio::sync::mpsc::UnboundedReceiver<crate::cast::Cmd>,
) -> Result<Outcome> {
    let dir = run_dir()?;
    // Kept until playback ends, when it puts the screen's mode back. The TV takes a moment to
    // settle on the new rate; the video waits for it.
    let rate_guard = if api.cfg.match_frame_rate && !p.web { crate::display::match_rate(p.fps) } else { None };
    if rate_guard.is_some() {
        tokio::time::sleep(Duration::from_millis(1500)).await;
    }
    let sock = dir.join("mpv.sock");
    let _ = std::fs::remove_file(&sock);
    // mpv prints its messages on stdout and stderr: both go to the log
    let log = fresh_log(&log_dir(), "mpv.log")?;
    let mut child = Command::new("mpv")
        .args(mpv_args(
            &p,
            start,
            &dir,
            &api.cfg.player_keys,
            (api.cfg.sub_scale, api.cfg.sub_pos),
            (&api.cfg.sound_mode, api.cfg.sound_boost),
        )?)
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .kill_on_drop(true)
        .spawn()
        .context("failed to start mpv (is it installed?)")?;

    // connect to IPC (mpv is idle until we send loadfile, so no event can be missed)
    let mut stream = None;
    for _ in 0..100 {
        if let Ok(s) = UnixStream::connect(&sock).await {
            stream = Some(s);
            break;
        }
        if child.try_wait()?.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let mut pos = start;
    let mut ended = false;
    let mut next_requested = false;
    let mut sub_style = None;
    let mut sound_mode = None;
    let mut sound_boost = None;
    // the audio delay for the output playing now
    let delay_key = crate::output::delay_key(crate::output::read(&crate::output::dir()).as_ref());
    let delay_ms = api.cfg.audio_delays.get(&delay_key).copied().unwrap_or(0).clamp(-DELAY_MAX_MS, DELAY_MAX_MS);
    let mut audio_delay = None;
    let mut sub = PickWatch::default();
    let mut top = PickWatch::default();
    let mut autoplay_cancelled = false;
    let mut error = None;
    if let Some(stream) = stream {
        let (r, w) = stream.into_split();
        let mut ipc = Ipc { w, next: 0, broken: false };
        let mut lines = BufReader::new(r).lines();
        ipc.cmd(json!(["observe_property", 1, "time-pos"])).await;
        ipc.cmd(json!(["observe_property", 2, "pause"])).await;
        ipc.cmd(json!(["observe_property", 3, "sid"])).await;
        ipc.cmd(json!(["observe_property", 4, "secondary-sid"])).await;
        ipc.cmd(json!(["observe_property", 5, "volume"])).await;
        ipc.cmd(json!(["observe_property", 6, "mute"])).await;
        // The server's token goes as a header, never in a URL (mpv logs a URL it can't open,
        // and argv shows in process lists). Not for web videos: those go to other sites.
        if !p.web {
            let auth = format!("Authorization: {}", api.auth_header());
            ipc.cmd(json!(["set_property", "http-header-fields", [auth]])).await;
        }
        ipc.cmd(json!(["loadfile", p.url, "replace"])).await;
        // External subs get readable titles (the URL would otherwise show, api key and all).
        // They can only be added once the file is loaded, and the track pick must wait until
        // every sub-add has been acknowledged — otherwise the study track isn't there yet.
        let ext_titles = unique_labels(&p.subs);
        let mut subs_added = false;
        let mut pending_adds: Vec<u64> = vec![];
        let mut tracklist_req: Option<u64> = None;
        let mut chose_at = Instant::now();
        let mut file_done = false;
        let mut sub_tracks: Vec<Value> = vec![];
        let mut paused = false;
        // what the controlling phone shows: volume (0–100) and mute
        let mut vol = (100i64, false);
        let mut started = false;
        let mut chose = false;
        let mut last_report = Instant::now();
        // Preview pictures are fetched beside the event loop, so a slow server never holds up
        // mpv's events (end of file, Next episode). Only the newest request counts.
        let (thumb_req, mut thumb_rx) = tokio::sync::watch::channel(None::<u32>);
        let (thumb_tx, mut thumb_done) = tokio::sync::mpsc::unbounded_channel::<Value>();
        // the subtitle search and download talk to mpv through the same channel
        let mpv_tx = thumb_tx.clone();
        let thumb_worker = p.trickplay.clone().map(|t| {
            let (api, p, dir) = (api.clone(), p.clone(), dir.clone());
            tokio::spawn(async move {
                let mut tiles: std::collections::HashMap<u32, image::RgbaImage> = Default::default();
                let mut flip = false;
                while thumb_rx.changed().await.is_ok() {
                    let Some(n) = *thumb_rx.borrow_and_update() else { continue };
                    match thumb(&api, &p, &t, n, &mut tiles, &dir, &mut flip).await {
                        Ok(path) => {
                            let (w, h) = (t.width.to_string(), t.height.to_string());
                            let _ = thumb_tx.send(json!([
                                "script-message-to",
                                "couchfin",
                                "thumb",
                                n.to_string(),
                                path,
                                w,
                                h
                            ]));
                        }
                        Err(e) => eprintln!("[player] preview picture {n}: {e:#}"),
                    }
                }
            })
        });
        // mpv keeps playing to the output it opened: when the sound output changes (chosen in
        // Settings, or a Bluetooth speaker connecting), it reopens it, so sound follows at once
        let audio_dir = crate::output::dir();
        let mut out_now = crate::output::current(&audio_dir);
        let mut out_tick = tokio::time::interval(Duration::from_secs(2));
        out_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            let line = tokio::select! {
                l = lines.next_line() => match l {
                    Ok(Some(l)) => l,
                    _ => break,
                },
                _ = out_tick.tick() => {
                    let now = crate::output::current(&audio_dir);
                    if now != out_now {
                        out_now = now;
                        // PipeWire moves the sound itself; reopening would only make a gap
                        if !crate::output::moves_itself(&audio_dir) {
                            eprintln!("[player] sound output now {out_now:?}: reopening it");
                            ipc.cmd(json!(["ao-reload"])).await;
                        }
                    }
                    continue;
                }
                Some(msg) = thumb_done.recv() => {
                    ipc.cmd(msg).await;
                    continue;
                }
                Some(c) = ctl.recv() => {
                    if matches!(c, crate::cast::Cmd::Next) && next.is_some() {
                        next_requested = true;
                    }
                    if let Some(cmd) = cast_to_mpv(&c, next.is_some()) {
                        ipc.cmd(cmd).await;
                    }
                    continue;
                }
            };
            let ev: Value = match serde_json::from_str(&line) {
                Ok(v) => v,
                Err(_) => continue,
            };
            if let Some(rid) = ev.get("request_id").and_then(Value::as_u64) {
                if let Some(i) = pending_adds.iter().position(|r| *r == rid) {
                    if ev["error"] != "success" {
                        eprintln!("[player] sub-add failed: {}", ev["error"]);
                    }
                    pending_adds.remove(i);
                    if pending_adds.is_empty() && tracklist_req.is_none() {
                        tracklist_req = ipc.cmd(json!(["get_property", "track-list"])).await;
                    }
                } else if Some(rid) == tracklist_req && !chose {
                    chose = true;
                    if let Some(tracks) = ev["data"].as_array() {
                        sub.ours = Some(choose_tracks(&mut ipc, tracks, &ext_titles, &p).await);
                        chose_at = Instant::now();
                        sub_tracks = tracks.iter().filter(|t| t["type"] == "sub").cloned().collect();
                    }
                }
                continue;
            }
            if ev["event"] == "client-message" {
                let args: Vec<&str> =
                    ev["args"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
                match args.as_slice() {
                    ["couchfin-sound", name] => sound(name),
                    ["couchfin-no-autoplay"] => autoplay_cancelled = true,
                    ["couchfin-next"] => {
                        next_requested = true;
                        ipc.cmd(json!(["quit"])).await;
                    }
                    ["couchfin-thumb", n] => {
                        if let Ok(n) = n.parse::<u32>() {
                            let _ = thumb_req.send(Some(n));
                        }
                    }
                    ["couchfin-sound-mode", mode] if SOUND_MODES.iter().any(|m| m.0 == *mode) => {
                        sound_mode = Some(mode.to_string());
                    }
                    ["couchfin-audio-delay", ms] => {
                        if let Ok(ms) = ms.parse::<i32>() {
                            audio_delay = Some((delay_key.clone(), ms.clamp(-DELAY_MAX_MS, DELAY_MAX_MS)));
                        }
                    }
                    ["couchfin-sound-boost", db] => {
                        if let Ok(db) = db.parse::<i32>() {
                            sound_boost = Some(db.clamp(0, BOOST_MAX));
                        }
                    }
                    ["couchfin-sub-search"] => {
                        let (api, p, tx) = (api.clone(), p.clone(), mpv_tx.clone());
                        tokio::spawn(async move {
                            let res = find_subs(&api, &p).await;
                            let _ =
                                tx.send(json!(["script-message-to", "couchfin", "set-sub-results", res.to_string()]));
                        });
                    }
                    ["couchfin-sub-download", sub_id] => {
                        let (api, p, tx) = (api.clone(), p.clone(), mpv_tx.clone());
                        let sub_id = sub_id.to_string();
                        tokio::spawn(async move {
                            let res = fetch_sub(&api, &p, &sub_id, &tx).await;
                            let _ =
                                tx.send(json!(["script-message-to", "couchfin", "set-sub-results", res.to_string()]));
                        });
                    }
                    ["couchfin-sub-style", scale, pos] => {
                        if let (Ok(sc), Ok(ps)) = (scale.parse::<f32>(), pos.parse::<i32>()) {
                            sub_style = Some((sc, ps));
                        }
                    }
                    _ => {}
                }
                continue;
            }
            if ev["event"] == "file-loaded" && !subs_added {
                subs_added = true;
                // the control bar's words in the interface language
                let words = crate::i18n::all();
                if words.as_object().is_some_and(|m| !m.is_empty()) {
                    ipc.cmd(json!(["script-message-to", "couchfin", "set-tr", words.to_string()])).await;
                }
                if let Some(label) = &next {
                    ipc.cmd(json!(["script-message-to", "couchfin", "set-next", label])).await;
                    // the Up next card: on/off, whether it counts down, and for how long
                    let (on, auto) = (api.cfg.up_next as u8, api.cfg.autoplay as u8);
                    let secs = UP_NEXT_SECS.to_string();
                    ipc.cmd(json!([
                        "script-message-to",
                        "couchfin",
                        "set-upnext",
                        on.to_string(),
                        auto.to_string(),
                        secs
                    ]))
                    .await;
                }
                // the subtitle picker shows a Top column only with the second subtitle on
                let dual = if p.second_sub { "1" } else { "0" };
                ipc.cmd(json!(["script-message-to", "couchfin", "set-dual", dual])).await;
                // the control bar's Sound button: every mode, and the one playing now
                let modes: Vec<Value> =
                    SOUND_MODES.iter().map(|m| json!({ "id": m.0, "label": tr(m.1), "filter": m.2 })).collect();
                let cur = sound_mode.as_deref().unwrap_or(&api.cfg.sound_mode);
                let cur = if sound_filter(cur).is_some() { cur } else { "off" };
                ipc.cmd(json!([
                    "script-message-to",
                    "couchfin",
                    "set-sound",
                    cur,
                    Value::Array(modes).to_string(),
                    sound_boost.unwrap_or(api.cfg.sound_boost).clamp(0, BOOST_MAX).to_string(),
                    BOOST_MAX.to_string(),
                    BOOST_FILTER
                ]))
                .await;
                if delay_ms != 0 {
                    ipc.cmd(json!(["set_property", "audio-delay", f64::from(delay_ms) / 1000.0])).await;
                }
                ipc.cmd(json!([
                    "script-message-to",
                    "couchfin",
                    "set-audio-delay",
                    delay_ms.to_string(),
                    DELAY_MAX_MS.to_string(),
                    DELAY_STEP_MS.to_string()
                ]))
                .await;
                if !p.segments.is_empty() {
                    let segs = serde_json::to_string(&p.segments).unwrap_or_default();
                    ipc.cmd(json!(["script-message-to", "couchfin", "set-segments", segs])).await;
                }
                if let Some(t) = &p.trickplay {
                    let info = json!({ "count": t.count, "interval": t.interval_ms as f64 / 1000.0 }).to_string();
                    ipc.cmd(json!(["script-message-to", "couchfin", "set-trickplay", info])).await;
                }
                for (title, s) in &ext_titles {
                    if let Some(id) = ipc.cmd(json!(["sub-add", s.url, "auto", title, s.lang])).await {
                        pending_adds.push(id);
                    }
                }
                if pending_adds.is_empty() {
                    tracklist_req = ipc.cmd(json!(["get_property", "track-list"])).await;
                }
                continue;
            }
            match (ev["event"].as_str(), ev["name"].as_str()) {
                (Some("end-file"), _) => {
                    sub.ending();
                    top.ending();
                    file_done = true;
                    let reason = ev["reason"].as_str().unwrap_or("");
                    ended = reached_end(reason, pos, p.runtime_sec);
                    eprintln!("[player] {}", end_note(reason, &ev["file_error"], pos));
                    if reason == "eof" && !ended {
                        eprintln!("[player] that is before the end: the stream stopped early");
                    }
                    if reason == "error" {
                        error = Some(ev["file_error"].as_str().unwrap_or("unknown error").to_string());
                    }
                    // mpv runs with --idle so it can't miss our events; leave once the file is done
                    ipc.cmd(json!(["quit"])).await;
                }
                (Some("property-change"), Some("time-pos")) => {
                    if let Some(t) = ev["data"].as_f64() {
                        pos = t;
                        if !started {
                            started = true;
                            // never wait for the server while the video plays
                            let (api2, p2) = (api.clone(), p.clone());
                            tokio::spawn(async move { api2.report("start", &p2, pos, false, vol).await });
                        } else if last_report.elapsed() > Duration::from_secs(10) {
                            last_report = Instant::now();
                            let (api2, p2) = (api.clone(), p.clone());
                            tokio::spawn(async move { api2.report("progress", &p2, pos, paused, vol).await });
                        }
                    }
                }
                // the viewer changed a subtitle: remembered for the show's next episodes. mpv's own
                // start-up changes (and our pick) arrive just after the pick, so they don't count.
                (Some("property-change"), Some(name @ ("sid" | "secondary-sid"))) if chose && !file_done => {
                    let settling = chose_at.elapsed() < Duration::from_millis(1500);
                    let (w, what) = if name == "sid" { (&mut sub, "subtitle") } else { (&mut top, "top subtitle") };
                    if let Some(pick) = w.change(&ev["data"], settling, &sub_tracks, &ext_titles) {
                        eprintln!("[player] {what} changed to {pick:?} at {pos:.1}s");
                    }
                }
                (Some("property-change"), Some(name @ ("volume" | "mute"))) => {
                    if name == "volume" {
                        vol.0 = ev["data"].as_f64().map_or(vol.0, |v| v.round() as i64);
                    } else {
                        vol.1 = ev["data"].as_bool().unwrap_or(false);
                    }
                    // the phone's slider follows at once
                    if started && last_report.elapsed() > Duration::from_millis(300) {
                        last_report = Instant::now();
                        let (api2, p2) = (api.clone(), p.clone());
                        tokio::spawn(async move { api2.report("progress", &p2, pos, paused, vol).await });
                    }
                }
                (Some("property-change"), Some("pause")) => {
                    paused = ev["data"].as_bool().unwrap_or(false);
                    if started {
                        let (api2, p2) = (api.clone(), p.clone());
                        tokio::spawn(async move { api2.report("progress", &p2, pos, paused, vol).await });
                    }
                }
                _ => {}
            }
        }
        if let Some(w) = thumb_worker {
            w.abort();
        }
        if !file_done {
            eprintln!("[player] lost contact with mpv at {pos:.1}s");
        }
    } else {
        eprintln!("[player] couldn't connect to mpv");
        error = Some(tr("the player didn't start").to_string());
    }
    match child.wait().await {
        Ok(st) if !st.success() => eprintln!("[player] mpv exited with {st}"),
        Err(e) => eprintln!("[player] waiting for mpv: {e}"),
        _ => {}
    }
    if p.runtime_sec > 0.0 && pos > p.runtime_sec * 0.95 {
        ended = true;
    }
    let report_pos = if ended && p.runtime_sec > 0.0 { p.runtime_sec } else { pos };
    // The stop report saves where you are: give it a moment, but a slow server must not keep
    // the screen black (it finishes in the background).
    let (api2, p2) = (api.clone(), p.clone());
    let stop = tokio::spawn(async move { api2.report("stop", &p2, report_pos, false, (100, false)).await });
    if tokio::time::timeout(Duration::from_secs(3), stop).await.is_err() {
        eprintln!("[player] the server is slow to note the stop; carrying on");
    }
    let (sub_pick, top_pick) = (sub.pick, if p.second_sub { top.pick } else { None });
    Ok(Outcome {
        ended: ended && !next_requested,
        next_requested,
        sub_style,
        sound_mode,
        sound_boost,
        audio_delay,
        sub_pick,
        top_pick,
        autoplay_cancelled,
        error,
    })
}

/// Writes seek preview picture `n` as raw BGRA (what mpv's overlay-add reads) and returns the
/// file. Tiles are fetched once per video and kept decoded; two files are used in turn so mpv
/// never reads one while it is being replaced.
async fn thumb(
    api: &Jellyfin,
    p: &Playback,
    t: &crate::api::Trickplay,
    n: u32,
    tiles: &mut std::collections::HashMap<u32, image::RgbaImage>,
    dir: &std::path::Path,
    flip: &mut bool,
) -> Result<String> {
    let per_tile = t.cols * t.rows;
    let tile = n / per_tile;
    if !tiles.contains_key(&tile) {
        let bytes = api.trickplay_tile(p, t, tile).await?;
        let img = tokio::task::spawn_blocking(move || image::load_from_memory(&bytes).map(|i| i.to_rgba8())).await??;
        if tiles.len() >= 4 {
            tiles.clear(); // a tile is ~23 MB decoded; scrubbing rarely needs more than a few
        }
        tiles.insert(tile, img);
    }
    let img = &tiles[&tile];
    let k = n % per_tile;
    let (x0, y0) = ((k % t.cols) * t.width, (k / t.cols) * t.height);
    if x0 + t.width > img.width() || y0 + t.height > img.height() {
        anyhow::bail!("picture {n} is outside its tile");
    }
    let mut out = Vec::with_capacity((t.width * t.height * 4) as usize);
    for y in y0..y0 + t.height {
        for x in x0..x0 + t.width {
            let [r, g, b, _] = img.get_pixel(x, y).0;
            out.extend_from_slice(&[b, g, r, 255]);
        }
    }
    *flip = !*flip;
    let path = dir.join(if *flip { "thumb-a.bgra" } else { "thumb-b.bgra" });
    std::fs::write(&path, out)?;
    Ok(path.display().to_string())
}

/// The subtitle track that best matches `prefs` (score, mpv track id), never `skip`.
fn best_sub(subs: &[&Value], ext: &[(String, &SubTrack)], prefs: &[String], skip: Option<i64>) -> Option<(i32, i64)> {
    let mut best: Option<(i32, i64)> = None;
    for t in subs {
        let id = t["id"].as_i64().unwrap_or(0);
        if Some(id) == skip {
            continue;
        }
        let title = t["title"].as_str().unwrap_or("");
        // external tracks are recognised by the URL we added, never by title (an embedded
        // track can have the same title as a sidecar)
        let external = t["external"].as_bool().unwrap_or(false);
        let sidecar = if external {
            let file = t["external-filename"].as_str().unwrap_or("");
            ext.iter().find(|(_, s)| s.url == file).map(|(_, s)| *s)
        } else {
            None
        };
        let score = match sidecar {
            Some(s) => sub_score(prefs, &s.title, &s.lang, &s.path),
            None => sub_score(prefs, title, t["lang"].as_str().unwrap_or(""), ""),
        };
        if score > 0 && best.is_none_or(|(b, _)| score > b) {
            best = Some((score, id));
        }
    }
    best
}

/// How a subtitle track is recognised in the next episode (`false` / null: subtitles off).
fn track_pick(t: &Value, ext: &[(String, &SubTrack)]) -> SubPick {
    if !t.is_object() {
        return SubPick { off: true, ..Default::default() };
    }
    if t["external"].as_bool().unwrap_or(false) {
        let file = t["external-filename"].as_str().unwrap_or("");
        if let Some((label, s)) = ext.iter().find(|(_, s)| s.url == file) {
            return SubPick { label: label.clone(), lang: s.lang.clone(), external: true, off: false };
        }
    }
    SubPick {
        label: t["title"].as_str().unwrap_or("").into(),
        lang: t["lang"].as_str().unwrap_or("").into(),
        ..Default::default()
    }
}

/// The track in this episode that is the remembered one: same name (and language), else the
/// same language. None when nothing is like it.
fn find_pick(subs: &[&Value], ext: &[(String, &SubTrack)], pick: &SubPick) -> Option<i64> {
    let mut best: Option<(i32, i64)> = None;
    for t in subs {
        let this = track_pick(t, ext);
        let same_lang = !pick.lang.is_empty() && lang_key(&this.lang) == lang_key(&pick.lang);
        let same_label = !pick.label.is_empty() && this.label == pick.label;
        let score = match (same_label, same_lang) {
            (true, true) => 4,
            (true, false) => 3,
            (false, true) => 1,
            _ => 0,
        } + i32::from(this.external == pick.external);
        if score > 1 && best.is_none_or(|(b, _)| score > b) {
            best = t["id"].as_i64().map(|id| (score, id));
        }
    }
    best.map(|b| b.1)
}

/// Picks the subtitle and audio tracks; returns the subtitle track then on (mpv's `sid`:
/// an id, or false for none), so a later change by the viewer can be told apart.
/// Follows one subtitle slot (bottom or top) for the viewer's own changes.
#[derive(Default)]
struct PickWatch {
    /// what the slot holds by our doing (or mpv's, while starting)
    ours: Option<Value>,
    pick: Option<SubPick>,
    /// "off" chosen just now, and the pick before it: tracks also go away as a video stops, so
    /// an "off" right before the end is undone
    off_since: Option<(Instant, Option<SubPick>)>,
}

impl PickWatch {
    /// The slot changed to `now`; returns the viewer's new pick, if it is one.
    fn change(
        &mut self,
        now: &Value,
        settling: bool,
        tracks: &[Value],
        ext: &[(String, &SubTrack)],
    ) -> Option<SubPick> {
        if settling {
            self.ours = Some(now.clone());
            return None;
        }
        if self.ours.as_ref() == Some(now) {
            return None;
        }
        let t = tracks.iter().find(|t| &t["id"] == now).cloned().unwrap_or(Value::Bool(false));
        let pick = track_pick(&t, ext);
        if pick.off {
            self.off_since = Some((Instant::now(), self.pick.clone()));
        }
        self.pick = Some(pick.clone());
        self.ours = Some(now.clone());
        Some(pick)
    }

    /// The video is ending.
    fn ending(&mut self) {
        if let Some((at, before)) = self.off_since.take()
            && at.elapsed() < Duration::from_secs(2)
        {
            self.pick = before; // not a choice: the video was stopping
        }
    }
}

async fn choose_tracks(ipc: &mut Ipc, tracks: &[Value], ext: &[(String, &SubTrack)], p: &Playback) -> Value {
    let subs: Vec<&Value> = tracks.iter().filter(|t| t["type"] == "sub").collect();
    let mut sid: Value =
        subs.iter().find(|t| t["selected"].as_bool().unwrap_or(false)).map_or(Value::Bool(false), |t| t["id"].clone());
    // what the viewer chose in an earlier episode of this show comes first
    let remembered =
        p.remembered_sub.as_ref().and_then(|r| if r.off { Some(None) } else { find_pick(&subs, ext, r).map(Some) });
    if let Some(r) = remembered {
        eprintln!("[player] subtitle from an earlier episode: {r:?}");
        sid = r.map_or(Value::Bool(false), Value::from);
        ipc.cmd(json!(["set_property", "sid", r.map_or(json!("no"), Value::from)])).await;
    } else if p.subtitle_mode == "None" {
        sid = Value::Bool(false);
        ipc.cmd(json!(["set_property", "sid", "no"])).await;
    } else {
        let best = best_sub(&subs, ext, &p.subtitle_prefs, None);
        eprintln!("[player] subtitle pick: {best:?} from {} sub tracks", subs.len());
        // No match: leave mpv's own choice (the file's default/forced flags) alone.
        if let Some((_, id)) = best {
            sid = Value::from(id);
            ipc.cmd(json!(["set_property", "sid", id])).await;
        }
    }
    // a second subtitle on top (Settings → Playback → Second subtitle), never the same track:
    // the one chosen in an earlier episode, else the language preference (config only)
    if p.second_sub {
        let primary = sid.as_i64();
        let top = match &p.remembered_top {
            Some(r) if r.off => None,
            Some(r) => find_pick(&subs, ext, r).filter(|id| Some(*id) != primary),
            None if p.secondary_prefs.is_empty() => None,
            None => best_sub(&subs, ext, &p.secondary_prefs, primary).map(|b| b.1),
        };
        eprintln!("[player] top subtitle pick: {top:?}");
        if let Some(id) = top {
            ipc.cmd(json!(["set_property", "secondary-sid", id])).await;
        }
    }
    for want in &p.audio_prefs {
        if let Some(a) = tracks
            .iter()
            .filter(|t| t["type"] == "audio")
            .find(|t| lang_key(t["lang"].as_str().unwrap_or("")) == lang_key(want))
        {
            ipc.cmd(json!(["set_property", "aid", a["id"]])).await;
            break;
        }
    }
    sid
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtitles_are_searched_in_the_first_two_preferred_languages() {
        let v = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(search_langs(&v(&["study", "zh-Hans", "zh", "en", "ja"])), ["chi", "eng"]);
        assert_eq!(search_langs(&v(&["ms"])), ["may"]);
        assert_eq!(search_langs(&v(&[])), ["eng"]);
    }

    fn prefs(p: &[&str]) -> Vec<String> {
        p.iter().map(|s| s.to_string()).collect()
    }

    fn playback(codec: &str, height: i64) -> Playback {
        let mut p = Playback::web(String::new(), String::new());
        p.web = false;
        p.video_codec = codec.into();
        p.height = height;
        p
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("couchfin-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_play_pause_button_pauses_too() {
        // a remote's one play/pause button (KEY_PLAYPAUSE) reaches mpv as PLAY under Wayland
        let conf = input_conf(&PlayerKeys::default());
        let play = conf.lines().find(|l| l.split_whitespace().next() == Some("PLAY")).unwrap();
        assert!(play.contains("cycle pause"), "{play}");
    }

    fn no_ctl() -> tokio::sync::mpsc::UnboundedReceiver<crate::cast::Cmd> {
        tokio::sync::mpsc::unbounded_channel().1
    }

    #[test]
    fn phone_commands_become_mpv_commands() {
        use crate::cast::Cmd;
        assert_eq!(cast_to_mpv(&Cmd::PlayPause, false), Some(json!(["cycle", "pause"])));
        assert_eq!(cast_to_mpv(&Cmd::Seek(61.5), false), Some(json!(["seek", 61.5, "absolute"])));
        assert_eq!(cast_to_mpv(&Cmd::Volume(40), false), Some(json!(["set_property", "volume", 40])));
        assert_eq!(cast_to_mpv(&Cmd::Mute(None), false), Some(json!(["cycle", "mute"])));
        assert_eq!(cast_to_mpv(&Cmd::Key("ok"), false), Some(json!(["keypress", "ENTER"])));
        assert_eq!(cast_to_mpv(&Cmd::Key("back"), false), Some(json!(["keypress", "ESC"])));
        assert_eq!(cast_to_mpv(&Cmd::Next, false), None, "no next episode: keep watching");
        assert_eq!(cast_to_mpv(&Cmd::Next, true), Some(json!(["quit"])));
        assert_eq!(cast_to_mpv(&Cmd::Text("x".into()), false), None);
    }

    #[test]
    fn sound_modes_put_a_named_filter_on_the_audio() {
        let dir = scratch("sound");
        let af = |mode: &str| {
            let a =
                mpv_args(&playback("h264", 1080), 0.0, &dir, &PlayerKeys::default(), (1.0, 100), (mode, 0)).unwrap();
            a.into_iter().filter(|x| x.starts_with("--af=")).collect::<Vec<_>>()
        };
        assert!(af("off").is_empty(), "Off leaves the sound alone");
        assert!(af("bogus").is_empty(), "an unknown mode (an older or newer config) is Off");
        let night = af("night");
        assert_eq!(night.len(), 1);
        // labelled, so the control bar can swap it while the video plays
        assert!(night[0].starts_with("--af=@cfsound:lavfi=["), "{night:?}");
        assert!(night[0].contains("dynaudnorm"), "{night:?}");
        let voice = af("voice");
        assert!(voice[0].contains("clev="), "lifts the centre (dialogue) channel: {voice:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_volume_boost_comes_after_the_mode_and_is_limited() {
        let dir = scratch("boost");
        let af = |mode: &str, db: i32| {
            let a =
                mpv_args(&playback("h264", 1080), 0.0, &dir, &PlayerKeys::default(), (1.0, 100), (mode, db)).unwrap();
            a.into_iter().filter(|x| x.starts_with("--af")).collect::<Vec<_>>()
        };
        assert!(af("off", 0).is_empty());
        let only = af("off", 6);
        assert_eq!(only.len(), 1, "one --af: a second one would replace the first: {only:?}");
        assert!(only[0].starts_with("--af=@cfboost:lavfi=[volume=6dB,alimiter="), "{only:?}");
        let both = af("night", 6);
        assert_eq!(both.len(), 1);
        // the boost after the leveller, or the leveller would take it straight back out
        let (m, b) = (both[0].find("@cfsound").unwrap(), both[0].find("@cfboost").unwrap());
        assert!(m < b, "{both:?}");
        assert!(af("off", 99)[0].contains("volume=20dB"), "capped at +20 dB");
        assert!(af("off", -5).is_empty(), "no cut: the volume keys are for that");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delay_labels_say_which_way() {
        assert_eq!(delay_label(0), "Off");
        assert_eq!(delay_label(-150), "Sound 150 ms earlier");
        assert_eq!(delay_label(75), "Sound 75 ms later");
    }

    #[test]
    fn boost_labels_read_like_kodi() {
        assert_eq!(boost_label(0), "Off");
        assert_eq!(boost_label(7), "+7 dB");
    }

    #[test]
    fn every_sound_mode_has_a_label_and_off_comes_first() {
        assert_eq!(SOUND_MODES[0].0, "off");
        assert!(SOUND_MODES[0].2.is_empty());
        for m in &SOUND_MODES[1..] {
            assert!(!m.1.is_empty() && !m.2.is_empty(), "{}", m.0);
            assert_eq!(sound_filter(m.0), Some(m.2));
        }
        assert_eq!(sound_label("voice"), "Clear voices");
        assert_eq!(sound_label("nope"), "Off");
    }

    #[test]
    fn mpv_keeps_its_warnings_in_the_log() {
        // a video that stops on its own must leave a reason behind
        let dir = scratch("args");
        let a = mpv_args(&playback("h264", 1080), 0.0, &dir, &PlayerKeys::default(), (1.0, 100), ("off", 0)).unwrap();
        assert!(!a.iter().any(|x| x == "--really-quiet"), "{a:?}");
        assert!(a.iter().any(|x| x == "--msg-level=all=warn"), "{a:?}");
        assert!(a.iter().any(|x| x == "--script-opts-append=osc-idlescreen=no"), "no mpv logo while loading: {a:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_previous_mpv_log_is_kept() {
        // the next video must not wipe the log of the one that went wrong
        let dir = scratch("log");
        std::fs::write(dir.join("mpv.log"), "first video").unwrap();
        drop(fresh_log(&dir, "mpv.log").unwrap());
        assert_eq!(std::fs::read_to_string(dir.join("mpv.log.1")).unwrap(), "first video");
        assert_eq!(std::fs::read_to_string(dir.join("mpv.log")).unwrap(), "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_dropped_connection_is_not_the_end_of_the_video() {
        // mpv says "eof" when the stream breaks off too: only near the end does it count
        assert!(!reached_end("eof", 600.0, 2700.0));
        assert!(reached_end("eof", 2690.0, 2700.0));
        assert!(reached_end("eof", 2500.0, 2700.0)); // the credits skipped
        assert!(reached_end("eof", 30.0, 0.0)); // length unknown (a trailer)
        assert!(!reached_end("stop", 2699.0, 2700.0));
        assert!(!reached_end("error", 2699.0, 2700.0));
    }

    #[cfg(unix)]
    #[test]
    fn the_mpv_log_is_the_owners_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("log-mode");
        std::fs::write(dir.join("mpv.log"), "old").unwrap();
        std::fs::set_permissions(dir.join("mpv.log"), std::fs::Permissions::from_mode(0o644)).unwrap();
        drop(fresh_log(&dir, "mpv.log").unwrap());
        for f in ["mpv.log", "mpv.log.1"] {
            assert_eq!(std::fs::metadata(dir.join(f)).unwrap().permissions().mode() & 0o777, 0o600, "{f}");
        }
    }

    #[test]
    fn why_a_video_ended_is_spelled_out() {
        assert_eq!(end_note("stop", &Value::Null, 0.04), "stopped (a key or Couchfin) at 0.0s");
        assert_eq!(end_note("eof", &Value::Null, 1400.0), "reached the end at 1400.0s");
        assert_eq!(end_note("error", &json!("loading failed"), 1.0), "couldn't play the file (loading failed) at 1.0s");
        assert_eq!(end_note("redirect", &Value::Null, 2.0), "ended (redirect) at 2.0s");
    }

    #[test]
    fn second_subtitle_never_reuses_the_first() {
        let t = |id: i64, lang: &str| json!({ "id": id, "type": "sub", "lang": lang, "title": "" });
        let (zh, ja) = (t(1, "chi"), t(2, "jpn"));
        let subs = vec![&zh, &ja];
        assert_eq!(best_sub(&subs, &[], &prefs(&["zh"]), None).map(|b| b.1), Some(1));
        assert_eq!(best_sub(&subs, &[], &prefs(&["ja"]), Some(1)).map(|b| b.1), Some(2));
        // only Japanese is wanted on top, and it is already the bottom line: no top line
        assert_eq!(best_sub(&subs, &[], &prefs(&["ja"]), Some(2)), None);
    }

    fn sub(id: i64, title: &str, lang: &str) -> Value {
        json!({ "id": id, "type": "sub", "lang": lang, "title": title })
    }

    #[test]
    fn a_picked_subtitle_is_found_again_in_the_next_episode() {
        // episode 1: the viewer picked "Chinese (Traditional)" (embedded, track 3)
        let e1 = [sub(1, "English", "eng"), sub(2, "简体中文", "chi"), sub(3, "繁體中文", "chi")];
        let picked = track_pick(&e1[2], &[]);
        assert_eq!(picked, SubPick { label: "繁體中文".into(), lang: "chi".into(), ..Default::default() });
        // episode 2 lists the tracks in another order: the same track is found by its name
        let e2 = [sub(1, "繁體中文", "chi"), sub(2, "English", "eng"), sub(3, "简体中文", "chi")];
        let refs: Vec<&Value> = e2.iter().collect();
        assert_eq!(find_pick(&refs, &[], &picked), Some(1));
    }

    #[test]
    fn a_picked_subtitle_falls_back_to_its_language() {
        let picked = SubPick { label: "Dialogue".into(), lang: "jpn".into(), ..Default::default() };
        let e2 = [sub(1, "English", "eng"), sub(2, "Full", "jpn")];
        let refs: Vec<&Value> = e2.iter().collect();
        assert_eq!(find_pick(&refs, &[], &picked), Some(2));
        let none = [sub(1, "English", "eng")];
        let refs: Vec<&Value> = none.iter().collect();
        assert_eq!(find_pick(&refs, &[], &picked), None, "nothing like it: keep the usual choice");
    }

    #[test]
    fn subtitles_off_is_remembered_as_off() {
        let off = SubPick { off: true, ..Default::default() };
        assert!(off.off);
        assert_eq!(track_pick(&Value::Bool(false), &[]), off);
    }

    /// Talks to the running mpv as a second IPC client (mpv accepts several).
    async fn mpv_cmd(sock: &std::path::Path, cmd: Value) -> Value {
        let s = UnixStream::connect(sock).await.expect("mpv socket");
        let (r, mut w) = s.into_split();
        w.write_all((json!({ "command": cmd, "request_id": 9 }).to_string() + "\n").as_bytes()).await.unwrap();
        let mut lines = BufReader::new(r).lines();
        while let Ok(Some(l)) = lines.next_line().await {
            let v: Value = serde_json::from_str(&l).unwrap_or_default();
            if v["request_id"] == 9 {
                return v;
            }
        }
        Value::Null
    }

    /// Real mpv: change the subtitle during one "episode", then check the next one starts with
    /// it. Needs mpv and ffmpeg:
    /// `cargo test -- --ignored real_mpv --test-threads=1` (the real-mpv tests share one socket).
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn real_mpv_remembers_a_changed_subtitle() {
        let dir = std::env::temp_dir().join(format!("couchfin-subtest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let srt = |name: &str, text: &str| {
            let f = dir.join(name);
            std::fs::write(&f, format!("1\n00:00:00,000 --> 00:00:30,000\n{text}\n")).unwrap();
            f
        };
        let (en, zh) = (srt("en.srt", "Hello"), srt("zh.srt", "你好"));
        let video = dir.join("ep.mkv");
        let ok = std::process::Command::new("ffmpeg")
            .args(["-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc=duration=30:size=320x240:rate=10"])
            .args(["-i".as_ref(), en.as_os_str(), "-i".as_ref(), zh.as_os_str()])
            .args(["-map", "0", "-map", "1", "-map", "2", "-c:v", "libx264", "-c:s", "srt"])
            .args(["-metadata:s:s:0", "language=eng", "-metadata:s:s:0", "title=English"])
            .args(["-metadata:s:s:1", "language=chi", "-metadata:s:s:1", "title=繁體中文"])
            .arg(&video)
            .status()
            .unwrap();
        assert!(ok.success());
        unsafe { std::env::set_var("COUCHFIN_MPV_ARGS", "--vo=null --ao=null") };
        let api = Jellyfin::new(crate::api::Config { server: "http://127.0.0.1:9".into(), ..Default::default() });
        let mut p = Playback::web(String::new(), video.display().to_string());
        p.web = false;
        let sock = run_dir().unwrap().join("mpv.sock");
        let quiet: SoundHook = std::sync::Arc::new(|_: &str| {});

        // episode 1: English is picked by default; the viewer switches to track 2
        let run = tokio::spawn(play(api.clone(), p.clone(), 0.0, None, quiet.clone(), no_ctl()));
        tokio::time::sleep(Duration::from_secs(3)).await;
        mpv_cmd(&sock, json!(["set_property", "sid", 2])).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        mpv_cmd(&sock, json!(["quit"])).await;
        let out = run.await.unwrap().unwrap();
        let pick = out.sub_pick.expect("the change is noticed");
        assert_eq!(pick.label, "繁體中文");

        // a video that just plays to its end: its subtitles going away is not "turned off"
        let mut short = p.clone();
        short.url = dir.join("short.mkv").display().to_string();
        let ok = std::process::Command::new("ffmpeg")
            .args(["-loglevel", "error", "-y", "-i"])
            .arg(&video)
            .args(["-t", "4", "-map", "0", "-c", "copy"])
            .arg(&short.url)
            .status()
            .unwrap();
        assert!(ok.success());
        let out = play(api.clone(), short, 0.0, None, quiet.clone(), no_ctl()).await.unwrap();
        assert_eq!(out.sub_pick, None, "end of file is not a choice");

        // episode 2: starts on the remembered subtitle, and nothing new to remember
        p.remembered_sub = Some(pick);
        let run = tokio::spawn(play(api.clone(), p.clone(), 0.0, None, quiet, no_ctl()));
        tokio::time::sleep(Duration::from_secs(3)).await;
        let sid = mpv_cmd(&sock, json!(["get_property", "sid"])).await;
        mpv_cmd(&sock, json!(["quit"])).await;
        let out = run.await.unwrap().unwrap();
        assert_eq!(sid["data"], 2, "{sid}");
        assert_eq!(out.sub_pick, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Real mpv: a video that can't be played leaves mpv's reason in mpv.log. Needs mpv.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn real_mpv_explains_a_failed_video_in_its_log() {
        unsafe { std::env::set_var("COUCHFIN_MPV_ARGS", "--vo=null --ao=null") };
        let api = Jellyfin::new(crate::api::Config { server: "http://127.0.0.1:9".into(), ..Default::default() });
        let mut p = Playback::web(String::new(), "/nonexistent/couchfin-missing.mkv".into());
        p.web = false;
        let quiet: SoundHook = std::sync::Arc::new(|_: &str| {});
        play(api, p, 0.0, None, quiet, no_ctl()).await.unwrap();
        let log = std::fs::read_to_string(log_dir().join("mpv.log")).unwrap();
        assert!(log.contains("couchfin-missing.mkv"), "mpv.log: {log:?}");
    }

    /// Real mpv: with the second subtitle on, ▲ opens the picker; any track can go on either
    /// line (they swap when needed), and both are remembered. Needs mpv and ffmpeg.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn real_mpv_picks_a_top_subtitle() {
        let dir = std::env::temp_dir().join(format!("couchfin-toptest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let srt = |name: &str, text: &str| {
            let f = dir.join(name);
            std::fs::write(&f, format!("1\n00:00:00,000 --> 00:00:30,000\n{text}\n")).unwrap();
            f
        };
        let (en, hans, hant) = (srt("en.srt", "Hello"), srt("hans.srt", "你好"), srt("hant.srt", "妳好"));
        let video = dir.join("ep.mkv");
        let ok = std::process::Command::new("ffmpeg")
            .args(["-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc=duration=30:size=320x240:rate=10"])
            .args(["-i".as_ref(), en.as_os_str(), "-i".as_ref(), hans.as_os_str(), "-i".as_ref(), hant.as_os_str()])
            .args(["-map", "0", "-map", "1", "-map", "2", "-map", "3", "-c:v", "libx264", "-c:s", "srt"])
            .args(["-metadata:s:s:0", "language=eng", "-metadata:s:s:0", "title=English"])
            .args(["-metadata:s:s:1", "language=chi", "-metadata:s:s:1", "title=简体中文"])
            .args(["-metadata:s:s:2", "language=chi", "-metadata:s:s:2", "title=繁體中文"])
            .arg(&video)
            .status()
            .unwrap();
        assert!(ok.success());
        unsafe { std::env::set_var("COUCHFIN_MPV_ARGS", "--vo=null --ao=null") };
        let api = Jellyfin::new(crate::api::Config { server: "http://127.0.0.1:9".into(), ..Default::default() });
        let mut p = Playback::web(String::new(), video.display().to_string());
        p.web = false;
        p.second_sub = true;
        p.subtitle_mode = "Default".into();
        p.subtitle_prefs = vec!["en".into()]; // English on the bottom line to start with
        let sock = run_dir().unwrap().join("mpv.sock");
        let quiet: SoundHook = std::sync::Arc::new(|_: &str| {});
        let keys = |list: &'static [&'static str]| {
            let sock = sock.clone();
            async move {
                for k in list {
                    mpv_cmd(&sock, json!(["keypress", k])).await;
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            }
        };
        let prop = |name: &'static str| {
            let sock = sock.clone();
            async move { mpv_cmd(&sock, json!(["get_property", name])).await["data"].clone() }
        };

        let run = tokio::spawn(play(api.clone(), p.clone(), 0.0, None, quiet.clone(), no_ctl()));
        tokio::time::sleep(Duration::from_secs(3)).await;
        // the picker opens on the bottom line's track (English, row 2 after Off)
        keys(&["UP", "RIGHT", "DOWN", "ENTER"]).await; // 简体中文 on top
        assert_eq!(prop("secondary-sid").await, 2);
        keys(&["DOWN", "LEFT", "ENTER"]).await; // 繁體中文 at the bottom
        assert_eq!(prop("sid").await, 3);
        keys(&["UP", "ENTER"]).await; // 简体中文 to the bottom: the lines swap
        assert_eq!((prop("sid").await, prop("secondary-sid").await), (json!(2), json!(3)));
        keys(&["BS"]).await; // closes the picker, not the video
        assert_eq!(prop("sid").await, 2, "still playing");
        tokio::time::sleep(Duration::from_millis(2500)).await;
        mpv_cmd(&sock, json!(["quit"])).await;
        let out = run.await.unwrap().unwrap();
        assert_eq!(out.sub_pick.map(|p| p.label), Some("简体中文".into()));
        assert_eq!(out.top_pick.clone().map(|p| p.label), Some("繁體中文".into()));

        // the next episode starts with the same pair
        p.remembered_sub = Some(SubPick { label: "简体中文".into(), lang: "chi".into(), ..Default::default() });
        p.remembered_top = out.top_pick;
        let run = tokio::spawn(play(api.clone(), p.clone(), 0.0, None, quiet.clone(), no_ctl()));
        tokio::time::sleep(Duration::from_secs(3)).await;
        let pair = (prop("sid").await, prop("secondary-sid").await);
        mpv_cmd(&sock, json!(["quit"])).await;
        run.await.unwrap().unwrap();
        assert_eq!(pair, (json!(2), json!(3)));

        // with the second subtitle off, nothing goes on top
        p.second_sub = false;
        let run = tokio::spawn(play(api.clone(), p, 0.0, None, quiet, no_ctl()));
        tokio::time::sleep(Duration::from_secs(3)).await;
        let top = prop("secondary-sid").await;
        mpv_cmd(&sock, json!(["quit"])).await;
        run.await.unwrap().unwrap();
        assert_eq!(top, json!(false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Real mpv: the Up next card appears when the credits start and plays the next episode
    /// when its countdown ends; Back on the card cancels autoplay. Needs mpv and ffmpeg.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn real_mpv_up_next_card() {
        let dir = std::env::temp_dir().join(format!("couchfin-upnext-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let video = dir.join("ep.mkv");
        let ok = std::process::Command::new("ffmpeg")
            .args(["-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc=duration=20:size=320x240:rate=10"])
            .args(["-c:v", "libx264"])
            .arg(&video)
            .status()
            .unwrap();
        assert!(ok.success());
        unsafe { std::env::set_var("COUCHFIN_MPV_ARGS", "--vo=null --ao=null") };
        let api = Jellyfin::new(crate::api::Config { server: "http://127.0.0.1:9".into(), ..Default::default() });
        let mut p = Playback::web(String::new(), video.display().to_string());
        p.web = false;
        p.runtime_sec = 20.0;
        p.segments = vec![crate::api::Segment { kind: "Outro".into(), start: 3.0, end: 20.0 }];
        let quiet: SoundHook = std::sync::Arc::new(|_: &str| {});
        let next = Some("Episode 2".to_string());

        // the card appears at 3 s and counts down 10 s: the next episode is asked for at ~13 s
        let t0 = Instant::now();
        let out = play(api.clone(), p.clone(), 0.0, next.clone(), quiet.clone(), no_ctl()).await.unwrap();
        assert!(out.next_requested, "autoplay from the card");
        assert!(t0.elapsed() < Duration::from_secs(18), "before the video's end: {:?}", t0.elapsed());
        assert!(!out.autoplay_cancelled);

        // Back on the card: the video plays to its end, and autoplay is off for this time
        let sock = run_dir().unwrap().join("mpv.sock");
        let run = tokio::spawn(play(api.clone(), p.clone(), 0.0, next, quiet, no_ctl()));
        tokio::time::sleep(Duration::from_secs(6)).await;
        mpv_cmd(&sock, json!(["keypress", "BS"])).await;
        let out = run.await.unwrap().unwrap();
        assert!(out.autoplay_cancelled);
        assert!(!out.next_requested);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Real mpv: a server that never answers must not hold Couchfin's screen back after the
    /// video (the stop report waits a moment, then finishes on its own). Needs mpv and ffmpeg.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn real_mpv_slow_server_does_not_hold_the_screen() {
        let dir = std::env::temp_dir().join(format!("couchfin-slow-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let video = dir.join("ep.mkv");
        let ok = std::process::Command::new("ffmpeg")
            .args(["-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc=duration=3:size=320x240:rate=10"])
            .args(["-c:v", "libx264"])
            .arg(&video)
            .status()
            .unwrap();
        assert!(ok.success());
        // accepts connections and never replies
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = silent.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut held = vec![];
            for c in silent.incoming().flatten() {
                held.push(c);
            }
        });
        unsafe { std::env::set_var("COUCHFIN_MPV_ARGS", "--vo=null --ao=null") };
        let api =
            Jellyfin::new(crate::api::Config { server: format!("http://127.0.0.1:{port}"), ..Default::default() });
        let mut p = Playback::web(String::new(), video.display().to_string());
        p.web = false;
        let quiet: SoundHook = std::sync::Arc::new(|_: &str| {});
        let t0 = Instant::now();
        play(api, p, 0.0, None, quiet, no_ctl()).await.unwrap();
        assert!(t0.elapsed() < Duration::from_secs(9), "back after {:?}", t0.elapsed());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn conversion_follows_the_setting() {
        let p = playback("hevc", 1080);
        assert_eq!(conversion(&p, "never"), None);
        assert!(conversion(&p, "always").is_some());
        // "auto" only converts on a Raspberry Pi (never in tests), and never web videos
        assert_eq!(conversion(&playback("rv40", 1080), "auto"), None);
        assert_eq!(conversion(&Playback::web(String::new(), String::new()), "always"), None);
    }

    #[test]
    fn player_keys_become_mpv_bindings() {
        let conf = input_conf(&PlayerKeys::default());
        assert!(conf.contains("UP          script-binding couchfin/subtitles"));
        assert!(conf.contains("ENTER       script-binding couchfin/controls"));
        let custom = PlayerKeys { up: "volume-up".into(), down: "bogus".into(), ..PlayerKeys::default() };
        let conf = input_conf(&custom);
        assert!(conf.contains("UP          add volume 5"));
        assert!(conf.contains("DOWN        ignore"), "unknown actions do nothing");
    }

    #[test]
    fn earlier_preference_wins() {
        let p = prefs(&["study", "zh", "en"]);
        let study = sub_score(&p, "", "jpn", "/tv/Show/ep01.study.ja.ass");
        let zh = sub_score(&p, "", "chi", "/tv/Show/ep01.zh.ass");
        let en = sub_score(&p, "English", "eng", "");
        assert!(study > zh && zh > en && en > 0);
    }

    #[test]
    fn language_aliases_match() {
        let p = prefs(&["zh"]);
        for code in ["chi", "zho", "chs", "zh-Hans", "zh-TW"] {
            assert!(sub_score(&p, "", code, "") > 0, "{code}");
        }
        assert_eq!(sub_score(&p, "English", "eng", ""), 0);
    }

    #[test]
    fn simplified_and_traditional_chinese_can_be_told_apart() {
        let hans = prefs(&["zh-Hans"]);
        assert!(sub_score(&hans, "简体中文", "chi", "") > 0);
        assert!(sub_score(&hans, "Chinese (Simplified)", "chi", "") > 0);
        assert!(sub_score(&hans, "", "chs", "") > 0);
        assert!(sub_score(&hans, "", "chi", "/tv/Show/ep01.sc.ass") > 0);
        assert_eq!(sub_score(&hans, "繁體中文", "chi", ""), 0);
        assert_eq!(sub_score(&hans, "", "chi", ""), 0, "a plain Chinese track doesn't say");
        assert_eq!(sub_score(&hans, "简繁双语", "chi", ""), 0, "both");
        let hant = prefs(&["zh-Hant"]);
        assert!(sub_score(&hant, "繁體中文", "chi", "") > 0);
        assert!(sub_score(&hant, "Traditional Chinese", "", "") > 0);
        assert!(sub_score(&hant, "", "zh-TW", "") > 0);
        assert!(sub_score(&hant, "", "chi", "/tv/Show/ep01.cht.ass") > 0);
        assert_eq!(sub_score(&hant, "简体中文", "chi", ""), 0);
        // the usual order: Traditional, else any Chinese
        let p = prefs(&["zh-Hant", "zh"]);
        assert!(sub_score(&p, "繁體中文", "chi", "") > sub_score(&p, "简体中文", "chi", ""));
        assert!(sub_score(&p, "简体中文", "chi", "") > 0);
    }

    #[test]
    fn title_words_not_substrings() {
        // "en" must not match "Opening"
        assert!(!pref_matches("en", "Opening Song", "", ""));
        assert!(pref_matches("en", "Full (en)", "", ""));
        assert!(pref_matches("中英", "中英双语", "", ""));
    }

    #[test]
    fn full_subs_beat_signs_and_songs() {
        let p = prefs(&["en"]);
        assert!(sub_score(&p, "English", "eng", "") > sub_score(&p, "Signs & Songs", "eng", ""));
    }

    #[test]
    fn labels_from_file_names() {
        let t = |path: &str, lang: &str| SubTrack {
            url: String::new(),
            title: String::new(),
            lang: lang.into(),
            path: path.into(),
        };
        assert_eq!(sub_label(&t("/a/Ep 01.study.ja.ass", ""), 0), "Study · 日本語");
        assert_eq!(sub_label(&t("/a/Ep 01.zh.srt", "chi"), 0), "中文");
        assert_eq!(sub_label(&t("/a/Ep 01.srt", ""), 2), "Subtitles 3");
        let titled = SubTrack { title: "study".into(), lang: "jpn".into(), ..t("", "") };
        assert_eq!(sub_label(&titled, 0), "Study · 日本語");
        let english = SubTrack { title: "English subs".into(), lang: "eng".into(), ..t("", "") };
        assert_eq!(sub_label(&english, 0), "English subs");
        let two = [t("/a/x.zh.srt", ""), t("/a/x.chs.srt", "")];
        let labels: Vec<String> = unique_labels(&two).into_iter().map(|(l, _)| l).collect();
        assert_eq!(labels, ["中文", "中文 2"]);
    }
}
