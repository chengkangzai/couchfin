//! couchfin-remote: makes any remote's buttons work in Couchfin.
//!
//! Many remotes send buttons that apps never see (KEY_SELECT for OK, KEY_HOMEPAGE, KEY_MENU,
//! media keys under Wayland, ...). This small system service reads the input devices, and
//! while Couchfin runs it turns the buttons learned in Couchfin's Settings → Remote into the
//! keys Couchfin and mpv understand. When Couchfin isn't running (Kodi, a browser, ...) the
//! remotes are left exactly as they are.
//!
//! It needs to read /dev/input and write /dev/uinput, so it runs as root (see
//! contrib/couchfin-remote.service). Couchfin talks to it over a Unix socket that only the
//! service's group can open.
//!
//! Socket protocol: one JSON object per line.
//!   {"cmd":"hold"}             apply the mapping until this connection closes (Couchfin does this)
//!   {"cmd":"learn"}            send every button press as {"event":"key","device":..,"key":..}
//!   {"cmd":"get"}              -> {"map":[..],"devices":[..]}
//!   {"cmd":"set","map":[..]}   save a new mapping -> {"ok":true} or {"error":".."}
//!
//! Mapping file (default /etc/couchfin/remote.json):
//!   {"buttons":[{"device":"Air remote","from":"KEY_SELECT","to":"KEY_ENTER"}]}
//!
//! `couchfin-remote --reset` empties the mapping file (then restart the service).

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("couchfin-remote only runs on Linux.");
    std::process::exit(1);
}

#[cfg(target_os = "linux")]
fn main() {
    linux::main();
}

#[cfg(target_os = "linux")]
mod linux {
    use evdev::{
        AbsoluteAxisCode, AttributeSet, Device, EventSummary, EventType, InputEvent, KeyCode, uinput::VirtualDevice,
    };
    use serde::{Deserialize, Serialize};
    use serde_json::{Value, json};
    use std::collections::{BTreeSet, HashMap, HashSet};
    use std::path::{Path, PathBuf};
    use std::str::FromStr;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::sync::{mpsc, watch};

    /// The name of our own virtual keyboard; never read back (that would loop).
    const VIRTUAL_NAME: &str = "couchfin-remote";

    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct Button {
        pub device: String,
        pub from: String,
        pub to: String,
    }

    #[derive(Default, Serialize, Deserialize)]
    struct MapFile {
        #[serde(default)]
        buttons: Vec<Button>,
        /// Apply the mapping all the time, not only while Couchfin runs.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        always: bool,
    }

    struct State {
        map: MapFile,
        holders: usize,
        learners: Vec<mpsc::UnboundedSender<String>>,
        devices: HashSet<PathBuf>,
        names: BTreeSet<String>,
    }

    impl State {
        fn active(&self) -> bool {
            self.map.always || self.holders > 0
        }
        /// device's translation table while the mapping applies (None = leave it alone)
        fn table_for(&self, device: &str) -> Option<HashMap<u16, u16>> {
            if !self.active() {
                return None;
            }
            let t: HashMap<u16, u16> = self
                .map
                .buttons
                .iter()
                .filter(|b| b.device == device)
                .filter_map(|b| Some((KeyCode::from_str(&b.from).ok()?.code(), KeyCode::from_str(&b.to).ok()?.code())))
                .collect();
            (!t.is_empty()).then_some(t)
        }
    }

    type Shared = Arc<Mutex<State>>;

    struct Out {
        dev: VirtualDevice,
        down: HashSet<u16>,
    }

    impl Out {
        fn key(&mut self, code: u16, value: i32) {
            match value {
                1 => {
                    self.down.insert(code);
                }
                0 => {
                    self.down.remove(&code);
                }
                _ => {}
            }
            let ev = InputEvent::new(EventType::KEY.0, code, value);
            if let Err(e) = self.dev.emit(&[ev]) {
                eprintln!("couchfin-remote: sending a key: {e}");
            }
        }
        /// lets go of every key we pressed (when a remote is released or we stop)
        fn release_all(&mut self) {
            for code in std::mem::take(&mut self.down) {
                let _ = self.dev.emit(&[InputEvent::new(EventType::KEY.0, code, 0)]);
            }
        }
    }

    fn load(path: &Path) -> MapFile {
        match std::fs::read_to_string(path) {
            Ok(s) => match serde_json::from_str::<MapFile>(&s) {
                Ok(m) => m,
                Err(e) => {
                    eprintln!("couchfin-remote: {} is not valid ({e}); no buttons are changed", path.display());
                    MapFile::default()
                }
            },
            Err(_) => MapFile::default(),
        }
    }

    fn save(path: &Path, m: &MapFile) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(m)? + "\n")?;
        std::fs::rename(&tmp, path)
    }

    /// Checks a mapping sent by Couchfin: known key names, one target per button.
    pub fn validate(buttons: &[Button]) -> Result<(), String> {
        let mut seen = HashSet::new();
        for b in buttons {
            for k in [&b.from, &b.to] {
                if KeyCode::from_str(k).is_err() {
                    return Err(format!("unknown key {k}"));
                }
            }
            if !seen.insert((&b.device, &b.from)) {
                return Err(format!("{} on {} is mapped twice", b.from, b.device));
            }
        }
        Ok(())
    }

    /// A game controller: it has the bottom face button every pad has (A / Cross; also BTN_GAMEPAD).
    fn is_gamepad(d: &Device) -> bool {
        d.name() != Some(VIRTUAL_NAME) && d.supported_keys().is_some_and(|k| k.contains(KeyCode::BTN_SOUTH))
    }

    /// A pad's buttons, as the keys Couchfin and its player understand. The same on every
    /// pad, so nothing needs learning: positions, not letters (Xbox A, PlayStation ✕ and the
    /// bottom button of any pad are BTN_SOUTH).
    pub const PAD_KEYS: &[(KeyCode, KeyCode)] = &[
        (KeyCode::BTN_SOUTH, KeyCode::KEY_ENTER),
        (KeyCode::BTN_EAST, KeyCode::KEY_ESC),
        (KeyCode::BTN_NORTH, KeyCode::KEY_COMPOSE),
        (KeyCode::BTN_WEST, KeyCode::KEY_PLAYPAUSE),
        (KeyCode::BTN_START, KeyCode::KEY_PLAYPAUSE),
        (KeyCode::BTN_SELECT, KeyCode::KEY_COMPOSE),
        (KeyCode::BTN_MODE, KeyCode::KEY_HOME),
        (KeyCode::BTN_TL, KeyCode::KEY_REWIND),
        (KeyCode::BTN_TR, KeyCode::KEY_FASTFORWARD),
        (KeyCode::BTN_DPAD_UP, KeyCode::KEY_UP),
        (KeyCode::BTN_DPAD_DOWN, KeyCode::KEY_DOWN),
        (KeyCode::BTN_DPAD_LEFT, KeyCode::KEY_LEFT),
        (KeyCode::BTN_DPAD_RIGHT, KeyCode::KEY_RIGHT),
    ];

    /// Where a stick or hat points now, on one axis: -1, 0 or 1. A stick has to go past
    /// 60% of its travel to count and back under 30% to let go, so it doesn't flicker.
    pub fn axis_dir(value: i32, min: i32, max: i32, was: i8) -> i8 {
        if max - min <= 2 {
            return value.signum() as i8; // a hat (the D-pad on many pads): -1, 0, 1
        }
        let mid = (min + max) as f32 / 2.0;
        let half = (max - min) as f32 / 2.0;
        let x = (value as f32 - mid) / half;
        let on = if was != 0 { 0.3 } else { 0.6 };
        if x <= -on {
            -1
        } else if x >= on {
            1
        } else {
            0
        }
    }

    /// Reads a game controller. While Couchfin runs it's taken over and its buttons and
    /// stick become arrow keys, OK, Back…; otherwise (RetroArch, Kodi) it's left alone.
    async fn watch_pad(
        dev: Device,
        path: PathBuf,
        st: Shared,
        out: Arc<Mutex<Out>>,
        mut changed: watch::Receiver<u64>,
    ) {
        let name = dev.name().unwrap_or("").to_string();
        let ranges: HashMap<u16, (i32, i32)> = dev
            .get_absinfo()
            .map(|it| it.map(|(a, i)| (a.0, (i.minimum(), i.maximum()))).collect())
            .unwrap_or_default();
        eprintln!("couchfin-remote: game controller {name}");
        st.lock().unwrap().names.insert(name.clone());
        let Ok(mut stream) = dev.into_event_stream() else {
            st.lock().unwrap().devices.remove(&path);
            return;
        };
        let keys: HashMap<u16, u16> = PAD_KEYS.iter().map(|(f, t)| (f.code(), t.code())).collect();
        // (axis, direction) -> arrow key
        let arrow = |axis: u16, d: i8| -> Option<u16> {
            let x = [AbsoluteAxisCode::ABS_X.0, AbsoluteAxisCode::ABS_HAT0X.0].contains(&axis);
            let y = [AbsoluteAxisCode::ABS_Y.0, AbsoluteAxisCode::ABS_HAT0Y.0].contains(&axis);
            Some(match (x, y, d) {
                (true, _, -1) => KeyCode::KEY_LEFT.code(),
                (true, _, 1) => KeyCode::KEY_RIGHT.code(),
                (_, true, -1) => KeyCode::KEY_UP.code(),
                (_, true, 1) => KeyCode::KEY_DOWN.code(),
                _ => return None,
            })
        };
        let mut grabbed = false;
        let mut dirs: HashMap<u16, i8> = HashMap::new();
        let mut pressed: HashSet<u16> = HashSet::new();
        loop {
            let want = st.lock().unwrap().active();
            if want != grabbed {
                let r = if want { stream.device_mut().grab() } else { stream.device_mut().ungrab() };
                match r {
                    Ok(()) => {
                        if !want {
                            let mut o = out.lock().unwrap();
                            for c in pressed.drain() {
                                o.key(c, 0);
                            }
                            dirs.clear();
                        }
                        eprintln!("couchfin-remote: {} {name}", if want { "mapping" } else { "released" });
                        grabbed = want;
                    }
                    Err(e) => eprintln!("couchfin-remote: {name}: {e}"),
                }
            }
            let ev = tokio::select! {
                r = stream.next_event() => match r {
                    Ok(ev) => ev,
                    Err(_) => break, // unplugged or switched off
                },
                r = changed.changed() => {
                    if r.is_err() { break; }
                    continue;
                }
            };
            if !grabbed {
                continue;
            }
            let send = |code: u16, value: i32, pressed: &mut HashSet<u16>| {
                if value == 1 {
                    pressed.insert(code);
                } else if value == 0 {
                    pressed.remove(&code);
                }
                out.lock().unwrap().key(code, value);
            };
            match ev.destructure() {
                EventSummary::Key(_, key, value) => {
                    if let Some(&to) = keys.get(&key.code()) {
                        send(to, value, &mut pressed);
                    }
                }
                EventSummary::AbsoluteAxis(_, axis, value) => {
                    let a = axis.0;
                    let Some(&(min, max)) = ranges.get(&a) else { continue };
                    let was = dirs.get(&a).copied().unwrap_or(0);
                    let now = axis_dir(value, min, max, was);
                    if now == was {
                        continue;
                    }
                    if let Some(k) = arrow(a, was) {
                        send(k, 0, &mut pressed);
                    }
                    if let Some(k) = arrow(a, now) {
                        send(k, 1, &mut pressed);
                    }
                    dirs.insert(a, now);
                }
                _ => {}
            }
        }
        if !pressed.is_empty() {
            let mut o = out.lock().unwrap();
            for c in pressed {
                o.key(c, 0);
            }
        }
        st.lock().unwrap().devices.remove(&path);
    }

    /// A device worth watching: it has keys (not only mouse buttons) and isn't us.
    fn is_remote(d: &Device) -> bool {
        if d.name() == Some(VIRTUAL_NAME) {
            return false;
        }
        d.supported_keys().is_some_and(|k| k.iter().any(|c| c.code() < 0x100 || c.code() >= 0x160))
    }

    async fn watch_device(path: PathBuf, st: Shared, out: Arc<Mutex<Out>>, mut changed: watch::Receiver<u64>) {
        let Ok(dev) = Device::open(&path) else {
            st.lock().unwrap().devices.remove(&path);
            return;
        };
        if is_gamepad(&dev) {
            return watch_pad(dev, path, st, out, changed).await;
        }
        if !is_remote(&dev) {
            return; // stays in `devices` so it isn't opened again every scan
        }
        let name = dev.name().unwrap_or("").to_string();
        // a device that also moves a pointer or has axes can't be taken over: we only pass keys on
        let keys_only = !dev.supported_events().contains(EventType::RELATIVE)
            && !dev.supported_events().contains(EventType::ABSOLUTE);
        st.lock().unwrap().names.insert(name.clone());
        let Ok(mut stream) = dev.into_event_stream() else {
            st.lock().unwrap().devices.remove(&path);
            return;
        };
        let mut table: Option<HashMap<u16, u16>> = None;
        let mut pressed: HashSet<u16> = HashSet::new();
        loop {
            // take the device over (or give it back) as the mapping comes and goes
            let want = if keys_only { st.lock().unwrap().table_for(&name) } else { None };
            if want.is_some() != table.is_some() {
                let r = if want.is_some() { stream.device_mut().grab() } else { stream.device_mut().ungrab() };
                match r {
                    Ok(()) => {
                        if want.is_none() {
                            // keys still held through us must not stay down
                            let mut o = out.lock().unwrap();
                            for c in pressed.drain() {
                                o.key(c, 0);
                            }
                        }
                        eprintln!("couchfin-remote: {} {name}", if want.is_some() { "mapping" } else { "released" });
                        table = want;
                    }
                    Err(e) => eprintln!("couchfin-remote: {name}: {e}"),
                }
            } else if want.is_some() {
                table = want;
            }
            let ev = tokio::select! {
                r = stream.next_event() => match r {
                    Ok(ev) => ev,
                    Err(_) => break, // unplugged
                },
                r = changed.changed() => {
                    if r.is_err() { break; }
                    continue;
                }
            };
            let EventSummary::Key(_, key, value) = ev.destructure() else { continue };
            let code = key.code();
            if value == 1 {
                let msg = json!({ "event": "key", "device": name, "key": format!("{key:?}") }).to_string();
                st.lock().unwrap().learners.retain(|l| l.send(msg.clone()).is_ok());
            }
            if let Some(t) = &table {
                let to = *t.get(&code).unwrap_or(&code);
                match value {
                    1 => {
                        pressed.insert(to);
                    }
                    0 => {
                        pressed.remove(&to);
                    }
                    _ => {}
                }
                out.lock().unwrap().key(to, value);
            }
        }
        if !pressed.is_empty() {
            let mut o = out.lock().unwrap();
            for c in pressed {
                o.key(c, 0);
            }
        }
        st.lock().unwrap().devices.remove(&path);
    }

    async fn client(sock: tokio::net::UnixStream, st: Shared, map_path: PathBuf, notify: Arc<watch::Sender<u64>>) {
        let (r, mut w) = sock.into_split();
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        let writer = tokio::spawn(async move {
            while let Some(line) = rx.recv().await {
                if w.write_all((line + "\n").as_bytes()).await.is_err() {
                    break;
                }
            }
        });
        let bump = || notify.send_modify(|v| *v += 1);
        let mut holding = false;
        let mut lines = BufReader::new(r).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(cmd) = serde_json::from_str::<Value>(&line) else {
                let _ = tx.send(json!({ "error": "not JSON" }).to_string());
                continue;
            };
            match cmd["cmd"].as_str() {
                Some("hold") if !holding => {
                    holding = true;
                    st.lock().unwrap().holders += 1;
                    bump();
                    let _ = tx.send(json!({ "ok": true }).to_string());
                }
                Some("hold") => {
                    let _ = tx.send(json!({ "ok": true }).to_string());
                }
                Some("learn") => {
                    st.lock().unwrap().learners.push(tx.clone());
                    let _ = tx.send(json!({ "ok": true }).to_string());
                }
                Some("get") => {
                    let s = st.lock().unwrap();
                    let _ = tx.send(json!({ "map": s.map.buttons, "devices": s.names }).to_string());
                }
                Some("set") => {
                    let reply = match serde_json::from_value::<Vec<Button>>(cmd["map"].clone()) {
                        Err(e) => json!({ "error": e.to_string() }),
                        Ok(buttons) => match validate(&buttons) {
                            Err(e) => json!({ "error": e }),
                            Ok(()) => {
                                let mut s = st.lock().unwrap();
                                let new = MapFile { buttons, always: s.map.always };
                                match save(&map_path, &new) {
                                    Ok(()) => {
                                        s.map = new;
                                        drop(s);
                                        bump();
                                        json!({ "ok": true })
                                    }
                                    Err(e) => json!({ "error": format!("saving {}: {e}", map_path.display()) }),
                                }
                            }
                        },
                    };
                    let _ = tx.send(reply.to_string());
                }
                _ => {
                    let _ = tx.send(json!({ "error": "unknown command" }).to_string());
                }
            }
        }
        if holding {
            st.lock().unwrap().holders -= 1;
            bump();
        }
        drop(tx);
        writer.abort();
    }

    fn arg(args: &[String], name: &str) -> Option<String> {
        args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
    }

    pub fn main() {
        let args: Vec<String> = std::env::args().collect();
        if args.iter().any(|a| a == "-h" || a == "--help") {
            println!(
                "couchfin-remote [--socket PATH] [--map PATH] | --reset [--map PATH]\n\
                 Turns learned remote buttons into keys Couchfin understands (see Settings → Remote)."
            );
            return;
        }
        let map_path = PathBuf::from(arg(&args, "--map").unwrap_or_else(|| "/etc/couchfin/remote.json".into()));
        if args.iter().any(|a| a == "--reset") {
            match save(&map_path, &MapFile::default()) {
                Ok(()) => println!("Emptied {}. Restart the service to apply.", map_path.display()),
                Err(e) => {
                    eprintln!("couchfin-remote: {e}");
                    std::process::exit(1);
                }
            }
            return;
        }
        let sock_path = PathBuf::from(arg(&args, "--socket").unwrap_or_else(|| "/run/couchfin-remote/sock".into()));
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio");
        rt.block_on(run(sock_path, map_path));
    }

    async fn run(sock_path: PathBuf, map_path: PathBuf) {
        let mut keys = AttributeSet::<KeyCode>::new();
        for c in 1..0x2ff {
            keys.insert(KeyCode::new(c));
        }
        let dev = VirtualDevice::builder()
            .and_then(|b| b.name(VIRTUAL_NAME).with_keys(&keys))
            .and_then(|b| b.build())
            .unwrap_or_else(|e| {
                eprintln!("couchfin-remote: can't create a virtual keyboard (/dev/uinput): {e}");
                std::process::exit(1);
            });
        let out = Arc::new(Mutex::new(Out { dev, down: HashSet::new() }));
        let st: Shared = Arc::new(Mutex::new(State {
            map: load(&map_path),
            holders: 0,
            learners: vec![],
            devices: HashSet::new(),
            names: BTreeSet::new(),
        }));
        let (notify, changed) = watch::channel(0u64);
        let notify = Arc::new(notify);

        if let Some(dir) = sock_path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::remove_file(&sock_path);
        let listener = match tokio::net::UnixListener::bind(&sock_path) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("couchfin-remote: {}: {e}", sock_path.display());
                std::process::exit(1);
            }
        };
        {
            use std::os::unix::fs::PermissionsExt;
            // the service's group (input) may connect; nobody else
            let _ = std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o660));
        }
        eprintln!(
            "couchfin-remote: listening on {}; {} mapped button(s)",
            sock_path.display(),
            st.lock().unwrap().map.buttons.len()
        );

        // new remotes (and ones plugged in again) are picked up every 2 seconds
        let (st2, out2, changed2) = (st.clone(), out.clone(), changed.clone());
        tokio::spawn(async move {
            loop {
                if let Ok(rd) = std::fs::read_dir("/dev/input") {
                    for e in rd.flatten() {
                        let p = e.path();
                        if !p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("event")) {
                            continue;
                        }
                        if st2.lock().unwrap().devices.insert(p.clone()) {
                            tokio::spawn(watch_device(p, st2.clone(), out2.clone(), changed2.clone()));
                        }
                    }
                }
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
        });

        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal");
        loop {
            tokio::select! {
                c = listener.accept() => {
                    if let Ok((sock, _)) = c {
                        tokio::spawn(client(sock, st.clone(), map_path.clone(), notify.clone()));
                    }
                }
                _ = term.recv() => break,
                _ = tokio::signal::ctrl_c() => break,
            }
        }
        out.lock().unwrap().release_all();
        let _ = std::fs::remove_file(&sock_path);
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn b(device: &str, from: &str, to: &str) -> Button {
            Button { device: device.into(), from: from.into(), to: to.into() }
        }

        #[test]
        fn a_mapping_only_applies_while_couchfin_holds_it() {
            let mut s = State {
                map: MapFile { buttons: vec![b("Air", "KEY_SELECT", "KEY_ENTER")], always: false },
                holders: 0,
                learners: vec![],
                devices: HashSet::new(),
                names: BTreeSet::new(),
            };
            assert_eq!(s.table_for("Air"), None, "Kodi and other apps get the remote untouched");
            s.holders = 1;
            let t = s.table_for("Air").unwrap();
            assert_eq!(t[&KeyCode::KEY_SELECT.code()], KeyCode::KEY_ENTER.code());
            assert_eq!(s.table_for("Keyboard"), None, "other devices are never taken over");
        }

        #[test]
        fn a_stick_must_go_well_over_to_count_and_back_to_let_go() {
            assert_eq!(axis_dir(-1, -1, 1, 0), -1, "a hat is -1, 0 or 1");
            assert_eq!(axis_dir(0, -1, 1, -1), 0);
            let (min, max) = (-32768, 32767);
            assert_eq!(axis_dir(15000, min, max, 0), 0, "under 60%: nothing");
            assert_eq!(axis_dir(25000, min, max, 0), 1);
            assert_eq!(axis_dir(15000, min, max, 1), 1, "still held above 30%");
            assert_eq!(axis_dir(5000, min, max, 1), 0);
            assert_eq!(axis_dir(10, 0, 255, 0), -1, "0..255 sticks too");
        }

        #[test]
        fn every_pad_button_becomes_a_key_couchfin_knows() {
            let to: Vec<KeyCode> = PAD_KEYS.iter().map(|p| p.1).collect();
            for k in [KeyCode::KEY_ENTER, KeyCode::KEY_ESC, KeyCode::KEY_UP, KeyCode::KEY_HOME] {
                assert!(to.contains(&k), "{k:?}");
            }
            assert!(PAD_KEYS.iter().any(|p| p == &(KeyCode::BTN_SOUTH, KeyCode::KEY_ENTER)), "A / Cross is OK");
        }

        #[test]
        fn a_bad_mapping_is_refused() {
            assert!(validate(&[b("Air", "KEY_SELECT", "KEY_ENTER")]).is_ok());
            assert!(validate(&[b("Air", "KEY_NOPE", "KEY_ENTER")]).is_err());
            assert!(validate(&[b("Air", "KEY_SELECT", "KEY_ENTER"), b("Air", "KEY_SELECT", "KEY_ESC")]).is_err());
        }

        #[test]
        fn a_broken_mapping_file_changes_nothing() {
            let p = std::env::temp_dir().join(format!("cfr-{}.json", std::process::id()));
            std::fs::write(&p, "{ not json").unwrap();
            assert!(load(&p).buttons.is_empty());
            let _ = std::fs::remove_file(&p);
        }
    }
}
