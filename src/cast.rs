//! Jellyfin remote control: Couchfin tells the server it can be controlled and keeps a
//! WebSocket open, so the official Jellyfin apps (phone, web) can pick it as a player: play a
//! title on the TV, pause, seek, change the volume, move around the menus, or type a search on
//! the phone. (Not `remote.rs`, which is the helper that learns remote-control buttons.)
//!
//! The protocol, from the server's OpenAPI (`SessionMessageType`, `PlayRequest`,
//! `PlaystateCommand`, `GeneralCommandType`):
//! - the client opens `/socket?api_key=<token>&deviceId=<id>` and posts its capabilities to
//!   `/Sessions/Capabilities/Full`;
//! - the server sends `{"MessageType": "Play" | "Playstate" | "GeneralCommand", "Data": …}`;
//! - `ForceKeepAlive` (Data = seconds) asks for `{"MessageType":"KeepAlive"}` at half that.

use serde_json::{Value, json};

const TICKS: f64 = 10_000_000.0;

/// What the controlling app asked for.
#[derive(Debug, Clone, PartialEq)]
pub enum Cmd {
    /// Play these items (the first playable one from `index`), from `start` seconds if given.
    Play {
        ids: Vec<String>,
        index: usize,
        start: Option<f64>,
    },
    Pause,
    Unpause,
    PlayPause,
    Stop,
    Next,
    Previous,
    /// To this many seconds from the start.
    Seek(f64),
    /// Back or forward by a step.
    Rewind,
    FastForward,
    /// A menu key, by Couchfin's names: up, down, left, right, ok, back, home.
    Key(&'static str),
    /// Text typed on the phone: opens Search with it.
    Text(String),
    Search,
    /// 0–100.
    Volume(i64),
    VolumeUp,
    VolumeDown,
    /// Some(true) mute, Some(false) unmute, None toggle.
    Mute(Option<bool>),
    /// A message to show on the TV.
    Message(String),
    /// A short line over the video (the volume while it changes).
    Osd(String),
    /// Open this item's page.
    Show(String),
}

/// The general commands Couchfin acts on; the server only sends these (and Play / Playstate,
/// which every media-control client gets).
pub const SUPPORTED: [&str; 18] = [
    "MoveUp",
    "MoveDown",
    "MoveLeft",
    "MoveRight",
    "Select",
    "Back",
    "GoHome",
    "SendString",
    "GoToSearch",
    "DisplayMessage",
    "DisplayContent",
    "VolumeUp",
    "VolumeDown",
    "SetVolume",
    "Mute",
    "Unmute",
    "ToggleMute",
    "PlayState",
];

/// The body for `POST /Sessions/Capabilities/Full`.
pub fn capabilities() -> Value {
    json!({
        "PlayableMediaTypes": ["Video"],
        "SupportedCommands": SUPPORTED,
        "SupportsMediaControl": true,
        "SupportsPersistentIdentifier": true,
    })
}

/// The WebSocket address for a server (`http` → `ws`, `https` → `wss`). It carries the access
/// token: never log it.
pub fn socket_url(server: &str, token: &str, device_id: &str) -> String {
    let base = server.trim_end_matches('/');
    let ws = if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        format!("ws://{base}")
    };
    format!("{ws}/socket?api_key={}&deviceId={}", enc(token), enc(device_id))
}

pub(crate) fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Seconds between our KeepAlives when the server asks for them every `secs` (it drops a
/// socket that is quiet for that long): half of it, never less than 5 s.
pub fn keepalive_every(secs: u64) -> u64 {
    (secs / 2).max(5)
}

/// A server message → what to do, or None for anything Couchfin doesn't act on.
pub fn parse(msg: &Value) -> Option<Cmd> {
    let d = &msg["Data"];
    match msg["MessageType"].as_str()? {
        "Play" => {
            // only "play now": Couchfin has no queue to put things next or last in
            match d["PlayCommand"].as_str() {
                Some("PlayNow") | None => {}
                _ => return None,
            }
            let ids: Vec<String> =
                d["ItemIds"].as_array()?.iter().filter_map(|v| v.as_str().map(String::from)).collect();
            if ids.is_empty() {
                return None;
            }
            let index = d["StartIndex"].as_u64().unwrap_or(0) as usize;
            let start = d["StartPositionTicks"].as_i64().filter(|t| *t > 0).map(|t| t as f64 / TICKS);
            Some(Cmd::Play { index: index.min(ids.len() - 1), ids, start })
        }
        "Playstate" => Some(match d["Command"].as_str()? {
            "Stop" => Cmd::Stop,
            "Pause" => Cmd::Pause,
            "Unpause" => Cmd::Unpause,
            "PlayPause" => Cmd::PlayPause,
            "NextTrack" => Cmd::Next,
            "PreviousTrack" => Cmd::Previous,
            "Seek" => Cmd::Seek(d["SeekPositionTicks"].as_i64()?.max(0) as f64 / TICKS),
            "Rewind" => Cmd::Rewind,
            "FastForward" => Cmd::FastForward,
            _ => return None,
        }),
        "GeneralCommand" => general(d["Name"].as_str()?, &d["Arguments"]),
        _ => None,
    }
}

fn general(name: &str, args: &Value) -> Option<Cmd> {
    let arg = |k: &str| args[k].as_str().map(str::to_string);
    Some(match name {
        "MoveUp" => Cmd::Key("up"),
        "MoveDown" => Cmd::Key("down"),
        "MoveLeft" => Cmd::Key("left"),
        "MoveRight" => Cmd::Key("right"),
        "Select" => Cmd::Key("ok"),
        "Back" => Cmd::Key("back"),
        "GoHome" => Cmd::Key("home"),
        "SendString" => Cmd::Text(arg("String")?),
        "GoToSearch" => Cmd::Search,
        "DisplayMessage" => {
            let (h, t) = (arg("Header").unwrap_or_default(), arg("Text").unwrap_or_default());
            let m = match (h.is_empty(), t.is_empty()) {
                (true, true) => return None,
                (false, false) => format!("{h}: {t}"),
                (true, false) => t,
                (false, true) => h,
            };
            Cmd::Message(m)
        }
        "DisplayContent" => Cmd::Show(arg("ItemId")?),
        "VolumeUp" => Cmd::VolumeUp,
        "VolumeDown" => Cmd::VolumeDown,
        // arguments arrive as strings ("Volume": "35")
        "SetVolume" => Cmd::Volume(arg("Volume")?.trim().parse::<i64>().ok()?.clamp(0, 100)),
        "Mute" => Cmd::Mute(Some(true)),
        "Unmute" => Cmd::Mute(Some(false)),
        "ToggleMute" => Cmd::Mute(None),
        // the web app sends play/pause and friends this way too: {"Command": "PlayPause"}
        "PlayState" => {
            return parse(&json!({ "MessageType": "Playstate", "Data": { "Command": arg("Command")?,
                "SeekPositionTicks": arg("SeekPositionTicks").and_then(|s| s.parse::<i64>().ok()) } }));
        }
        _ => return None,
    })
}

/// Keeps Couchfin controllable for as long as it runs: connects, says what it can do, answers
/// keep-alives, hands every command to `on_cmd`, and reconnects (backing off up to a minute)
/// when the server restarts or the network drops. Abort the task to stop (sign-out, another
/// user: each account has its own device id and token).
pub async fn run(api: crate::api::Jellyfin, on_cmd: impl Fn(Cmd) + Send + 'static) {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
    let mut wait = 2u64;
    loop {
        let url = socket_url(api.server(), &api.cfg.token, &api.cfg.device_id);
        let req = url.as_str().into_client_request().map(|mut r| {
            if let Ok(h) = api.auth_header().parse() {
                r.headers_mut().insert("Authorization", h);
            }
            r
        });
        let conn = match req {
            Ok(r) => tokio_tungstenite::connect_async(r).await,
            Err(e) => Err(e),
        };
        let mut ws = match conn {
            Ok((ws, _)) => ws,
            Err(e) => {
                // the error never holds the URL (and so never the token)
                eprintln!("[cast] can't reach the server ({e}); trying again in {wait} s");
                tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
                wait = (wait * 2).min(60);
                continue;
            }
        };
        if let Err(e) = api.post("/Sessions/Capabilities/Full", capabilities()).await {
            eprintln!("[cast] capabilities: {e:#}");
        }
        eprintln!("[cast] connected: the Jellyfin apps can control this TV");
        wait = 2;
        let mut every = std::time::Duration::from_secs(30);
        let mut tick = tokio::time::interval(every);
        let keep_alive = || Message::text(r#"{"MessageType":"KeepAlive"}"#);
        loop {
            tokio::select! {
                m = ws.next() => {
                    let text = match m {
                        Some(Ok(Message::Text(t))) => t,
                        Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                        Some(Ok(_)) => continue, // pings are answered by tungstenite
                    };
                    let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
                    if v["MessageType"] == "ForceKeepAlive" {
                        every = std::time::Duration::from_secs(keepalive_every(v["Data"].as_u64().unwrap_or(60)));
                        tick = tokio::time::interval(every);
                        if ws.send(keep_alive()).await.is_err() {
                            break;
                        }
                    } else if let Some(c) = parse(&v) {
                        eprintln!("[cast] {c:?}");
                        on_cmd(c);
                    }
                }
                _ = tick.tick() => {
                    if ws.send(keep_alive()).await.is_err() {
                        break;
                    }
                }
            }
        }
        eprintln!("[cast] disconnected; reconnecting in {wait} s");
        tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gc(name: &str, args: Value) -> Value {
        json!({ "MessageType": "GeneralCommand", "MessageId": "x", "Data": { "Name": name, "Arguments": args } })
    }

    #[test]
    fn play_now_starts_at_the_asked_position() {
        let m = json!({ "MessageType": "Play", "Data": {
            "ItemIds": ["a", "b"], "StartPositionTicks": 6_000_000_000i64, "PlayCommand": "PlayNow", "StartIndex": 1 } });
        assert_eq!(parse(&m), Some(Cmd::Play { ids: vec!["a".into(), "b".into()], index: 1, start: Some(600.0) }));
    }

    #[test]
    fn play_without_a_position_uses_the_resume_point_and_odd_indexes_stay_in_range() {
        let m = json!({ "MessageType": "Play", "Data": { "ItemIds": ["a"], "StartIndex": 7 } });
        assert_eq!(parse(&m), Some(Cmd::Play { ids: vec!["a".into()], index: 0, start: None }));
    }

    #[test]
    fn queueing_is_ignored_and_an_empty_play_too() {
        let next = json!({ "MessageType": "Play", "Data": { "ItemIds": ["a"], "PlayCommand": "PlayNext" } });
        assert_eq!(parse(&next), None);
        let empty = json!({ "MessageType": "Play", "Data": { "ItemIds": [] } });
        assert_eq!(parse(&empty), None);
    }

    #[test]
    fn playstate_commands() {
        let ps = |c: &str, ticks: Value| {
            parse(&json!({ "MessageType": "Playstate", "Data": { "Command": c, "SeekPositionTicks": ticks } }))
        };
        assert_eq!(ps("PlayPause", Value::Null), Some(Cmd::PlayPause));
        assert_eq!(ps("Stop", Value::Null), Some(Cmd::Stop));
        assert_eq!(ps("NextTrack", Value::Null), Some(Cmd::Next));
        assert_eq!(ps("Seek", json!(12_500_000_000i64)), Some(Cmd::Seek(1250.0)));
        assert_eq!(ps("Seek", Value::Null), None, "a seek needs a position");
        assert_eq!(ps("Dance", Value::Null), None);
    }

    #[test]
    fn menu_keys_map_to_couchfins_names() {
        assert_eq!(parse(&gc("MoveUp", json!({}))), Some(Cmd::Key("up")));
        assert_eq!(parse(&gc("Select", json!({}))), Some(Cmd::Key("ok")));
        assert_eq!(parse(&gc("Back", json!({}))), Some(Cmd::Key("back")));
        assert_eq!(parse(&gc("GoHome", json!({}))), Some(Cmd::Key("home")));
    }

    #[test]
    fn typed_text_volume_and_messages() {
        assert_eq!(parse(&gc("SendString", json!({ "String": "bleach" }))), Some(Cmd::Text("bleach".into())));
        assert_eq!(parse(&gc("SetVolume", json!({ "Volume": "35" }))), Some(Cmd::Volume(35)));
        assert_eq!(parse(&gc("SetVolume", json!({ "Volume": "250" }))), Some(Cmd::Volume(100)));
        assert_eq!(parse(&gc("SetVolume", json!({}))), None);
        assert_eq!(parse(&gc("ToggleMute", json!({}))), Some(Cmd::Mute(None)));
        assert_eq!(
            parse(&gc("DisplayMessage", json!({ "Header": "Hi", "Text": "dinner" }))),
            Some(Cmd::Message("Hi: dinner".into()))
        );
        assert_eq!(parse(&gc("DisplayMessage", json!({}))), None);
        assert_eq!(parse(&gc("DisplayContent", json!({ "ItemId": "i1" }))), Some(Cmd::Show("i1".into())));
        assert_eq!(parse(&gc("PlayState", json!({ "Command": "Pause" }))), Some(Cmd::Pause));
    }

    #[test]
    fn unknown_messages_are_ignored() {
        assert_eq!(parse(&json!({ "MessageType": "KeepAlive" })), None);
        assert_eq!(parse(&gc("TakeScreenshot", json!({}))), None);
        assert_eq!(parse(&json!("garbage")), None);
    }

    #[test]
    fn only_real_command_names_are_advertised() {
        // the server rejects capabilities naming an unknown command (enum from its OpenAPI)
        let known = [
            "MoveUp",
            "MoveDown",
            "MoveLeft",
            "MoveRight",
            "PageUp",
            "PageDown",
            "PreviousLetter",
            "NextLetter",
            "ToggleOsd",
            "ToggleContextMenu",
            "Select",
            "Back",
            "TakeScreenshot",
            "SendKey",
            "SendString",
            "GoHome",
            "GoToSettings",
            "VolumeUp",
            "VolumeDown",
            "Mute",
            "Unmute",
            "ToggleMute",
            "SetVolume",
            "SetAudioStreamIndex",
            "SetSubtitleStreamIndex",
            "ToggleFullscreen",
            "DisplayContent",
            "GoToSearch",
            "DisplayMessage",
            "SetRepeatMode",
            "ChannelUp",
            "ChannelDown",
            "Guide",
            "ToggleStats",
            "PlayMediaSource",
            "PlayTrailers",
            "SetShuffleQueue",
            "PlayState",
            "PlayNext",
            "ToggleOsdMenu",
            "Play",
            "SetMaxStreamingBitrate",
            "SetPlaybackOrder",
        ];
        for c in SUPPORTED {
            assert!(known.contains(&c), "{c}");
            // and each one advertised is one we act on
            let args = json!({ "String": "x", "Volume": "1", "ItemId": "i", "Text": "t", "Command": "Stop" });
            assert!(general(c, &args).is_some(), "{c} advertised but not handled");
        }
        assert_eq!(capabilities()["SupportsMediaControl"], true);
    }

    #[test]
    fn socket_address_follows_the_server_scheme_and_escapes() {
        assert_eq!(socket_url("http://h:8096/", "t k", "d/1"), "ws://h:8096/socket?api_key=t%20k&deviceId=d%2F1");
        assert_eq!(socket_url("https://j.example", "t", "d"), "wss://j.example/socket?api_key=t&deviceId=d");
    }

    #[test]
    fn keepalives_come_well_before_the_server_gives_up() {
        assert_eq!(keepalive_every(60), 30);
        assert_eq!(keepalive_every(4), 5);
    }

    /// Against the public demo server: `cargo test cast::tests::live -- --ignored --nocapture`.
    /// A throwaway device id, so it never touches a real TV's session.
    #[tokio::test]
    #[ignore]
    async fn live_the_demo_server_sees_us_and_sends_commands() {
        let cfg = crate::api::Config {
            server: "https://demo.jellyfin.org/stable".into(),
            device_id: format!("couchfin-cast-test-{}", std::process::id()),
            ..Default::default()
        };
        let mut api = crate::api::Jellyfin::new(cfg);
        api.login_password("demo", "").await.expect("demo sign-in");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(run(api.clone(), move |c| {
            let _ = tx.send(c);
        }));
        // the demo server can take a few seconds to accept the socket
        tokio::time::sleep(std::time::Duration::from_secs(10)).await;
        let uid = api.cfg.user_id.clone();
        let sessions = api.get("/Sessions", &[("controllableByUserId", &uid)]).await.unwrap();
        let me = sessions
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["DeviceId"] == api.cfg.device_id.as_str())
            .expect("our session is controllable")
            .clone();
        println!(
            "session: remote={} media={} cmds={}",
            me["SupportsRemoteControl"], me["SupportsMediaControl"], me["Capabilities"]["SupportedCommands"]
        );
        let sid = me["Id"].as_str().unwrap().to_string();
        api.post(&format!("/Sessions/{sid}/Command/MoveUp"), Value::Null).await.unwrap();
        api.post(
            &format!("/Sessions/{sid}/Command"),
            json!({ "Name": "SendString", "Arguments": { "String": "bleach" } }),
        )
        .await
        .unwrap();
        api.post(&format!("/Sessions/{sid}/Playing/PlayPause"), Value::Null).await.unwrap();
        api.post(&format!("/Sessions/{sid}/Playing/Seek?seekPositionTicks=600000000"), Value::Null).await.unwrap();
        let movies = api
            .get("/Items", &[("userId", &uid), ("includeItemTypes", "Movie"), ("recursive", "true"), ("limit", "1")])
            .await
            .unwrap();
        let movie = movies["Items"][0]["Id"].as_str().unwrap().to_string();
        api.post(
            &format!("/Sessions/{sid}/Playing?playCommand=PlayNow&itemIds={movie}&startPositionTicks=10000000"),
            Value::Null,
        )
        .await
        .unwrap();
        let mut got = vec![];
        while got.len() < 5 {
            match tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv()).await {
                Ok(Some(c)) => got.push(c),
                _ => break,
            }
        }
        println!("received: {got:?}");
        task.abort();
        assert_eq!(
            got,
            vec![
                Cmd::Key("up"),
                Cmd::Text("bleach".into()),
                Cmd::PlayPause,
                Cmd::Seek(60.0),
                Cmd::Play { ids: vec![movie], index: 0, start: Some(1.0) },
            ]
        );
    }
}
