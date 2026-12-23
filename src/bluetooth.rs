//! Bluetooth speakers, headphones and game controllers, through BlueZ (the Linux Bluetooth
//! service) over D-Bus.
//!
//! Couchfin only does what a couch needs: switch Bluetooth on, find devices, pair, connect,
//! disconnect and forget. A paired controller is a Linux input device like any other: the
//! couchfin-remote helper turns its buttons into Couchfin's keys, and games read it directly. Where the sound then goes is the operating system's job: PipeWire
//! moves it to a connected speaker by itself; on a box with plain ALSA, a small helper does
//! (see docs/bluetooth.md). BlueZ's D-Bus API is the same on every Linux distribution, so this
//! page works wherever BlueZ runs. Elsewhere (macOS, no BlueZ, no adapter) it says why not.

use crate::i18n::{tr, trf};
use anyhow::{Result, anyhow};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::OnceCell;
use zbus::Connection;
use zbus::zvariant::{ObjectPath, OwnedValue, Value};

/// The Bluetooth service UUID of a device that plays sound we send it (A2DP sink).
pub const A2DP_SINK: &str = "0000110b-0000-1000-8000-00805f9b34fb";
const BLUEZ: &str = "org.bluez";
const AGENT_PATH: &str = "/couchfin/agent";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Device {
    pub path: String,
    pub address: String,
    pub name: String,
    pub paired: bool,
    pub connected: bool,
    /// a speaker, headphones or other thing that plays sound (not a game controller)
    pub audio: bool,
    pub kind: Kind,
    /// charge in percent, when the device reports it
    pub battery: Option<u8>,
}

/// What a device looks like, for its icon: guessed from its name, then from what it says it is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Kind {
    #[default]
    Speaker,
    Headphones,
    Earbuds,
    Soundbar,
    Car,
    Gamepad,
}

pub fn kind(name: &str, icon: &str, class: u32) -> Kind {
    let n = name.to_lowercase();
    let word = |w: &str| n.split(|c: char| !c.is_alphanumeric()).any(|x| x == w);
    if ["buds", "airpods", "earbud", "pods"].iter().any(|w| n.contains(w)) || word("tws") {
        return Kind::Earbuds;
    }
    if n.contains("soundbar") || n.contains("sound bar") || word("bar") {
        return Kind::Soundbar;
    }
    if n.contains("headphone") || n.contains("headset") || word("wh") || n.starts_with("wh-") {
        return Kind::Headphones;
    }
    if word("car") {
        return Kind::Car;
    }
    // "headset" (class minor 1, icon audio-headset) is not trusted: many speakers with a
    // microphone call themselves that (a Logitech X50 does)
    if (class >> 8) & 0x1f == 0x04 {
        match (class >> 2) & 0x3f {
            6 => return Kind::Headphones,
            8 => return Kind::Car,
            _ => {}
        }
    }
    match icon {
        "audio-headphones" => Kind::Headphones,
        _ => Kind::Speaker,
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// the adapter's D-Bus path; None when there is no Bluetooth here
    pub adapter: Option<String>,
    pub powered: bool,
    pub discovering: bool,
    /// audio devices and game controllers, connected first, then paired, then by name
    pub devices: Vec<Device>,
}

/// Is this a device that plays sound we send it? Its services when it says (an A2DP sink),
/// otherwise its kind: BlueZ's icon ("audio-card" for speakers, "audio-headphones"…) or,
/// without one, the class bits. TVs share the speakers' "audio/video" class but are a
/// "video-display", so they stay out.
pub fn is_audio(uuids: &[String], icon: &str, class: u32) -> bool {
    if uuids.iter().any(|u| u.eq_ignore_ascii_case(A2DP_SINK)) {
        return true;
    }
    if !icon.is_empty() {
        return icon.starts_with("audio-");
    }
    // audio/video major class; minor: headset, hands-free, loudspeaker, headphones,
    // portable audio, car audio, hi-fi
    (class >> 8) & 0x1f == 0x04 && matches!((class >> 2) & 0x3f, 1 | 2 | 5 | 6 | 7 | 8 | 10)
}

/// Is this a game controller? BlueZ's icon when it has one, else the class bits (peripheral,
/// joystick or gamepad), else its name: some pads show only a name until they're paired.
pub fn is_gamepad(name: &str, icon: &str, class: u32) -> bool {
    if icon == "input-gaming" {
        return true;
    }
    if (class >> 8) & 0x1f == 0x05 && matches!((class >> 2) & 0x0f, 1 | 2) {
        return true;
    }
    if !icon.is_empty() || class != 0 {
        return false;
    }
    let n = name.to_lowercase();
    ["controller", "gamepad", "joy-con", "dualshock", "dualsense", "8bitdo", "joystick"].iter().any(|w| n.contains(w))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// send the TV's sound to this connected speaker (with the tv-audio-follow helper)
    PlayHere,
    Connect,
    Disconnect,
    Forget,
}

/// What OK on a device offers, most likely first. `play_here`: the device is connected but
/// sound goes elsewhere, and the box can switch it.
pub fn actions(d: &Device, play_here: bool) -> Vec<Action> {
    if d.connected && play_here {
        vec![Action::PlayHere, Action::Disconnect, Action::Forget]
    } else if d.connected {
        vec![Action::Disconnect, Action::Forget]
    } else if d.paired {
        vec![Action::Connect, Action::Forget]
    } else {
        vec![Action::Connect]
    }
}

pub fn action_label(a: Action, d: &Device) -> &'static str {
    match a {
        Action::PlayHere => tr("Play the sound here"),
        Action::Connect if d.paired => tr("Connect"),
        Action::Connect => tr("Pair and connect"),
        Action::Disconnect => tr("Disconnect"),
        Action::Forget => tr("Forget this device"),
    }
}

pub fn sort(devices: &mut [Device]) {
    devices.sort_by(|a, b| {
        (!a.connected, !a.paired, a.name.to_lowercase()).cmp(&(!b.connected, !b.paired, b.name.to_lowercase()))
    });
}

/// BlueZ's error names in plain words. The second half says what to do about it.
pub fn explain(e: &anyhow::Error) -> String {
    let s = format!("{e:#}");
    let has = |k: &str| s.contains(k);
    if has("org.freedesktop.DBus.Error.ServiceUnknown") || has("org.bluez was not provided") {
        tr("The Bluetooth service (BlueZ) isn't running on this device.").into()
    } else if has("No Bluetooth adapter") {
        tr("This device has no Bluetooth adapter.").into()
    } else if has("Blocked") || has("rfkill") {
        tr("Bluetooth is switched off for the whole system. Turn it on with: sudo rfkill unblock bluetooth").into()
    } else if has("profile-unavailable") || has("NotAvailable") || has("Protocol not available") {
        tr("Paired, but this device has no Bluetooth audio service to play through it. Install PipeWire, or bluez-alsa (see Couchfin's Bluetooth guide).").into()
    } else if has("AuthenticationFailed") || has("AuthenticationRejected") || has("AuthenticationCanceled") {
        tr("The device refused to pair. Put it in pairing mode and try again.").into()
    } else if has("Page Timeout") || has("page-timeout") || has("host-down") || has("ConnectionAttemptFailed") {
        tr("The device didn't answer. Check it's on and nearby, then try again.").into()
    } else if has("AccessDenied") {
        tr("Not allowed to use Bluetooth. Check the D-Bus policy for org.bluez.").into()
    } else if has("No such file or directory") || has("Connection refused") || has("system bus") {
        tr("Bluetooth isn't available here (no system D-Bus).").into()
    } else {
        trf("Bluetooth: {error}", &[("error", &s)])
    }
}

// ------------------------------------------------------------------------------------------
// talking to BlueZ

static CONN: OnceCell<Connection> = OnceCell::const_new();

/// One system-bus connection for the app's lifetime: BlueZ ends a search, and forgets the
/// pairing agent, when the client that started it goes away.
async fn conn() -> Result<&'static Connection> {
    CONN.get_or_try_init(|| async { Connection::system().await.map_err(|e| anyhow!("no system bus: {e}")) }).await
}

async fn call<B>(path: &str, iface: &str, method: &str, body: &B) -> Result<zbus::Message>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    let c = conn().await?;
    Ok(c.call_method(Some(BLUEZ), path, Some(iface), method, body).await?)
}

async fn set_prop(path: &str, iface: &str, name: &str, v: Value<'_>) -> Result<()> {
    call(path, "org.freedesktop.DBus.Properties", "Set", &(iface, name, v)).await?;
    Ok(())
}

type Props = HashMap<String, OwnedValue>;

fn prop<T: TryFrom<OwnedValue>>(p: &Props, k: &str) -> Option<T> {
    p.get(k).and_then(|v| v.try_clone().ok()).and_then(|v| T::try_from(v).ok())
}

/// The adapter and every audio device BlueZ knows: paired ones, and any found by a search.
pub async fn state() -> Result<State> {
    let msg = call("/", "org.freedesktop.DBus.ObjectManager", "GetManagedObjects", &()).await?;
    let objs: HashMap<zbus::zvariant::OwnedObjectPath, HashMap<String, Props>> = msg.body().deserialize()?;
    let mut st = State::default();
    let mut paths: Vec<_> = objs.keys().map(|p| p.as_str().to_string()).collect();
    paths.sort(); // hci0 before hci1
    for path in &paths {
        let ifaces = &objs[&zbus::zvariant::OwnedObjectPath::try_from(path.as_str())?];
        if let Some(a) = ifaces.get("org.bluez.Adapter1")
            && st.adapter.is_none()
        {
            st.adapter = Some(path.clone());
            st.powered = prop(a, "Powered").unwrap_or(false);
            st.discovering = prop(a, "Discovering").unwrap_or(false);
        }
    }
    let Some(adapter) = st.adapter.clone() else { return Err(anyhow!("No Bluetooth adapter")) };
    for path in &paths {
        let ifaces = &objs[&zbus::zvariant::OwnedObjectPath::try_from(path.as_str())?];
        let Some(d) = ifaces.get("org.bluez.Device1") else { continue };
        if !path.starts_with(&format!("{adapter}/")) {
            continue;
        }
        let uuids: Vec<String> = prop(d, "UUIDs").unwrap_or_default();
        let icon: String = prop(d, "Icon").unwrap_or_default();
        let class: u32 = prop(d, "Class").unwrap_or(0);
        let address: String = prop(d, "Address").unwrap_or_default();
        let name: String = prop(d, "Alias").or_else(|| prop(d, "Name")).unwrap_or_else(|| address.clone());
        let pad = is_gamepad(&name, &icon, class);
        if !pad && !is_audio(&uuids, &icon, class) {
            continue;
        }
        let connected: bool = prop(d, "Connected").unwrap_or(false);
        // BlueZ knows a speaker's or an Xbox pad's charge; PlayStation and Switch pads tell Linux
        let battery = ifaces
            .get("org.bluez.Battery1")
            .and_then(|b| prop::<u8>(b, "Percentage"))
            .or_else(|| connected.then(|| sysfs_battery(Path::new(POWER_SUPPLY), &address)).flatten());
        st.devices.push(Device {
            kind: if pad { Kind::Gamepad } else { kind(&name, &icon, class) },
            battery,
            path: path.clone(),
            name,
            address,
            paired: prop(d, "Paired").unwrap_or(false),
            connected,
            audio: !pad,
        });
    }
    sort(&mut st.devices);
    Ok(st)
}

const POWER_SUPPLY: &str = "/sys/class/power_supply";

/// A controller's charge as its kernel driver reports it (hid-sony, hid-nintendo, hid-playstation,
/// xpadneo): a power supply whose name or HID id holds the Bluetooth address.
pub fn sysfs_battery(root: &Path, address: &str) -> Option<u8> {
    let want = address.to_ascii_lowercase();
    let want_bare = want.replace(':', "");
    for e in std::fs::read_dir(root).ok()?.flatten() {
        let dir = e.path();
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        let read = |f: &str| std::fs::read_to_string(dir.join(f)).map(|s| s.trim().to_string());
        // the box's own supply, if it has one, is not a device's
        if read("scope").is_ok_and(|s| s != "Device") {
            continue;
        }
        let uniq = read("device/uevent").unwrap_or_default().to_ascii_lowercase();
        let mine = name.contains(&want)
            || name.replace(['_', '-', ':'], "").contains(&want_bare)
            || uniq.lines().any(|l| l.strip_prefix("hid_uniq=") == Some(want.as_str()));
        if !mine {
            continue;
        }
        if let Some(p) = read("capacity").ok().and_then(|c| c.parse::<u8>().ok()) {
            return Some(p.min(100));
        }
        // some drivers give only a level
        let level = match read("capacity_level").ok()?.as_str() {
            "Full" => 100,
            "High" => 75,
            "Normal" => 50,
            "Low" => 20,
            "Critical" => 5,
            _ => continue,
        };
        return Some(level);
    }
    None
}

/// Charges at which a device's battery is mentioned: first a reminder to charge it after this
/// film or game, then that it is low.
pub const BATTERY_WARN: [u8; 2] = [35, 20];

/// Remembers which battery warnings were given, so each is said once per charge.
#[derive(Default)]
pub struct BatteryWatch {
    /// address → the lowest warning given
    warned: HashMap<String, u8>,
}

impl BatteryWatch {
    /// The warnings due now: (device, its charge, the warning's level). A device charged
    /// 10 points past a warning can be warned again next time it runs down.
    pub fn check(&mut self, devices: &[Device]) -> Vec<(String, u8, u8)> {
        let mut due = Vec::new();
        for d in devices.iter().filter(|d| d.connected) {
            let Some(b) = d.battery else { continue };
            if let Some(&w) = self.warned.get(&d.address)
                && b >= w.saturating_add(10)
            {
                self.warned.remove(&d.address);
            }
            let Some(level) = BATTERY_WARN.iter().copied().filter(|&t| b <= t).min() else { continue };
            if self.warned.get(&d.address).is_none_or(|&w| level < w) {
                self.warned.insert(d.address.clone(), level);
                due.push((d.name.clone(), b, level));
            }
        }
        due
    }
}

/// What a battery warning says.
pub fn battery_message(name: &str, percent: u8, level: u8) -> String {
    let p = percent.to_string();
    if level <= BATTERY_WARN[1] {
        trf("{device} battery is low ({percent}%). Charge it soon.", &[("device", name), ("percent", &p)])
    } else {
        trf("{device} battery is at {percent}%. Charge it when you finish.", &[("device", name), ("percent", &p)])
    }
}

pub async fn set_powered(adapter: &str, on: bool) -> Result<()> {
    set_prop(adapter, "org.bluez.Adapter1", "Powered", Value::from(on)).await
}

/// Starts looking for devices in pairing mode. BlueZ keeps searching until [`stop_search`]
/// (or until Couchfin closes).
pub async fn search(adapter: &str) -> Result<()> {
    let mut filter: HashMap<&str, Value> = HashMap::new();
    // speakers are classic Bluetooth, newer game controllers (Xbox, some 8BitDo) Low Energy
    filter.insert("Transport", Value::from("auto"));
    let _ = call(adapter, "org.bluez.Adapter1", "SetDiscoveryFilter", &(filter,)).await;
    match call(adapter, "org.bluez.Adapter1", "StartDiscovery", &()).await {
        Err(e) if format!("{e:#}").contains("InProgress") => Ok(()),
        r => r.map(|_| ()),
    }
}

pub async fn stop_search(adapter: &str) -> Result<()> {
    match call(adapter, "org.bluez.Adapter1", "StopDiscovery", &()).await {
        Err(e) if format!("{e:#}").contains("NotReady") || format!("{e:#}").contains("Failed") => Ok(()),
        r => r.map(|_| ()),
    }
}

/// Pairs (when needed), trusts (so it reconnects by itself) and connects.
pub async fn connect(d: &Device) -> Result<()> {
    if !d.paired {
        ensure_agent().await?;
        allow_pairing_for(Duration::from_secs(60));
        let r = call(&d.path, "org.bluez.Device1", "Pair", &()).await;
        allow_pairing_for(Duration::ZERO);
        match r {
            Err(e) if format!("{e:#}").contains("AlreadyExists") => {}
            r => {
                r?;
            }
        }
    }
    set_prop(&d.path, "org.bluez.Device1", "Trusted", Value::from(true)).await?;
    call(&d.path, "org.bluez.Device1", "Connect", &()).await?;
    Ok(())
}

pub async fn disconnect(d: &Device) -> Result<()> {
    call(&d.path, "org.bluez.Device1", "Disconnect", &()).await?;
    Ok(())
}

pub async fn forget(d: &Device) -> Result<()> {
    let adapter = d.path.rsplit_once('/').map_or("", |p| p.0).to_string();
    let path = ObjectPath::try_from(d.path.as_str())?;
    call(&adapter, "org.bluez.Adapter1", "RemoveDevice", &(path,)).await?;
    Ok(())
}

// ------------------------------------------------------------------------------------------
// the pairing agent: speakers pair with "just works", but BlueZ still asks an agent to agree.
// Ours agrees only while Couchfin itself is pairing (a minute at most), so a stranger's phone
// can't pair with the TV by itself.

static PAIRING_UNTIL: AtomicU64 = AtomicU64::new(0);

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn allow_pairing_for(d: Duration) {
    PAIRING_UNTIL.store(if d.is_zero() { 0 } else { now() + d.as_secs() }, Ordering::SeqCst);
}

fn pairing_allowed() -> bool {
    now() < PAIRING_UNTIL.load(Ordering::SeqCst)
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.Error")]
enum AgentError {
    #[zbus(error)]
    ZBus(zbus::Error),
    Rejected(String),
}

fn agree() -> Result<(), AgentError> {
    if pairing_allowed() { Ok(()) } else { Err(AgentError::Rejected("not pairing now".into())) }
}

struct Agent;

#[zbus::interface(name = "org.bluez.Agent1")]
impl Agent {
    fn release(&self) {}
    fn request_pin_code(&self, _device: ObjectPath<'_>) -> Result<String, AgentError> {
        agree().map(|_| "0000".into()) // what old speakers without a screen expect
    }
    fn display_pin_code(&self, _device: ObjectPath<'_>, _pin: &str) -> Result<(), AgentError> {
        agree()
    }
    fn request_passkey(&self, _device: ObjectPath<'_>) -> Result<u32, AgentError> {
        agree().map(|_| 0)
    }
    fn display_passkey(&self, _device: ObjectPath<'_>, _passkey: u32, _entered: u16) {}
    fn request_confirmation(&self, _device: ObjectPath<'_>, _passkey: u32) -> Result<(), AgentError> {
        agree()
    }
    fn request_authorization(&self, _device: ObjectPath<'_>) -> Result<(), AgentError> {
        agree()
    }
    fn authorize_service(&self, _device: ObjectPath<'_>, _uuid: &str) -> Result<(), AgentError> {
        agree()
    }
    fn cancel(&self) {}
}

static AGENT: OnceCell<()> = OnceCell::const_new();

async fn ensure_agent() -> Result<()> {
    AGENT
        .get_or_try_init(|| async {
            let c = conn().await?;
            c.object_server().at(AGENT_PATH, Agent).await?;
            let path = ObjectPath::try_from(AGENT_PATH)?;
            match call("/org/bluez", "org.bluez.AgentManager1", "RegisterAgent", &(&path, "NoInputNoOutput")).await {
                Err(e) if format!("{e:#}").contains("AlreadyExists") => {}
                r => {
                    r?;
                }
            }
            // the default agent is the one asked about pairings nobody else started; ours
            // refuses those, which is what we want
            let _ = call("/org/bluez", "org.bluez.AgentManager1", "RequestDefaultAgent", &(&path,)).await;
            Ok::<(), anyhow::Error>(())
        })
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(name: &str, paired: bool, connected: bool) -> Device {
        Device { name: name.into(), paired, connected, audio: true, ..Default::default() }
    }

    #[test]
    fn speakers_are_recognised_before_and_after_pairing() {
        assert!(is_audio(&[A2DP_SINK.to_uppercase()], "", 0), "by service, once paired");
        assert!(is_audio(&[], "audio-card", 0), "by icon, while searching");
        assert!(is_audio(&[], "", 0x240404), "by class: audio/video, wearable headset");
        assert!(is_audio(&[], "", 0x240414), "by class: loudspeaker");
        assert!(!is_audio(&[], "video-display", 0x0c043c), "a TV is audio/video too, but not a speaker");
        assert!(!is_audio(&[], "", 0x0c043c), "nor by class alone");
        assert!(!is_audio(&[], "phone", 0x5a020c), "a phone is not a speaker");
        assert!(!is_audio(&[], "input-keyboard", 0x2540), "nor a keyboard");
    }

    #[test]
    fn game_controllers_are_recognised_but_keyboards_and_mice_are_not() {
        assert!(is_gamepad("Xbox Wireless Controller", "input-gaming", 0x0508), "by icon");
        assert!(is_gamepad("", "", 0x002508), "by class: peripheral, gamepad");
        assert!(is_gamepad("", "", 0x002504), "by class: peripheral, joystick");
        assert!(is_gamepad("8BitDo SN30 Pro", "", 0), "by name, before BlueZ knows more");
        assert!(!is_gamepad("Keyboard K380", "input-keyboard", 0x2540), "a keyboard");
        assert!(!is_gamepad("MX Master 3", "input-mouse", 0x2580), "a mouse");
        assert!(!is_gamepad("Party Controller", "audio-card", 0x240414), "a speaker named like a pad");
    }

    #[test]
    fn ok_on_a_device_offers_what_makes_sense_now() {
        let found = dev("JBL Go", false, false);
        assert_eq!(actions(&found, false), vec![Action::Connect]);
        assert_eq!(action_label(Action::Connect, &found), "Pair and connect");
        let paired = dev("JBL Go", true, false);
        assert_eq!(actions(&paired, false), vec![Action::Connect, Action::Forget]);
        assert_eq!(action_label(Action::Connect, &paired), "Connect");
        let on = dev("JBL Go", true, true);
        assert_eq!(actions(&on, false), vec![Action::Disconnect, Action::Forget]);
        assert_eq!(actions(&on, true)[0], Action::PlayHere, "connected, but sound goes elsewhere");
        assert_eq!(actions(&paired, true), vec![Action::Connect, Action::Forget]);
    }

    #[test]
    fn each_device_gets_a_picture_that_fits() {
        assert_eq!(kind("Galaxy Buds2 Pro", "audio-headset", 0x240404), Kind::Earbuds);
        assert_eq!(kind("AirPods", "", 0), Kind::Earbuds);
        assert_eq!(kind("WH-1000XM4", "audio-headset", 0x240404), Kind::Headphones);
        assert_eq!(kind("Samsung Soundbar K450", "audio-card", 0x240414), Kind::Soundbar);
        assert_eq!(kind("JBL Bar 2.1", "audio-card", 0x240414), Kind::Soundbar);
        assert_eq!(kind("JBL Go 3", "audio-card", 0x240414), Kind::Speaker);
        assert_eq!(kind("Logitech X50", "audio-headset", 0x240404), Kind::Speaker, "a speaker that says headset");
        assert_eq!(kind("Unknown", "", 0x240418), Kind::Headphones, "by class: headphones");
        assert_eq!(kind("Kenwood", "", 0x240420), Kind::Car, "by class: car audio");
        assert_eq!(kind("My car", "", 0), Kind::Car);
        assert_eq!(kind("Scarlett", "", 0), Kind::Speaker, "\"car\" inside a word is not a car");
    }

    #[test]
    fn each_battery_warning_is_said_once_per_charge() {
        let mut w = BatteryWatch::default();
        let mut x50 = dev("Logitech X50", true, true);
        let at = |w: &mut BatteryWatch, d: &mut Device, b: u8| {
            d.battery = Some(b);
            w.check(std::slice::from_ref(d)).into_iter().map(|(_, p, l)| (p, l)).collect::<Vec<_>>()
        };
        assert_eq!(at(&mut w, &mut x50, 60), []);
        assert_eq!(at(&mut w, &mut x50, 35), [(35, 35)]);
        assert_eq!(at(&mut w, &mut x50, 30), [], "said once");
        assert_eq!(at(&mut w, &mut x50, 20), [(20, 20)]);
        assert_eq!(at(&mut w, &mut x50, 12), []);
        assert_eq!(at(&mut w, &mut x50, 25), [], "a reading that wobbles up a little");
        assert_eq!(at(&mut w, &mut x50, 80), [], "charged");
        assert_eq!(at(&mut w, &mut x50, 34), [(34, 35)], "runs down again");
        // turned on at 15%: only the low warning
        let mut w = BatteryWatch::default();
        assert_eq!(at(&mut w, &mut x50, 15), [(15, 20)]);
        x50.connected = false;
        assert_eq!(at(&mut w, &mut x50, 5), [], "not connected");
    }

    #[test]
    fn the_warnings_say_what_to_do() {
        assert_eq!(battery_message("X50", 35, 35), "X50 battery is at 35%. Charge it when you finish.");
        assert_eq!(battery_message("X50", 18, 20), "X50 battery is low (18%). Charge it soon.");
    }

    #[test]
    fn a_controllers_charge_comes_from_its_driver() {
        let root = std::env::temp_dir().join(format!("cf-psu-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mk = |name: &str, files: &[(&str, &str)]| {
            let d = root.join(name);
            std::fs::create_dir_all(d.join("device")).unwrap();
            for (f, v) in files {
                std::fs::write(d.join(f), v).unwrap();
            }
        };
        mk("BAT0", &[("scope", "System\n"), ("capacity", "90\n")]);
        mk("sony_controller_battery_a0:ab:51:12:34:56", &[("scope", "Device\n"), ("capacity", "40\n")]);
        mk(
            "nintendo_switch_controller_battery_0",
            &[("capacity_level", "Low\n"), ("device/uevent", "HID_NAME=Pro Controller\nHID_UNIQ=98:b6:e9:00:11:22\n")],
        );
        assert_eq!(sysfs_battery(&root, "A0:AB:51:12:34:56"), Some(40));
        assert_eq!(sysfs_battery(&root, "98:B6:E9:00:11:22"), Some(20));
        assert_eq!(sysfs_battery(&root, "00:11:22:33:44:55"), None, "not the box's own battery");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn connected_speakers_come_first_then_paired_then_found() {
        let mut v = vec![
            dev("b found", false, false),
            dev("z paired", true, false),
            dev("a found", false, false),
            dev("m on", true, true),
        ];
        sort(&mut v);
        let names: Vec<_> = v.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["m on", "z paired", "a found", "b found"]);
    }

    #[test]
    fn errors_say_what_to_do() {
        let e = |s: &str| explain(&anyhow!("{s}"));
        assert!(e("org.bluez.Error.Blocked: Operation not permitted").contains("rfkill unblock"));
        assert!(e("org.bluez.Error.NotAvailable: br-connection-profile-unavailable").contains("PipeWire"));
        assert!(e("org.freedesktop.DBus.Error.ServiceUnknown: The name org.bluez was not provided").contains("BlueZ"));
        assert!(e("org.bluez.Error.Failed: Page Timeout").contains("didn't answer"));
        assert!(e("No Bluetooth adapter").contains("no Bluetooth adapter"));
    }

    #[test]
    fn the_agent_only_agrees_while_we_are_pairing() {
        allow_pairing_for(Duration::ZERO);
        assert!(agree().is_err(), "a pairing nobody here started is refused");
        allow_pairing_for(Duration::from_secs(60));
        assert!(agree().is_ok());
        allow_pairing_for(Duration::ZERO);
        assert!(agree().is_err());
    }
}
