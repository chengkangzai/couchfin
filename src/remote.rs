//! Settings → Remote: learning a remote's buttons.
//!
//! Couchfin only sees a handful of keys (arrows, Enter, Esc/Backspace, Home, Menu); mpv sees
//! a few more. Many remotes send something else for OK, Back, Home or Menu, and media keys
//! often never reach an app at all. The `couchfin-remote` helper reads the remotes below the
//! apps: here we ask the viewer to press each button, and the helper then turns the buttons
//! that arrive as something else into the key Couchfin expects — while Couchfin runs.
//!
//! The wizard only listens to the helper's raw feed (never to Couchfin's own keys), so a
//! button Couchfin can't see can still be learned, and the summary is driven with the buttons
//! just learned.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// A button the wizard asks for: what it's called, the key it should become, and the keys
/// that already work as it (measured on a Pi: what Couchfin's `key()` and mpv receive).
pub struct Step {
    pub id: &'static str,
    pub label: &'static str,
    /// what's printed on the button in the drawing
    pub glyph: &'static str,
    pub target: &'static str,
    pub accept: &'static [&'static str],
}

pub const STEPS: &[Step] = &[
    Step { id: "up", label: "Up", glyph: "▲", target: "KEY_UP", accept: &["KEY_UP"] },
    Step { id: "down", label: "Down", glyph: "▼", target: "KEY_DOWN", accept: &["KEY_DOWN"] },
    Step { id: "left", label: "Left", glyph: "◀", target: "KEY_LEFT", accept: &["KEY_LEFT"] },
    Step { id: "right", label: "Right", glyph: "▶", target: "KEY_RIGHT", accept: &["KEY_RIGHT"] },
    Step { id: "ok", label: "OK", glyph: "OK", target: "KEY_ENTER", accept: &["KEY_ENTER", "KEY_KPENTER"] },
    Step { id: "back", label: "Back", glyph: "↩", target: "KEY_ESC", accept: &["KEY_ESC", "KEY_BACKSPACE"] },
    Step { id: "home", label: "Home", glyph: "⌂", target: "KEY_HOME", accept: &["KEY_HOME"] },
    // the "Menu" key apps see is xkb's Menu, which is evdev's KEY_COMPOSE (KEY_MENU isn't)
    Step { id: "menu", label: "Menu", glyph: "≡", target: "KEY_COMPOSE", accept: &["KEY_COMPOSE"] },
    Step {
        id: "playpause",
        label: "Play / pause",
        glyph: "▶‖",
        target: "KEY_PLAYPAUSE",
        accept: &["KEY_PLAYPAUSE", "KEY_PLAY"],
    },
    Step { id: "stop", label: "Stop", glyph: "■", target: "KEY_STOPCD", accept: &["KEY_STOPCD"] },
    Step { id: "rewind", label: "Rewind", glyph: "◀◀", target: "KEY_REWIND", accept: &["KEY_REWIND"] },
    Step {
        id: "ffwd", label: "Fast forward", glyph: "▶▶", target: "KEY_FASTFORWARD", accept: &["KEY_FASTFORWARD"]
    },
    Step { id: "volup", label: "Volume up", glyph: "+", target: "KEY_VOLUMEUP", accept: &["KEY_VOLUMEUP"] },
    Step { id: "voldown", label: "Volume down", glyph: "−", target: "KEY_VOLUMEDOWN", accept: &["KEY_VOLUMEDOWN"] },
];

/// The arrows and OK: every remote has them, so they can't be skipped. Once OK is known,
/// pressing it skips a button the remote doesn't have.
const REQUIRED: usize = 5;
const OK: usize = 4;

pub const SUMMARY_OPTIONS: [&str; 3] = ["Save", "Start over", "Cancel"];

/// Back twice within this leaves the wizard at any point.
const BACK_TWICE: std::time::Duration = std::time::Duration::from_millis(1500);
/// One press reaches us twice (the helper's feed and Couchfin's own keys): closer than this
/// counts once.
const SAME_PRESS: std::time::Duration = std::time::Duration::from_millis(150);
/// The OK that pressed Start also comes through the helper's feed just after: not a button.
const START_ECHO: std::time::Duration = std::time::Duration::from_millis(500);

/// One button press as the helper reports it: which device, and the evdev key name.
#[derive(Clone, Debug, PartialEq)]
pub struct Raw {
    pub device: String,
    pub key: String,
}

impl Raw {
    pub fn new(device: &str, key: &str) -> Raw {
        Raw { device: device.into(), key: key.into() }
    }
}

/// A mapping entry, as the helper stores it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Button {
    pub device: String,
    pub from: String,
    pub to: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    /// how it works, with Start / Not now (driven by Couchfin's own keys: if you got here by
    /// mistake, the keys that brought you here take you out)
    Intro {
        focus: usize,
    },
    Learning,
    Summary {
        focus: usize,
    },
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Continue,
    Save(Vec<Button>),
    Cancel,
}

pub struct Wizard {
    pub i: usize,
    pub got: Vec<Option<Raw>>,
    pub phase: Phase,
    /// a one-line note for the screen ("That button is already Up")
    pub msg: String,
    existing: Vec<Button>,
    started: Option<std::time::Instant>,
    last_back: Option<std::time::Instant>,
}

impl Wizard {
    /// `existing`: the mapping saved before, kept for remotes not used this time.
    pub fn new(existing: Vec<Button>) -> Wizard {
        Wizard {
            i: 0,
            got: vec![None; STEPS.len()],
            phase: Phase::Intro { focus: 0 },
            msg: String::new(),
            existing,
            started: None,
            last_back: None,
        }
    }

    /// From the intro to the first button.
    pub fn begin(&mut self, now: std::time::Instant) {
        self.phase = Phase::Learning;
        self.started = Some(now);
    }

    /// A Back press (from either source): twice in a row leaves.
    fn back_signal(&mut self, now: std::time::Instant) -> Outcome {
        if let Some(t) = self.last_back {
            let gap = now.saturating_duration_since(t);
            if gap < SAME_PRESS {
                return Outcome::Continue;
            }
            if gap < BACK_TWICE {
                return Outcome::Cancel;
            }
        }
        self.last_back = Some(now);
        Outcome::Continue
    }

    /// Couchfin's own keys. They drive the intro; while learning only Back counts (twice
    /// leaves), since the helper reports every button anyway.
    pub fn app_key(&mut self, k: &str, now: std::time::Instant) -> Outcome {
        match self.phase {
            Phase::Intro { focus } => match k {
                "left" | "up" => self.phase = Phase::Intro { focus: 0 },
                "right" | "down" => self.phase = Phase::Intro { focus: 1 },
                "ok" if focus == 0 => self.begin(now),
                "ok" | "back" | "home" => return Outcome::Cancel,
                _ => {}
            },
            Phase::Learning => {
                if k == "back" {
                    return self.back_signal(now);
                }
            }
            Phase::Summary { .. } => {
                if k == "back" {
                    return Outcome::Cancel;
                }
            }
        }
        Outcome::Continue
    }

    /// the saved mapping arrived (the wizard opens before the helper answers)
    pub fn set_existing(&mut self, existing: Vec<Button>) {
        self.existing = existing;
    }

    fn step_of(&self, raw: &Raw) -> Option<usize> {
        self.got.iter().position(|g| g.as_ref() == Some(raw))
    }

    pub fn can_skip(&self) -> bool {
        self.i >= REQUIRED && self.got[OK].is_some()
    }

    fn advance(&mut self) {
        self.i += 1;
        if self.i >= STEPS.len() {
            self.phase = Phase::Summary { focus: 0 };
        }
    }

    pub fn press(&mut self, raw: Raw) -> Outcome {
        self.press_at(raw, std::time::Instant::now())
    }

    pub fn press_at(&mut self, raw: Raw, now: std::time::Instant) -> Outcome {
        match self.phase {
            Phase::Intro { .. } => Outcome::Continue,
            Phase::Learning => {
                if self.started.is_some_and(|t| now.saturating_duration_since(t) < START_ECHO) {
                    return Outcome::Continue;
                }
                if self.got[5].as_ref() == Some(&raw) && self.back_signal(now) == Outcome::Cancel {
                    return Outcome::Cancel;
                }
                match self.step_of(&raw) {
                    Some(OK) if self.can_skip() => {
                        self.msg = format!("Skipped {}", STEPS[self.i].label);
                        self.advance();
                    }
                    Some(j) => self.msg = format!("That button is already {}", STEPS[j].label),
                    None => {
                        self.msg.clear();
                        self.got[self.i] = Some(raw);
                        self.advance();
                    }
                }
                Outcome::Continue
            }
            Phase::Summary { focus } => {
                let n = SUMMARY_OPTIONS.len();
                match self.step_of(&raw).map(|j| STEPS[j].id) {
                    Some("left" | "up") => self.phase = Phase::Summary { focus: focus.saturating_sub(1) },
                    Some("right" | "down") => self.phase = Phase::Summary { focus: (focus + 1).min(n - 1) },
                    Some("back") => return Outcome::Cancel,
                    Some("ok") => match focus {
                        0 => return Outcome::Save(self.mapping()),
                        1 => {
                            *self = Wizard::new(std::mem::take(&mut self.existing));
                            self.phase = Phase::Learning;
                        }
                        _ => return Outcome::Cancel,
                    },
                    _ => {}
                }
                Outcome::Continue
            }
        }
    }

    /// The new mapping: buttons that arrive as something else become their key. Remotes used
    /// in this run are replaced whole; others keep what they had.
    pub fn mapping(&self) -> Vec<Button> {
        let used: Vec<&str> = self.got.iter().flatten().map(|r| r.device.as_str()).collect();
        let mut out: Vec<Button> =
            self.existing.iter().filter(|b| !used.contains(&b.device.as_str())).cloned().collect();
        for (s, g) in STEPS.iter().zip(&self.got) {
            if let Some(r) = g
                && !s.accept.contains(&r.key.as_str())
            {
                out.push(Button { device: r.device.clone(), from: r.key.clone(), to: s.target.into() });
            }
        }
        out
    }

    /// What the summary shows for each button.
    pub fn summary(&self) -> Vec<(&'static Step, String)> {
        STEPS
            .iter()
            .zip(&self.got)
            .map(|(s, g)| {
                let v = match g {
                    None => "Skipped".to_string(),
                    Some(r) if s.accept.contains(&r.key.as_str()) => "Works as it is".to_string(),
                    Some(r) => format!("Learned ({})", pretty_key(&r.key)),
                };
                (s, v)
            })
            .collect()
    }
}

/// "KEY_SELECT" -> "Select"
pub fn pretty_key(k: &str) -> String {
    let k = k.strip_prefix("KEY_").unwrap_or(k).to_lowercase().replace('_', " ");
    let mut c = k.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// The helper's socket.
pub fn sock_path() -> std::path::PathBuf {
    std::env::var_os("COUCHFIN_REMOTE_SOCK").map_or_else(|| "/run/couchfin-remote/sock".into(), Into::into)
}

/// What the helper says while the wizard is open.
#[derive(Debug)]
pub enum Msg {
    Key(Raw),
    Map(Vec<Button>),
    /// a command went through (the last one sent: learn, or a save)
    Ok,
    Error(String),
    Closed,
    /// the remote's power button (only on Couchfin's standing connection)
    Power,
}

pub fn parse(line: &str) -> Option<Msg> {
    let v: Value = serde_json::from_str(line).ok()?;
    if v["event"] == "power" {
        return Some(Msg::Power);
    }
    if v["event"] == "key" {
        return Some(Msg::Key(Raw::new(v["device"].as_str()?, v["key"].as_str()?)));
    }
    if let Some(m) = v.get("map") {
        return Some(Msg::Map(serde_json::from_value(m.clone()).unwrap_or_default()));
    }
    if let Some(e) = v["error"].as_str() {
        return Some(Msg::Error(e.into()));
    }
    (v["ok"] == true).then_some(Msg::Ok)
}

pub fn set_cmd(map: &[Button]) -> String {
    json!({ "cmd": "set", "map": map }).to_string()
}

static HELPER_UP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the couchfin-remote helper is running (Couchfin stays connected to it).
pub fn helper_up() -> bool {
    HELPER_UP.load(std::sync::atomic::Ordering::Relaxed)
}

/// Couchfin's standing connection: while it's open the helper applies the learned buttons,
/// and it goes away by itself when Couchfin exits (Kodi and other apps get the remote as it
/// is). Reconnects if the helper (re)starts. `on_map` gets the saved mapping, `on_power` each
/// press of a remote's power button.
pub async fn hold(on_map: impl Fn(Vec<Button>) + Send + 'static, on_power: impl Fn() + Send + 'static) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    loop {
        if let Ok(s) = tokio::net::UnixStream::connect(sock_path()).await {
            let (r, mut w) = s.into_split();
            if w.write_all(b"{\"cmd\":\"hold\"}\n{\"cmd\":\"get\"}\n").await.is_ok() {
                HELPER_UP.store(true, std::sync::atomic::Ordering::Relaxed);
                let mut lines = BufReader::new(r).lines();
                while let Ok(Some(l)) = lines.next_line().await {
                    match parse(&l) {
                        Some(Msg::Map(m)) => on_map(m),
                        Some(Msg::Power) => on_power(),
                        _ => {}
                    }
                }
            }
            HELPER_UP.store(false, std::sync::atomic::Ordering::Relaxed);
        }
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    }
}

/// A wizard's own connection: the saved mapping, then every button press. Lines sent on the
/// returned channel go to the helper; dropping it ends the session.
pub async fn session(mut cmds: tokio::sync::mpsc::UnboundedReceiver<String>, on_msg: impl Fn(Msg) + Send + 'static) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let Ok(s) = tokio::net::UnixStream::connect(sock_path()).await else {
        on_msg(Msg::Error("the couchfin-remote helper isn't running".into()));
        return;
    };
    let (r, mut w) = s.into_split();
    if w.write_all(b"{\"cmd\":\"get\"}\n{\"cmd\":\"learn\"}\n").await.is_err() {
        on_msg(Msg::Closed);
        return;
    }
    let mut lines = BufReader::new(r).lines();
    loop {
        tokio::select! {
            c = cmds.recv() => match c {
                Some(line) => {
                    if w.write_all((line + "\n").as_bytes()).await.is_err() {
                        on_msg(Msg::Closed);
                        return;
                    }
                }
                None => return, // the wizard closed
            },
            l = lines.next_line() => match l {
                Ok(Some(l)) => {
                    if let Some(m) = parse(&l) {
                        on_msg(m);
                    }
                }
                _ => {
                    on_msg(Msg::Closed);
                    return;
                }
            },
        }
    }
}

/// Sends one command and waits for the helper's answer.
pub async fn send_once(line: String) -> Result<(), String> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let s = tokio::net::UnixStream::connect(sock_path()).await.map_err(|e| e.to_string())?;
    let (r, mut w) = s.into_split();
    w.write_all((line + "\n").as_bytes()).await.map_err(|e| e.to_string())?;
    match BufReader::new(r).lines().next_line().await {
        Ok(Some(l)) => match parse(&l) {
            Some(Msg::Ok) => Ok(()),
            Some(Msg::Error(e)) => Err(e),
            _ => Err("unexpected answer".into()),
        },
        _ => Err("no answer".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn r(key: &str) -> Raw {
        Raw::new("Air remote", key)
    }

    /// presses the remote's usual buttons for the required steps: arrows, and OK = KEY_SELECT
    fn learning() -> Wizard {
        let mut w = Wizard::new(vec![]);
        w.begin(Instant::now() - Duration::from_secs(1));
        w
    }

    fn learn_required(w: &mut Wizard) {
        for k in ["KEY_UP", "KEY_DOWN", "KEY_LEFT", "KEY_RIGHT", "KEY_SELECT"] {
            assert_eq!(w.press(r(k)), Outcome::Continue);
        }
    }

    #[test]
    fn each_press_is_learned_for_the_button_asked_for() {
        let mut w = learning();
        learn_required(&mut w);
        assert_eq!(w.i, 5);
        assert_eq!(w.got[4], Some(r("KEY_SELECT")));
        assert_eq!(STEPS[w.i].id, "back");
    }

    #[test]
    fn the_same_button_twice_is_not_learned_again() {
        let mut w = learning();
        w.press(r("KEY_UP"));
        w.press(r("KEY_UP"));
        assert_eq!(w.i, 1, "still asking for Down");
        assert_eq!(w.msg, "That button is already Up");
    }

    #[test]
    fn ok_skips_a_button_the_remote_does_not_have() {
        let mut w = learning();
        // before OK is known, nothing can be skipped
        assert!(!w.can_skip());
        learn_required(&mut w);
        assert!(w.can_skip());
        w.press(r("KEY_SELECT")); // no Back button
        assert_eq!(w.got[5], None);
        assert_eq!(STEPS[w.i].id, "home");
    }

    #[test]
    fn only_buttons_that_arrive_as_something_else_are_mapped() {
        let mut w = learning();
        learn_required(&mut w);
        w.press(r("KEY_BACK")); // Back
        w.press(r("KEY_HOME")); // Home already works
        while w.phase == Phase::Learning {
            w.press(r("KEY_SELECT")); // skip the rest
        }
        let m = w.mapping();
        assert_eq!(
            m,
            vec![
                Button { device: "Air remote".into(), from: "KEY_SELECT".into(), to: "KEY_ENTER".into() },
                Button { device: "Air remote".into(), from: "KEY_BACK".into(), to: "KEY_ESC".into() },
            ]
        );
        let sum: Vec<(&str, String)> = w.summary().into_iter().map(|(s, v)| (s.label, v)).collect();
        assert_eq!(sum[6], ("Home", "Works as it is".to_string()));
        assert_eq!(sum[4], ("OK", "Learned (Select)".to_string()));
        assert_eq!(sum[7], ("Menu", "Skipped".to_string()));
    }

    #[test]
    fn the_summary_is_driven_by_the_learned_buttons() {
        let mut w = learning();
        learn_required(&mut w);
        while w.phase == Phase::Learning {
            w.press(r("KEY_SELECT"));
        }
        assert_eq!(w.phase, Phase::Summary { focus: 0 });
        w.press(r("KEY_RIGHT"));
        assert_eq!(w.phase, Phase::Summary { focus: 1 });
        w.press(r("KEY_SELECT")); // Start over
        assert_eq!((w.i, w.phase), (0, Phase::Learning));
        assert!(w.got.iter().all(Option::is_none));
    }

    #[test]
    fn save_and_cancel_from_the_summary() {
        let mut w = learning();
        learn_required(&mut w);
        while w.phase == Phase::Learning {
            w.press(r("KEY_SELECT"));
        }
        assert!(matches!(w.press(r("KEY_SELECT")), Outcome::Save(m) if m.len() == 1));
        let mut w = learning();
        learn_required(&mut w);
        while w.phase == Phase::Learning {
            w.press(r("KEY_SELECT"));
        }
        w.press(r("KEY_RIGHT"));
        w.press(r("KEY_RIGHT"));
        assert_eq!(w.press(r("KEY_SELECT")), Outcome::Cancel);
    }

    #[test]
    fn other_remotes_keep_their_mapping() {
        let tv = Button { device: "cec-tv-remote".into(), from: "KEY_MENU".into(), to: "KEY_COMPOSE".into() };
        let old_air = Button { device: "Air remote".into(), from: "KEY_OK".into(), to: "KEY_ENTER".into() };
        let mut w = Wizard::new(vec![tv.clone(), old_air]);
        w.begin(Instant::now() - Duration::from_secs(1));
        learn_required(&mut w);
        while w.phase == Phase::Learning {
            w.press(r("KEY_SELECT"));
        }
        let m = w.mapping();
        assert!(m.contains(&tv), "the TV remote wasn't used this time");
        assert!(!m.iter().any(|b| b.from == "KEY_OK"), "the air remote's old mapping is replaced");
    }

    #[test]
    fn the_intro_is_left_with_the_keys_that_opened_it() {
        let t = Instant::now();
        let mut w = Wizard::new(vec![]);
        assert_eq!(w.press_at(r("KEY_UP"), t), Outcome::Continue);
        assert!(w.got.iter().all(Option::is_none), "nothing is learned on the intro");
        w.app_key("right", t);
        assert_eq!(w.phase, Phase::Intro { focus: 1 });
        assert_eq!(w.app_key("ok", t), Outcome::Cancel, "Not now");
        let mut w = Wizard::new(vec![]);
        assert_eq!(w.app_key("back", t), Outcome::Cancel);
    }

    #[test]
    fn the_ok_that_pressed_start_is_not_learned() {
        let t = Instant::now();
        let mut w = Wizard::new(vec![]);
        w.app_key("ok", t);
        assert_eq!(w.phase, Phase::Learning);
        w.press_at(r("KEY_ENTER"), t + Duration::from_millis(40)); // its echo from the helper
        assert_eq!(w.i, 0);
        w.press_at(r("KEY_UP"), t + Duration::from_secs(1));
        assert_eq!(w.i, 1);
    }

    #[test]
    fn back_twice_leaves_at_any_time() {
        let t = Instant::now();
        let mut w = learning();
        w.press_at(r("KEY_UP"), t);
        // one Back press comes in twice (Couchfin's key and the helper's feed): still here
        assert_eq!(w.app_key("back", t), Outcome::Continue);
        assert_eq!(w.app_key("back", t + Duration::from_millis(20)), Outcome::Continue);
        // a second press soon after leaves
        assert_eq!(w.app_key("back", t + Duration::from_millis(600)), Outcome::Cancel);
        // pressed far apart, it doesn't
        let mut w = learning();
        w.app_key("back", t);
        assert_eq!(w.app_key("back", t + Duration::from_secs(3)), Outcome::Continue);
    }

    #[test]
    fn a_learned_back_that_couchfin_cannot_see_leaves_too() {
        let t = Instant::now();
        let mut w = learning();
        learn_required(&mut w);
        w.press_at(r("KEY_BACK"), t); // learned as Back
        assert_eq!(w.press_at(r("KEY_BACK"), t + Duration::from_secs(2)), Outcome::Continue);
        assert_eq!(w.press_at(r("KEY_BACK"), t + Duration::from_millis(2500)), Outcome::Cancel);
    }

    #[test]
    fn helper_lines_are_understood() {
        assert!(matches!(
            parse(r#"{"event":"key","device":"Air remote","key":"KEY_SELECT"}"#),
            Some(Msg::Key(k)) if k == r("KEY_SELECT")
        ));
        assert!(matches!(parse(r#"{"map":[],"devices":[]}"#), Some(Msg::Map(m)) if m.is_empty()));
        assert!(matches!(parse(r#"{"error":"nope"}"#), Some(Msg::Error(e)) if e == "nope"));
        assert!(matches!(parse(r#"{"ok":true}"#), Some(Msg::Ok)));
        assert!(parse("garbage").is_none());
        assert_eq!(pretty_key("KEY_PLAYPAUSE"), "Playpause");
    }
}
