//! Couchfin — remote-first Jellyfin front-end (Slint UI + external mpv).
//!
//! Threading model: Slint owns the main thread and all `!Send` models. Network + JPEG
//! decoding run on a tokio runtime; results hop back with `slint::invoke_from_event_loop`
//! and are applied to the single `App` stored in a thread-local.

#![allow(clippy::needless_range_loop)] // windowed models index parallel collections by position

#[macro_use]
mod i18n;
mod api;
mod bluetooth;
mod cast;
mod collate;
mod display;
use i18n::{tr, trf};
mod imgcache;
#[cfg(target_os = "linux")]
mod osd;
mod output;
mod player;
mod remote;
mod signin;
mod sound;
mod update;
mod volume;

use api::{Item, Jellyfin, Shelf as ApiShelf};
use slint::{Image, Model, ModelRc, Rgb8Pixel, SharedPixelBuffer, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

slint::include_modules!();

// ----- layout constants (must match ui/app.slint) -----------------------------------------
const SCREEN_W: f32 = 1280.0;
const MARGIN: f32 = 48.0;
const GAP: f32 = 18.0;

/// Settings → Display → Size. Text and pictures are multiplied by it; the number of
/// columns follows from how many fit across the 1280-wide screen.
static SCALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3f80_0000); // 1.0
fn sc() -> f32 {
    f32::from_bits(SCALE.load(std::sync::atomic::Ordering::Relaxed))
}
fn set_scale(s: f32) {
    SCALE.store(s.clamp(0.8, 2.0).to_bits(), std::sync::atomic::Ordering::Relaxed);
}
/// Sizes chosen in Settings: (label, factor).
/// Settings → Display → Screensaver: (label, minutes; 0 = off).
const SAVER_MINS: [(&str, u32); 5] = [
    (n_!("Off"), 0),
    (n_!("After 5 minutes"), 5),
    (n_!("After 10 minutes"), 10),
    (n_!("After 20 minutes"), 20),
    (n_!("After 30 minutes"), 30),
];
/// Settings → Bluetooth → Turn off idle speakers: (label, minutes; 0 = never).
const BT_SLEEP: [(&str, u32); 4] =
    [(n_!("Never"), 0), (n_!("After 5 minutes"), 5), (n_!("After 15 minutes"), 15), (n_!("After 30 minutes"), 30)];
/// Settings → Display → Screensaver style: (config value, label).
const SAVER_STYLES: [(&str, &str); 2] = [("backdrops", n_!("Backdrops")), ("clock", n_!("Night clock"))];

/// Where the night clock sits at its `step`-th move, as a fraction of the room left around it
/// (0 = against the left/top edge, 1 = against the right/bottom): never right at an edge (TVs
/// often crop a little), and never in one place for long (nothing burns in).
fn clock_spot(step: usize) -> (f32, f32) {
    let h = (step as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let a = ((h >> 20) % 1000) as f32 / 999.0;
    let b = ((h >> 40) % 1000) as f32 / 999.0;
    (0.08 + 0.84 * a, 0.08 + 0.84 * b)
}

/// The night clock is dimmer late at night.
fn clock_dim(hour: u32) -> f32 {
    if !(6..22).contains(&hour) { 0.35 } else { 0.6 }
}

/// Settings → Playback → Server conversion: (config value, label).
/// Settings categories (indices into `App::CATS`) that code refers to by name.
/// Small pictures for settings rows: SVG path commands on a 24 × 24 grid, drawn by Slint.
fn kind_icon(k: bluetooth::Kind) -> &'static str {
    use bluetooth::Kind;
    match k {
        Kind::Headphones => icons::HEADPHONES,
        Kind::Earbuds => icons::EARBUDS,
        Kind::Soundbar => icons::SOUNDBAR,
        Kind::Car => icons::CAR,
        Kind::Gamepad => icons::GAMEPAD,
        _ => icons::SPEAKER,
    }
}

mod icons {
    pub const BLUETOOTH: &str = "M17.71 7.71L12 2h-1v7.59L6.41 5 5 6.41 10.59 12 5 17.59 6.41 19 11 14.41V22h1l5.71-5.71-4.3-4.29 4.3-4.29zM13 5.83l1.88 1.88L13 9.59V5.83zm1.88 10.46L13 18.17v-3.76l1.88 1.88z";
    pub const SEARCH: &str = "M15.5 14h-.79l-.28-.27C15.41 12.59 16 11.11 16 9.5 16 5.91 13.09 3 9.5 3S3 5.91 3 9.5 5.91 16 9.5 16c1.61 0 3.09-.59 4.23-1.57l.27.28v.79l5 4.99L20.49 19l-4.99-5zm-6 0C7.01 14 5 11.99 5 9.5S7.01 5 9.5 5 14 7.01 14 9.5 11.99 14 9.5 14z";
    pub const SPEAKER: &str = "M17 2H7c-1.1 0-2 .9-2 2v16c0 1.1.9 2 2 2h10c1.1 0 2-.9 2-2V4c0-1.1-.9-2-2-2zm-5 2c1.1 0 2 .9 2 2s-.9 2-2 2-2-.9-2-2 .9-2 2-2zm0 16c-2.76 0-5-2.24-5-5s2.24-5 5-5 5 2.24 5 5-2.24 5-5 5zm0-8c-1.66 0-3 1.34-3 3s1.34 3 3 3 3-1.34 3-3-1.34-3-3-3z";
    pub const HEADPHONES: &str = "M12 1c-4.97 0-9 4.03-9 9v7c0 1.66 1.34 3 3 3h3v-8H5v-2c0-3.87 3.13-7 7-7s7 3.13 7 7v2h-4v8h3c1.66 0 3-1.34 3-3v-7c0-4.97-4.03-9-9-9z";
    pub const EARBUDS: &str = "M7 3C4.79 3 3 4.79 3 7s1.79 4 4 4h1v9.5c0 .83.67 1.5 1.5 1.5S11 21.33 11 20.5V7c0-2.21-1.79-4-4-4zm10 0c-2.21 0-4 1.79-4 4v13.5c0 .83.67 1.5 1.5 1.5s1.5-.67 1.5-1.5V11h1c2.21 0 4-1.79 4-4s-1.79-4-4-4z";
    pub const SOUNDBAR: &str = "M2 8h20c.55 0 1 .45 1 1v6c0 .55-.45 1-1 1H2c-.55 0-1-.45-1-1V9c0-.55.45-1 1-1zm3 2.5c-.83 0-1.5.67-1.5 1.5s.67 1.5 1.5 1.5 1.5-.67 1.5-1.5-.67-1.5-1.5-1.5zm14 0c-.83 0-1.5.67-1.5 1.5s.67 1.5 1.5 1.5 1.5-.67 1.5-1.5-.67-1.5-1.5-1.5zM9 11v2h6v-2H9z";
    pub const MUTED: &str = "M16.5 12c0-1.77-1.02-3.29-2.5-4.03v2.21l2.45 2.45c.03-.2.05-.41.05-.63zm2.5 0c0 .94-.2 1.82-.54 2.64l1.51 1.51C20.63 14.91 21 13.5 21 12c0-4.28-2.99-7.86-7-8.77v2.06c2.89.86 5 3.54 5 6.71zM4.27 3L3 4.27 7.73 9H3v6h4l5 5v-6.73l4.25 4.25c-.67.52-1.42.93-2.25 1.18v2.06c1.38-.31 2.63-.95 3.69-1.81L19.73 21 21 19.73l-9-9L4.27 3zM12 4L9.91 6.09 12 8.18V4z";
    pub const GAMEPAD: &str = "M21.58 16.09l-1.09-7.66C20.21 6.46 18.52 5 16.53 5H7.47C5.48 5 3.79 6.46 3.51 8.43l-1.09 7.66C2.2 17.63 3.39 19 4.94 19c.68 0 1.32-.27 1.8-.75L9 16h6l2.25 2.25c.48.48 1.13.75 1.8.75 1.56 0 2.75-1.37 2.53-2.91zM11 11H9v2H8v-2H6v-1h2V8h1v2h2v1zm4-1c-.55 0-1-.45-1-1s.45-1 1-1 1 .45 1 1-.45 1-1 1zm2 3c-.55 0-1-.45-1-1s.45-1 1-1 1 .45 1 1-.45 1-1 1z";
    // Settings categories
    pub const PLAYBACK: &str =
        "M12 2C6.48 2 2 6.48 2 12s4.48 10 10 10 10-4.48 10-10S17.52 2 12 2zm-2 14.5v-9l6 4.5-6 4.5z";
    pub const REMOTE: &str = "M15 9H9c-.55 0-1 .45-1 1v12c0 .55.45 1 1 1h6c.55 0 1-.45 1-1V10c0-.55-.45-1-1-1zm-3 6c-1.1 0-2-.9-2-2s.9-2 2-2 2 .9 2 2-.9 2-2 2zM7.05 6.05l1.41 1.41C9.37 6.56 10.62 6 12 6s2.63.56 3.54 1.46l1.41-1.41C15.68 4.78 13.93 4 12 4s-3.68.78-4.95 2.05zM12 0C8.96 0 6.21 1.23 4.22 3.22l1.41 1.41C7.26 3.01 9.51 2 12 2s4.74 1.01 6.36 2.64l1.41-1.41C17.79 1.23 15.04 0 12 0z";
    pub const SOUND: &str = "M3 9v6h4l5 5V4L7 9H3zm13.5 3c0-1.77-1.02-3.29-2.5-4.03v8.05c1.48-.73 2.5-2.25 2.5-4.02zM14 3.23v2.06c2.89.86 5 3.54 5 6.71s-2.11 5.85-5 6.71v2.06c4.01-.91 7-4.49 7-8.77s-2.99-7.86-7-8.77z";
    pub const DISPLAY: &str =
        "M21 3H3c-1.1 0-2 .9-2 2v12c0 1.1.9 2 2 2h5v2h8v-2h5c1.1 0 1.99-.9 1.99-2L23 5c0-1.1-.9-2-2-2zm0 14H3V5h18v12z";
    pub const LANGUAGE: &str = "M12.87 15.07l-2.54-2.51.03-.03c1.74-1.94 2.98-4.17 3.71-6.53H17V4h-7V2H8v2H1v1.99h11.17C11.5 7.92 10.44 9.75 9 11.35 8.07 10.32 7.3 9.19 6.69 8h-2c.73 1.63 1.73 3.17 2.98 4.56l-5.09 5.02L4 19l5-5 3.11 3.11.76-2.04zM18.5 10h-2L12 22h2l1.12-3h4.75L21 22h2l-4.5-12zm-2.62 7l1.62-4.33L19.12 17h-3.24z";
    pub const ACCOUNT: &str = "M12 2C6.48 2 2 6.48 2 12s4.48 10 10 10 10-4.48 10-10S17.52 2 12 2zm0 3c1.66 0 3 1.34 3 3s-1.34 3-3 3-3-1.34-3-3 1.34-3 3-3zm0 14.2c-2.5 0-4.71-1.28-6-3.22.03-1.99 4-3.08 6-3.08 1.99 0 5.97 1.09 6 3.08-1.29 1.94-3.5 3.22-6 3.22z";
    pub const ABOUT: &str =
        "M12 2C6.48 2 2 6.48 2 12s4.48 10 10 10 10-4.48 10-10S17.52 2 12 2zm1 15h-2v-6h2v6zm0-8h-2V7h2v2z";
    // actions
    pub const PLAY: &str = "M8 5v14l11-7z";
    pub const POWER: &str = "M13 3h-2v10h2V3zm4.83 2.17l-1.42 1.42C17.99 7.86 19 9.81 19 12c0 3.87-3.13 7-7 7s-7-3.13-7-7c0-2.19 1.01-4.14 2.58-5.42L6.17 5.17C4.23 6.82 3 9.26 3 12c0 4.97 4.03 9 9 9s9-4.03 9-9c0-2.74-1.23-5.18-3.17-6.83z";
    pub const UPDATE: &str = "M17.65 6.35C16.2 4.9 14.21 4 12 4c-4.42 0-7.99 3.58-7.99 8s3.57 8 7.99 8c3.73 0 6.84-2.55 7.73-6h-2.08c-.82 2.33-3.04 4-5.65 4-3.31 0-6-2.69-6-6s2.69-6 6-6c1.66 0 3.14.69 4.22 1.78L13 11h7V4l-2.35 2.35z";
    pub const SIGN_OUT: &str = "M17 7l-1.41 1.41L18.17 11H8v2h10.17l-2.58 2.58L17 17l5-5zM4 5h8V3H4c-1.1 0-2 .9-2 2v14c0 1.1.9 2 2 2h8v-2H4V5z";
    pub const DELETE: &str = "M6 19c0 1.1.9 2 2 2h8c1.1 0 2-.9 2-2V7H6v12zM19 4h-3.5l-1-1h-5l-1 1H5v2h14V4z";
    // the remote's arrows and OK, as on a remote
    pub const KEY_UP: &str = "M12 6l7 11H5z";
    pub const KEY_DOWN: &str = "M12 18L5 7h14z";
    pub const KEY_LEFT: &str = "M6 12l11-7v14z";
    pub const KEY_RIGHT: &str = "M18 12L7 19V5z";
    pub const KEY_OK: &str = "M12 4a8 8 0 1 0 0 16 8 8 0 1 0 0-16zm0 3a5 5 0 1 1 0 10 5 5 0 1 1 0-10z";
    // settings
    pub const SUBTITLES: &str = "M20 4H4c-1.1 0-2 .9-2 2v12c0 1.1.9 2 2 2h16c1.1 0 2-.9 2-2V6c0-1.1-.9-2-2-2zM4 12h4v2H4v-2zm10 6H4v-2h10v2zm6 0h-4v-2h4v2zm0-4H10v-2h10v2z";
    pub const CONVERT: &str = "M6.99 11L3 15l3.99 4v-3H14v-2H6.99v-3zM21 9l-3.99-4v3H10v2h7.01v3L21 9z";
    pub const UP_NEXT: &str = "M6 18l8.5-6L6 6v12zM16 6v12h2V6h-2z";
    pub const AUTOPLAY: &str = "M19 9H2v2h17V9zm0-4H2v2h17V5zM2 15h13v-2H2v2zm15-2v6l5-3-5-3z";
    pub const RATE: &str = "M20.38 8.57l-1.23 1.85a8 8 0 0 1-.22 7.58H5.07A8 8 0 0 1 15.58 6.85l1.85-1.23A10 10 0 0 0 3.35 19a2 2 0 0 0 1.72 1h13.85a2 2 0 0 0 1.74-1 10 10 0 0 0-.27-10.44zm-9.79 6.84a2 2 0 0 0 2.83 0l5.66-8.49-8.49 5.66a2 2 0 0 0 0 2.83z";
    pub const CLOCK: &str =
        "M12 2C6.47 2 2 6.47 2 12s4.47 10 10 10 10-4.47 10-10S17.53 2 12 2zm4.2 14.2L11 13V7h1.5v5.2l4.5 2.7-.8 1.3z";
    pub const PICTURE: &str = "M21 19V5c0-1.1-.9-2-2-2H5c-1.1 0-2 .9-2 2v14c0 1.1.9 2 2 2h14c1.1 0 2-.9 2-2zM8.5 13.5l2.5 3.01L14.5 12l4.5 6H5l3.5-4.5z";
    pub const PEOPLE: &str = "M16.5 12c1.38 0 2.49-1.12 2.49-2.5S17.88 7 16.5 7C15.12 7 14 8.12 14 9.5s1.12 2.5 2.5 2.5zM9 11c1.66 0 2.99-1.34 2.99-3S10.66 5 9 5C7.34 5 6 6.34 6 8s1.34 3 3 3zm7.5 3c-1.83 0-5.5.92-5.5 2.75V19h11v-2.25c0-1.83-3.67-2.75-5.5-2.75zM9 13c-2.33 0-7 1.17-7 3.5V19h7v-2.25c0-.85.33-2.34 2.37-3.47C10.5 13.1 9.66 13 9 13z";
    pub const LOCK: &str = "M18 8h-1V6c0-2.76-2.24-5-5-5S7 3.24 7 6v2H6c-1.1 0-2 .9-2 2v10c0 1.1.9 2 2 2h12c1.1 0 2-.9 2-2V10c0-1.1-.9-2-2-2zm-6 9c-1.1 0-2-.9-2-2s.9-2 2-2 2 .9 2 2-.9 2-2 2zm3.1-9H8.9V6c0-1.71 1.39-3.1 3.1-3.1 1.71 0 3.1 1.39 3.1 3.1v2z";
    pub const SIZE: &str = "M9 4v3h5v12h3V7h5V4H9zm-6 8h3v7h3v-7h3V9H3v3z";
    pub const NOTE: &str = "M12 3v10.55c-.59-.34-1.27-.55-2-.55-2.21 0-4 1.79-4 4s1.79 4 4 4 4-1.79 4-4V7h4V3h-6z";
    pub const VOLUME_LOW: &str =
        "M18.5 12c0-1.77-1.02-3.29-2.5-4.03v8.05c1.48-.73 2.5-2.25 2.5-4.02zM5 9v6h4l5 5V4L9 9H5z";
    pub const EQUALIZER: &str = "M7 18h2V6H7v12zm4 4h2V2h-2v20zm-8-8h2v-4H3v4zm12 4h2V6h-2v12zm4-8v4h2v-4h-2z";
    pub const TIMER: &str = "M15 1H9v2h6V1zm-4 13h2V8h-2v6zm8.03-6.61l1.42-1.42c-.43-.51-.9-.99-1.41-1.41l-1.42 1.42C16.07 4.74 14.12 4 12 4c-4.97 0-9 4.03-9 9s4.02 9 9 9 9-4.03 9-9c0-2.12-.74-4.07-1.97-5.61zM12 20c-3.87 0-7-3.13-7-7s3.13-7 7-7 7 3.13 7 7-3.13 7-7 7z";
    pub const VOICE: &str = "M9 13c2.21 0 4-1.79 4-4s-1.79-4-4-4-4 1.79-4 4 1.79 4 4 4zm0 2c-2.67 0-8 1.34-8 4v2h16v-2c0-2.66-5.33-4-8-4zm6.76-9.64l-1.68 1.69c.84 1.18.84 2.71 0 3.89l1.68 1.69c2.02-2.02 2.02-5.07 0-7.27zM20.07 2l-1.63 1.63c2.77 3.02 2.77 7.56 0 10.74L20.07 16c3.9-3.89 3.91-9.95 0-14z";
    pub const SERVER: &str = "M20 13H4c-.55 0-1 .45-1 1v6c0 .55.45 1 1 1h16c.55 0 1-.45 1-1v-6c0-.55-.45-1-1-1zM7 19c-1.1 0-2-.9-2-2s.9-2 2-2 2 .9 2 2-.9 2-2 2zM20 3H4c-.55 0-1 .45-1 1v6c0 .55.45 1 1 1h16c.55 0 1-.45 1-1V4c0-.55-.45-1-1-1zM7 9c-1.1 0-2-.9-2-2s.9-2 2-2 2 .9 2 2-.9 2-2 2z";
    pub const CODE: &str = "M9.4 16.6L4.8 12l4.6-4.6L8 6l-6 6 6 6 1.4-1.4zm5.2 0l4.6-4.6-4.6-4.6L16 6l6 6-6 6-1.4-1.4z";
    pub const CAR: &str = "M18.92 6.01C18.72 5.42 18.16 5 17.5 5h-11c-.66 0-1.21.42-1.42 1.01L3 12v8c0 .55.45 1 1 1h1c.55 0 1-.45 1-1v-1h12v1c0 .55.45 1 1 1h1c.55 0 1-.45 1-1v-8l-2.08-5.99zM6.5 16c-.83 0-1.5-.67-1.5-1.5S5.67 13 6.5 13s1.5.67 1.5 1.5S7.33 16 6.5 16zm11 0c-.83 0-1.5-.67-1.5-1.5s.67-1.5 1.5-1.5 1.5.67 1.5 1.5-.67 1.5-1.5 1.5zM5 11l1.5-4.5h11L19 11H5z";
}

const CAT_SOUND: usize = 2;
const CAT_BT: usize = 3;
const CAT_DISPLAY: usize = 4;
const CAT_LANG: usize = 5;
const CAT_ACCOUNT: usize = 6;

/// Settings → Language: the track languages on offer (a preference token, its name). Thai,
/// Hindi and Arabic are named in English: TV boxes often have no fonts for them.
const LANGS: [(&str, &str); 18] = [
    ("en", "English"),
    ("zh", n_!("中文 (any)")),
    ("zh-Hans", "简体中文"),
    ("zh-Hant", "繁體中文"),
    ("ja", "日本語"),
    ("ko", "한국어"),
    ("ms", "Bahasa Melayu"),
    ("id", "Bahasa Indonesia"),
    ("th", n_!("Thai")),
    ("vi", "Tiếng Việt"),
    ("fr", "Français"),
    ("de", "Deutsch"),
    ("es", "Español"),
    ("it", "Italiano"),
    ("pt", "Português"),
    ("ru", "Русский"),
    ("ar", n_!("Arabic")),
    ("hi", n_!("Hindi")),
];

/// A preference token's name: one of LANGS, else a tag written by hand in config.json (matched
/// against a subtitle's title or file name, like `study` in `ep.study.ja.ass`), named as one so
/// it isn't taken for a language.
fn lang_label(token: &str) -> String {
    LANGS
        .iter()
        .find(|l| l.0.eq_ignore_ascii_case(token))
        .map_or_else(|| trf("Name has “{tag}”", &[("tag", token)]), |l| tr(l.1).to_string())
}
const CONVERSIONS: [(&str, &str); 3] = [("auto", n_!("Automatic")), ("always", n_!("Always")), ("never", n_!("Never"))];
/// Subtitle sizes for Settings → Language: (label, mpv sub-scale).
const SUB_SIZES: [(&str, f32); 5] =
    [(n_!("Small"), 0.8), (n_!("Standard"), 1.0), (n_!("Large"), 1.25), (n_!("Extra large"), 1.5), (n_!("Huge"), 2.0)];
/// The index of the value in `list` nearest to `v`.
fn near_i(v: f32, list: &[f32]) -> usize {
    list.iter().enumerate().min_by(|a, b| (a.1 - v).abs().total_cmp(&(b.1 - v).abs())).map_or(0, |x| x.0)
}
const SIZES: [(&str, f32); 3] = [(n_!("Standard"), 1.0), (n_!("Large"), 1.2), (n_!("Extra large"), 1.4)];
/// Interface sound volumes: (label, level).
const VOLUMES: [(&str, f32); 3] = [(n_!("Quiet"), 0.15), (n_!("Medium"), 0.3), (n_!("Loud"), 0.6)];

fn wide_w() -> f32 {
    288.0 * sc()
}
fn poster_w() -> f32 {
    168.0 * sc()
}
fn label_h() -> f32 {
    46.0 * sc()
}
/// home rows keep posters a little smaller than the grid, so a whole row fits under the banner
fn home_poster_w() -> f32 {
    poster_w().min(200.0)
}
fn shelf_h(wide: bool) -> f32 {
    (if wide { 162.0 * sc() } else { home_poster_w() * 1.5 }) + label_h() + 44.0 * sc() + 12.0
}
/// how many cards of `card_w` (plus `gap`) fit in `width`
fn fit(width: f32, card_w: f32, gap: f32) -> usize {
    (((width + gap) / (card_w + gap)).floor() as usize).max(1)
}
fn grid_cols() -> usize {
    fit(SCREEN_W - 2.0 * MARGIN, poster_w(), GAP + 8.0)
}
/// grid posters widen to fill the row exactly
fn grid_poster_w() -> f32 {
    (SCREEN_W - 2.0 * MARGIN + GAP + 8.0) / grid_cols() as f32 - (GAP + 8.0)
}
fn grid_row_h() -> f32 {
    grid_poster_w() * 1.5 + label_h() + 24.0
}
fn list_row_h() -> f32 {
    196.0 * sc() + 10.0
}
/// Showcase cards are landscape (16:9), like Netflix's
fn show_card_w() -> f32 {
    240.0 * sc()
}
fn show_row_h() -> f32 {
    34.0 * sc() + show_card_w() * 9.0 / 16.0 + label_h() + 16.0
}
fn res_cols() -> usize {
    fit(SCREEN_W - 492.0 - 8.0, poster_w(), GAP)
}
fn res_row_h() -> f32 {
    252.0 * sc() + label_h() + 24.0
}
fn ep_row_h() -> f32 {
    150.0 * sc() + 8.0
}

/// How a library is sorted. Chosen per library with the Sort button in its header.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Sort {
    /// A–Z across scripts (see collate.rs); the only order with a letter rail
    Name,
    Added,
    Year,
    Rating,
}

impl Sort {
    const ALL: [Sort; 4] = [Sort::Name, Sort::Added, Sort::Year, Sort::Rating];

    fn id(self) -> &'static str {
        match self {
            Sort::Name => "name",
            Sort::Added => "added",
            Sort::Year => "year",
            Sort::Rating => "rating",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Sort::Name => tr("A–Z"),
            Sort::Added => tr("Newly added"),
            Sort::Year => tr("Year"),
            Sort::Rating => tr("Rating"),
        }
    }

    fn from_id(s: &str) -> Sort {
        Sort::ALL.into_iter().find(|v| v.id() == s).unwrap_or(Sort::Name)
    }
}

/// Sorts a library and returns its letter index: (letter, first position) for A–Z order.
fn sort_items(items: &mut [Item], sort: Sort) -> Vec<(String, usize)> {
    match sort {
        Sort::Name => {
            items.sort_by_cached_key(|it| {
                let k = collate::sort_key(&it.sort_name);
                (k.section, k.key, it.year)
            });
            let mut letters: Vec<(String, usize)> = vec![];
            for (i, it) in items.iter().enumerate() {
                let l = collate::sort_key(&it.sort_name).letter;
                if letters.last().is_none_or(|x| x.0 != l) {
                    letters.push((l, i));
                }
            }
            return letters;
        }
        Sort::Added => items.sort_by(|a, b| b.added.cmp(&a.added)),
        Sort::Year => items.sort_by(|a, b| b.year.cmp(&a.year).then_with(|| a.sort_name.cmp(&b.sort_name))),
        Sort::Rating => items.sort_by(|a, b| b.rating.total_cmp(&a.rating).then_with(|| b.year.cmp(&a.year))),
    }
    vec![]
}

/// A Showcase row, Netflix style: "Newly added", "Top rated", one per genre, then everything.
#[derive(Clone, Debug)]
struct ShowRow {
    title: String,
    /// positions in the library's items
    idx: Vec<usize>,
    /// focused card
    col: usize,
}

fn build_rows(items: &[Item], sort: Sort, history: bool) -> Vec<ShowRow> {
    let row = |title: &str, idx: Vec<usize>| ShowRow { title: title.into(), idx, col: 0 };
    let all: Vec<usize> = (0..items.len()).collect();
    if history {
        return vec![row(tr("Recently watched"), all)];
    }
    let mut rows = vec![];
    let going: Vec<usize> =
        all.iter().copied().filter(|&i| items[i].progress > 0.01 && items[i].progress < 0.99).collect();
    if !going.is_empty() {
        rows.push(row(tr("Continue watching"), going));
    }
    let mut by = |title: &str, key: &dyn Fn(&Item) -> (bool, String)| {
        let mut v: Vec<usize> = all.iter().copied().filter(|&i| key(&items[i]).0).collect();
        v.sort_by_cached_key(|&i| std::cmp::Reverse(key(&items[i]).1));
        v.truncate(24);
        if v.len() >= 3 {
            rows.push(row(title, v));
        }
    };
    by(tr("Newly added"), &|it| (!it.added.is_empty(), it.added.clone()));
    by(tr("Top rated"), &|it| (it.rating > 0.0, format!("{:06.2}", it.rating)));
    let unwatched = |it: &Item| !it.played && (it.kind != "Series" || it.unplayed > 0);
    by(tr("Not watched yet"), &|it| (unwatched(it), it.added.clone()));
    // genres, most common first; each row newest first
    let mut count: std::collections::HashMap<&str, usize> = Default::default();
    for it in items {
        for g in &it.genres {
            *count.entry(g.as_str()).or_default() += 1;
        }
    }
    let mut genres: Vec<(&str, usize)> = count.into_iter().filter(|g| g.1 >= 3).collect();
    genres.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    for (g, _) in genres.into_iter().take(10) {
        let mut v: Vec<usize> = all.iter().copied().filter(|&i| items[i].genres.iter().any(|x| x == g)).collect();
        v.sort_by_key(|&i| std::cmp::Reverse(items[i].year));
        v.truncate(30);
        rows.push(row(g, v));
    }
    rows.push(row(&trf("All titles · {sort}", &[("sort", sort.label())]), all));
    rows
}

/// A library page's Filter choices: (id, label). Genres come from the library itself, most
/// common first.
fn filter_options(all: &[Item]) -> Vec<(String, String)> {
    let mut o: Vec<(String, String)> = [
        ("all", tr("All")),
        ("unwatched", tr("Not watched")),
        ("progress", tr("In progress")),
        ("watched", tr("Watched")),
        ("favorites", tr("Favourites")),
    ]
    .iter()
    .map(|(a, b)| (a.to_string(), b.to_string()))
    .collect();
    let mut count: std::collections::HashMap<&str, usize> = Default::default();
    for it in all {
        for g in &it.genres {
            *count.entry(g.as_str()).or_default() += 1;
        }
    }
    let mut genres: Vec<(&str, usize)> = count.into_iter().collect();
    genres.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    o.extend(genres.into_iter().take(30).map(|(g, _)| (format!("g:{g}"), g.to_string())));
    o
}

/// Whether a title is shown under the filter `id`.
fn passes(it: &Item, id: &str) -> bool {
    let in_progress = it.progress > 0.01 && it.progress < 0.95;
    match id {
        "unwatched" => !it.played && (it.kind != "Series" || it.unplayed > 0),
        "watched" => it.played,
        // a show counts as in progress once some of it has been watched
        "progress" => in_progress || (it.kind == "Series" && it.played_pct > 0.0 && it.played_pct < 100.0),
        "favorites" => it.favorite,
        g => g.strip_prefix("g:").is_none_or(|g| it.genres.iter().any(|x| x == g)),
    }
}

/// What a library page shows under filter `id`, from everything loaded: (titles, filter in
/// force). When nothing matches any more, the filter is dropped rather than leave an empty page.
fn refilter(all: &[Item], id: &str) -> (Vec<Item>, String) {
    let shown: Vec<Item> = all.iter().filter(|it| passes(it, id)).cloned().collect();
    if shown.is_empty() { (all.to_vec(), "all".into()) } else { (shown, id.into()) }
}

/// Where the remote is on a library page.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Zone {
    Items,
    /// header buttons: 0 Search, 1 Filter, 2 Sort, 3 View
    Bar(usize),
    /// a header dropdown open: (1 Filter / 2 Sort / 3 View, highlighted option)
    Menu(usize, usize),
    /// the A–Z rail, on this letter
    Rail(usize),
}

/// A library page's search: looks through the library already loaded, so it is instant and can
/// match romanised text ("bj" finds 北京).
#[derive(Clone, Debug)]
struct Scope {
    title: String,
    items: Vec<Item>,
}

/// How a library page is laid out. Chosen per library with the View buttons in its header.
#[derive(Clone, Copy, Debug, PartialEq)]
enum View {
    /// rows of posters
    Grid,
    /// one item per row: poster, details and description
    List,
    /// the focused item's backdrop fills the screen, with its details and rows of posters
    Showcase,
}

impl View {
    const ALL: [View; 3] = [View::Grid, View::List, View::Showcase];

    fn id(self) -> &'static str {
        match self {
            View::Grid => "grid",
            View::List => "list",
            View::Showcase => "showcase",
        }
    }

    fn label(self) -> &'static str {
        match self {
            View::Grid => tr("Grid"),
            View::List => tr("List"),
            View::Showcase => tr("Showcase"),
        }
    }

    fn from_id(s: &str) -> View {
        View::ALL.into_iter().find(|v| v.id() == s).unwrap_or(View::Grid)
    }

    fn cols(self) -> usize {
        match self {
            View::Grid => grid_cols(),
            // Showcase moves through rows of its own (see ShowRow)
            View::List | View::Showcase => 1,
        }
    }
}
const KB_COLS: usize = 6;
const SEARCH_KEYS: &[&str] = &[
    "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s", "t", "u", "v", "w",
    "x", "y", "z", "1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "space", "del", "clear",
];

static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
/// This program's path, taken at start: once an update replaces the file, /proc/self/exe
/// names the old one ("… (deleted)", or ".nfsXXXX" on an NFS root).
static EXE: OnceLock<std::path::PathBuf> = OnceLock::new();
/// Settings → Sound → Audio delay choices (ms, + = sound later); the control bar goes in 25s.
const DELAY_STEPS: [i32; 21] =
    [-500, -450, -400, -350, -300, -250, -200, -150, -100, -50, 0, 50, 100, 150, 200, 250, 300, 350, 400, 450, 500];
static IMG_SEM: OnceLock<Arc<Semaphore>> = OnceLock::new();
/// Mirror of `App::search_seq` readable from tokio tasks (for search debouncing).
static SEARCH_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(test)]
thread_local!(static HOOKS_RUN: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) });

/// mirrors `App::login_gen` for the Quick Connect poll, which runs off the UI thread
static LOGIN_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn with_app(f: impl FnOnce(&mut App)) {
    APP.with(|a| {
        if let Some(app) = a.borrow_mut().as_mut() {
            f(app)
        }
    });
}

/// Run `fut` on tokio, then `then(app, result)` back on the UI thread.
/// The app's state around a window: models wired to the UI, nothing loaded yet. Shared by
/// `main` and the tests (which use Slint's headless testing backend).
fn new_app(ui: &AppWindow, cfg: api::Config, fullscreen: bool) -> App {
    let shelves_model = Rc::new(VecModel::<Shelf>::default());
    let grid_model = Rc::new(VecModel::<Card>::default());
    let ep_model = Rc::new(VecModel::<Card>::default());
    let season_model = Rc::new(VecModel::<Card>::default());
    let search_model = Rc::new(VecModel::<Card>::default());
    ui.set_search_results(ModelRc::from(search_model.clone()));
    ui.set_shelves(ModelRc::from(shelves_model.clone()));
    let show_rows_model = Rc::new(VecModel::<Shelf>::default());
    ui.set_show_rows(ModelRc::from(show_rows_model.clone()));
    ui.set_grid_items(ModelRc::from(grid_model.clone()));
    ui.set_episodes(ModelRc::from(ep_model.clone()));
    ui.set_seasons(ModelRc::from(season_model.clone()));
    let cfg_sounds = (cfg.sounds, cfg.sound_volume);
    App {
        ui: ui.clone_strong(),
        api: Jellyfin::new(cfg),
        epoch: 0,
        stack: vec![],
        page: Page::Home,
        shelves: vec![],
        shelf_cols: vec![],
        focus_row: 0,
        shelf_models: vec![],
        shelves_model,
        show_models: vec![],
        settings_pick: 0,
        show_rows_model,
        grid_model,
        grid_window: (usize::MAX, 0),
        ep_model,
        ep_window: (usize::MAX, 0),
        season_model,
        images: imgcache::Lru::new(250),
        inflight: HashMap::new(),
        chooser: None,
        playing: false,
        cast_task: None,
        cast_for: String::new(),
        player_ctl: None,
        cast_next: None,
        start_at: None,
        bt: Default::default(),
        bt_error: None,
        bt_fetched: None,
        battery_watch: Default::default(),
        bt_search_until: None,
        bt_busy: None,
        audio_dir: if cfg!(test) { "/nonexistent/couchfin-audio".into() } else { output::dir() },
        out_current: String::new(),
        outputs: None,
        update_new: None,
        update_checked: false,
        update_checking: false,
        update_installer: !cfg!(test) && update::installer_present(),
        update_running: None,
        update_timer: slint::Timer::default(),
        play_source: None,
        fullscreen,
        search_model,
        search_seq: 0,
        header_focus: None,
        status_timer: slint::Timer::default(),
        vol_timer: slint::Timer::default(),
        countdown_timer: slint::Timer::default(),
        sounds: sound::Sounds::new(cfg_sounds.0, cfg_sounds.1),
        nav_gen: 0,
        hero_url: String::new(),
        hero_shown: false,
        hero_timer: slint::Timer::default(),
        backdrops: imgcache::Lru::new(24),
        idle_timer: slint::Timer::default(),
        login_return: None,
        start_tries: 0,
        start_gen: 0,
        saver_gen: 0,
        picker: None,
        pin: None,
        login_gen: 0,
        saver: None,
        saver_timer: slint::Timer::default(),
        wizard: None,
        remote_tx: None,
        remote_saving: None,
        remote_last: std::time::Instant::now(),
        remote_timer: slint::Timer::default(),
        remote_map: vec![],
        saver_preview: false,
        signin: None,
        login_focus: 0,
        wheel: (0.0, 0.0),
    }
}

fn spawn<T: Send + 'static>(
    fut: impl std::future::Future<Output = T> + Send + 'static,
    then: impl FnOnce(&mut App, T) + Send + 'static,
) {
    // tests run without a runtime: nothing is fetched, and no reply ever arrives
    let Some(rt) = RT.get() else { return };
    rt.spawn(async move {
        let r = fut.await;
        let _ = slint::invoke_from_event_loop(move || {
            with_app(|a| {
                then(a, r);
                a.server_signed_out();
            })
        });
    });
}

// ----- navigation state ----------------------------------------------------------------------
#[derive(Clone)]
#[allow(clippy::large_enum_variant)] // one Page lives at a time; boxing buys nothing
enum Page {
    Home,
    Grid {
        title: String,
        /// remembers the chosen view: a library id, or "history"
        key: String,
        /// what is shown: `all` narrowed by `filter`, in `sort` order
        items: Vec<Item>,
        all: Vec<Item>,
        /// a filter id (see `filter_options`); "all" shows everything
        filter: String,
        focus: usize,
        view: View,
        sort: Sort,
        /// A–Z rail entries: (letter, first item); empty unless sorted by name
        letters: Vec<(String, usize)>,
        zone: Zone,
        /// Showcase rows (built when Showcase is first shown) and the focused one
        rows: Vec<ShowRow>,
        row: usize,
    },
    Series {
        series: Item,
        seasons: Vec<Item>,
        season: usize,
        eps: Vec<Item>,
        ep: usize,
        pane: u8,
    },
    /// a movie's page: backdrop, poster, details and buttons; cast and similar titles below
    Detail {
        item: Item,
        /// the focused button
        focus: usize,
        extras: Rc<api::Extras>,
        /// 0 buttons, 1 cast, 2 more like this
        zone: u8,
        cast: usize,
        sim: usize,
    },
    /// pane 0 = category list, 1 = options of `cat`, 2 = a choice list open over them
    Settings {
        cat: usize,
        focus: usize,
        pane: u8,
    },
    /// area 0 = on-screen keyboard, 1 = results
    Search {
        query: String,
        results: Vec<Item>,
        area: u8,
        kb: usize,
        res: usize,
        /// searching inside one library instead of the whole server
        scope: Option<Rc<Scope>>,
    },
}

#[derive(Clone, Copy, PartialEq)]
enum DetailAction {
    Play { resume: bool },
    SetPlayed(bool),
    Favorite(bool),
    Trailer,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum SettingId {
    Key(u8),
    Conversion,
    SecondSub,
    Screensaver,
    SaverStyle,
    SaverPreview,
    SwitchUser,
    UpNext,
    MatchRate,
    Autoplay,
    Profiles,
    Pin,
    Size,
    /// Settings → Language → Subtitles: subtitle size (also on the control bar)
    SubSize,
    Sounds,
    Volume,
    SoundMode,
    Boost,
    /// Settings → Sound → Audio delay, for the output playing now
    AudioDelay,
    SignOut,
    Info,
    RemoteSetup,
    RemoteReset,
    /// Settings → Bluetooth: the adapter switch, Find speakers, one row per speaker
    BtPower,
    BtSearch,
    BtDevice(u8),
    /// Settings → Sound → Sound output (only with the tv-audio-follow helper)
    Output,
    /// Settings → Bluetooth → Turn off idle speakers (only with the helper on PipeWire)
    BtSleep,
    /// Settings → Language: subtitle choice n (0 = first, 1 = then), the top subtitle, audio
    /// choice n
    SubLang(u8),
    TopLang,
    UiLang,
    AudioLang(u8),
    /// Settings → About → Power: the power menu
    Power,
    /// Settings → About → Version: check for, or install, a new version
    Update,
}

#[derive(Clone, Copy, PartialEq)]
enum ImgSlot {
    Shelf(usize, usize),
    /// Showcase row, card
    Show(usize, usize),
    Grid(usize),
    Episode(usize),
    Backdrop,
    Chooser,
    Search(usize),
    Hero,
    DetailBackdrop,
    DetailPoster,
    DetailCast(usize),
    DetailSimilar(usize),
}

struct Chooser {
    item: Item,
    from: From,
    options: Vec<(String, ChooserAction)>,
    focus: usize,
    /// Seconds left before the next episode starts by itself (None = no countdown).
    countdown: Option<u32>,
}

/// Seconds the "next episode" dialog waits before playing it.
const AUTOPLAY_SECS: u32 = 10;

/// What the PIN pad is for.
#[derive(Clone, PartialEq)]
enum PinMode {
    /// switching to saved account `n`
    Unlock(usize),
    /// choosing a PIN for the current profile, then typing it again
    Set,
    Confirm(String),
}

struct PinPad {
    mode: PinMode,
    digits: String,
    cur: u8,
}

#[derive(Debug, PartialEq)]
enum PinStep {
    Typing,
    /// four digits entered (the pad is cleared for the next try)
    Done(String),
    Cancel,
}

impl PinPad {
    /// ▲ ▼ pick the digit at the cursor, OK (or ▶) takes it, ◀ / Delete removes the last one,
    /// number keys type directly; Back with nothing typed cancels.
    fn press(&mut self, k: &str) -> PinStep {
        let k = k.strip_prefix("char:").unwrap_or(k);
        match k {
            "up" => self.cur = (self.cur + 1) % 10,
            "down" => self.cur = (self.cur + 9) % 10,
            "ok" | "right" => {
                self.digits.push(char::from(b'0' + self.cur));
                self.cur = 0;
            }
            d if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() => {
                self.digits.push_str(d);
                self.cur = 0;
            }
            "left" | "back" | "delete" if !self.digits.is_empty() => {
                self.digits.pop();
                self.cur = 0;
            }
            "back" | "home" => return PinStep::Cancel,
            _ => {}
        }
        if self.digits.len() < 4 {
            return PinStep::Typing;
        }
        self.cur = 0;
        PinStep::Done(std::mem::take(&mut self.digits))
    }
}

/// A profile's colour: the same name always gets the same one.
fn profile_tint(name: &str) -> slint::Color {
    const TINTS: [u32; 8] = [0x7c5cff, 0x2f81f7, 0x2ea043, 0xd29922, 0xdb6d28, 0xcf4fa0, 0x1f9e9e, 0xa371f7];
    let h = name.bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
    let c = TINTS[h as usize % TINTS.len()];
    slint::Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

fn profile_initial(name: &str) -> String {
    name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default()
}

#[derive(Clone)]
enum ChooserAction {
    Play {
        resume: bool,
    },
    OpenSeries(String),
    /// the title's own page (a show's seasons, a movie's details)
    Open,
    Favorite(bool),
    SetPlayed(bool),
    RemoveContinue,
    RemoveHistory,
    Close,
    /// Which version?: play this media source
    Version {
        id: String,
        resume: bool,
    },
    /// the power menu (Settings → About → Restart or turn off)
    Reboot,
    PowerOff,
    /// Which server? (several answered on the network): this one, or type an address
    Server(api::Found),
    TypeServer,
}

/// The kind of the chooser's item while it asks which server to use.
const SERVERS: &str = "Servers";

/// How a play() ended: played (with what's next), or the title has versions to choose from.
#[allow(clippy::large_enum_variant)] // one per play(), never stored
enum Played {
    Done(player::Outcome, Option<Item>),
    Choose(Vec<api::Version>, Option<f64>),
}

/// Which row a title's menu was opened from: decides the "Remove from …" choices.
#[derive(Clone, Copy, Default)]
struct From {
    continue_row: bool,
    history: bool,
}

struct App {
    ui: AppWindow,
    api: Jellyfin,
    epoch: u64, // bumps on every page render; stale image results are dropped
    stack: Vec<Page>,
    page: Page,
    // home
    shelves: Vec<ApiShelf>,
    shelf_cols: Vec<usize>,
    focus_row: usize,
    shelf_models: Vec<Rc<VecModel<Card>>>,
    shelves_model: Rc<VecModel<Shelf>>,
    /// highlighted option in an open Settings choice list
    settings_pick: usize,
    /// library Showcase rows
    show_models: Vec<Rc<VecModel<Card>>>,
    show_rows_model: Rc<VecModel<Shelf>>,
    // windowed list models
    grid_model: Rc<VecModel<Card>>,
    grid_window: (usize, usize),
    ep_model: Rc<VecModel<Card>>,
    ep_window: (usize, usize),
    season_model: Rc<VecModel<Card>>,
    // images
    images: imgcache::Lru<Image>,
    inflight: HashMap<String, Vec<(u64, ImgSlot, usize)>>,
    chooser: Option<Chooser>,
    playing: bool,
    /// Jellyfin remote control (the phone apps): the socket task, and whom it runs for
    /// (server, user, device, token) so it restarts only when that changes.
    cast_task: Option<tokio::task::AbortHandle>,
    cast_for: String,
    /// Commands from the phone for the video playing now.
    player_ctl: Option<tokio::sync::mpsc::UnboundedSender<cast::Cmd>>,
    /// A title the phone asked for while another video played: plays when that one stops.
    cast_next: Option<(Vec<String>, usize, Option<f64>)>,
    /// Where the next `play` starts, when the phone said (seconds).
    start_at: Option<f64>,
    /// Settings → Bluetooth: what BlueZ last said, or why there's no Bluetooth
    bt: bluetooth::State,
    bt_error: Option<String>,
    bt_fetched: Option<Instant>,
    /// which low-battery warnings were given
    battery_watch: bluetooth::BatteryWatch,
    /// a search for speakers runs until then
    bt_search_until: Option<Instant>,
    /// the device being paired, connected… (it can take 10–20 s)
    bt_busy: Option<String>,
    /// where the tv-audio-follow helper keeps the sound outputs (see output.rs)
    audio_dir: std::path::PathBuf,
    /// The output the helper last said sound goes to, to notice when it changes
    out_current: String,
    /// what it offers, read each time Sound or Bluetooth settings are drawn; None = no helper
    outputs: Option<output::Outputs>,
    /// A newer Couchfin release, from the daily check
    update_new: Option<String>,
    update_checked: bool,
    update_checking: bool,
    /// the couchfin-update service is installed, so Update can install by itself
    update_installer: bool,
    /// the service's progress while it runs
    update_running: Option<String>,
    update_timer: slint::Timer,
    /// the version chosen in "Which version?", for the next play()
    play_source: Option<String>,
    fullscreen: bool,
    search_model: Rc<VecModel<Card>>,
    search_seq: u64,             // bumps on every query change; stale results are dropped
    header_focus: Option<usize>, // home page header: Some(0) = Search, Some(1) = Settings
    status_timer: slint::Timer,
    /// hides the volume bar a moment after the last press
    vol_timer: slint::Timer,
    countdown_timer: slint::Timer,
    sounds: sound::Sounds,
    // home banner
    /// Bumped on every page change; replies to requests made before it are dropped.
    nav_gen: u64,
    hero_url: String,
    /// the banner is actually showing `hero_url`'s picture (not just waiting for it)
    hero_shown: bool,
    hero_timer: slint::Timer,
    /// Backdrops are large (960×540), so they get their own small cache.
    backdrops: imgcache::Lru<Image>,
    /// starts the screensaver when no key has been pressed for a while
    idle_timer: slint::Timer,
    /// Adding a user from Settings: Back on the Quick Connect screen returns to this one.
    login_return: Option<api::Account>,
    /// Start-up tries in a row that couldn't reach the server, and a counter that cancels a
    /// waiting retry (see start_failed).
    start_tries: u32,
    start_gen: u32,
    /// the "Who's watching?" picker: the focused profile
    picker: Option<usize>,
    pin: Option<PinPad>,
    /// bumps on every key press: a screensaver request from before it is dropped
    saver_gen: u64,
    /// bumps when a Quick Connect wait is abandoned, so its late result is ignored
    login_gen: u64,
    saver: Option<Saver>,
    saver_timer: slint::Timer,
    /// Settings → Remote: the button-learning screen, while it's open
    wizard: Option<remote::Wizard>,
    /// commands to the couchfin-remote helper for the open wizard
    remote_tx: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    /// the mapping being saved, until the helper confirms it
    remote_saving: Option<Vec<remote::Button>>,
    /// when the wizard last heard a button (it closes itself after a quiet minute)
    remote_last: std::time::Instant,
    remote_timer: slint::Timer,
    /// the helper's saved mapping, as last seen
    remote_map: Vec<remote::Button>,
    /// the screensaver was started from Settings to have a look: no hooks (the TV stays on)
    saver_preview: bool,
    /// signing in with a password, or typing the server's address
    signin: Option<signin::SignIn>,
    /// the sign-in page's buttons: 0 = password, 1 = change server
    login_focus: usize,
    /// mouse wheel movement not yet turned into a ▲ ▼ step
    wheel: (f32, f32),
}

/// The screensaver: backdrops of random titles, one after another.
struct Saver {
    items: Vec<Item>,
    next: usize,
    /// which of the two picture slots is showing (they cross-fade)
    front_b: bool,
}

/// Seconds each screensaver picture stays.
const SAVER_SECS: u64 = 12;

/// "Today", "Yesterday", or "2 Dec" for a Jellyfin LastPlayedDate.
fn played_label(rfc3339: &str) -> String {
    let Ok(t) = chrono::DateTime::parse_from_rfc3339(rfc3339) else { return String::new() };
    let day = t.with_timezone(&chrono::Local).date_naive();
    let today = chrono::Local::now().date_naive();
    match (today - day).num_days() {
        0 => tr("Today").into(),
        1 => tr("Yesterday").into(),
        _ => day.format("%-d %b").to_string(),
    }
}

fn fmt_time(sec: f64) -> String {
    let s = sec as i64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// A steady colour per app name, so app tiles are told apart even without an icon.
fn app_tint(name: &str) -> slint::Color {
    const PALETTE: [u32; 6] = [0x2b4c7e, 0x6b2d5c, 0x1f6f5c, 0x7a4a1c, 0x4b3f8f, 0x255d7a];
    let h = name.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
    let c = PALETTE[h as usize % PALETTE.len()];
    slint::Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

impl App {
    fn card(&self, it: &Item, pos: usize) -> Card {
        let img = self.images.get(&it.image).cloned();
        Card {
            id: it.id.clone().into(),
            title: it.title.clone().into(),
            subtitle: it.subtitle.clone().into(),
            has_img: img.is_some(),
            img: img.unwrap_or_default(),
            // the list view's details line: the subtitle (year, "S1:E2", when watched…) unless
            // the details already start with it
            meta: if it.subtitle.is_empty() || it.meta.starts_with(&it.subtitle) {
                it.meta.clone()
            } else if it.meta.is_empty() {
                it.subtitle.clone()
            } else {
                format!("{} · {}", it.subtitle, it.meta)
            }
            .into(),
            overview: it.overview.clone().into(),
            app: it.kind == "App",
            tint: if it.kind == "App" { app_tint(&it.title) } else { Default::default() },
            progress: it.progress,
            played: it.played,
            unplayed: it.unplayed,
            favorite: it.favorite,
            pos: pos as i32,
        }
    }

    fn status(&mut self, msg: impl Into<SharedString>) {
        self.status_for(msg, 4);
    }

    /// A volume key (`couchfin --volume`, from the kiosk's compositor): changes the box's
    /// volume, then shows it.
    fn volume_key(&mut self, key: &'static str) {
        let ctl = self.api.cfg.volume_control.clone();
        spawn(
            async move {
                tokio::task::spawn_blocking(move || volume::backend(&ctl).and_then(|b| volume::press(&b, key)))
                    .await
                    .ok()
                    .flatten()
            },
            |app, lv| app.show_volume(lv),
        );
    }

    /// The volume after a key: a bar over the menus, or a line over the video.
    fn show_volume(&mut self, lv: Option<volume::Level>) {
        let Some(lv) = lv else {
            self.status(tr("Couldn't change the volume on this device."));
            return;
        };
        let level = if lv.muted || lv.percent == 0 { tr("Muted").to_string() } else { format!("{}%", lv.percent) };
        let out =
            output::read(&self.audio_dir).and_then(|o| o.label(&o.current).map(str::to_string)).unwrap_or_default();
        if self.playing {
            let mut line = format!("{} {}  {level}", tr("Volume"), volume::bar(if lv.muted { 0 } else { lv.percent }));
            if !out.is_empty() {
                line = format!("{line}  ·  {out}");
            }
            if let Some(tx) = &self.player_ctl {
                let _ = tx.send(cast::Cmd::Osd(line));
            }
            return;
        }
        self.ui.set_vol_level(if lv.muted { 0 } else { i32::from(lv.percent.min(100)) });
        self.ui.set_vol_text(level.into());
        self.ui.set_vol_output(out.into());
        self.ui.set_vol_icon(if lv.muted || lv.percent == 0 { icons::MUTED } else { icons::SOUND }.into());
        self.ui.set_vol_shown(true);
        if !lv.muted {
            self.sounds.play(sound::Sfx::Move); // hear the new level
        }
        let weak = self.ui.as_weak();
        self.vol_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(2000), move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_vol_shown(false);
            }
        });
    }

    fn status_for(&mut self, msg: impl Into<SharedString>, secs: u64) {
        let msg = msg.into();
        eprintln!("[status] {msg}");
        self.ui.set_status(msg);
        let weak = self.ui.as_weak();
        self.status_timer.start(slint::TimerMode::SingleShot, Duration::from_secs(secs), move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_status("".into());
            }
        });
    }

    // ---------------------------------------------------------------- images
    fn want_image(&mut self, url: &str, slot: ImgSlot, idx_hint: usize) {
        if url.is_empty() {
            return;
        }
        if let Some(img) = self.images.get(url).or_else(|| self.backdrops.get(url)).cloned() {
            self.apply_image(slot, idx_hint, url, img);
            return;
        }
        // app icons are local files (PNG/SVG with transparency): load them right here
        if url.starts_with('/') {
            match Image::load_from_path(std::path::Path::new(url)) {
                Ok(img) => {
                    self.images.insert(url.to_string(), img.clone());
                    self.apply_image(slot, idx_hint, url, img);
                }
                Err(e) => eprintln!("[apps] can't load icon {url}: {e:?}"),
            }
            return;
        }
        let epoch = self.epoch;
        let entry = self.inflight.entry(url.to_string()).or_default();
        let first = entry.is_empty();
        entry.push((epoch, slot, idx_hint));
        if !first {
            return;
        }
        let api = self.api.clone();
        let url_s = url.to_string();
        spawn(
            async move {
                // the disk cache first: no server round trip, and no waiting for a network slot
                let u = url_s.clone();
                let cached = tokio::task::spawn_blocking(move || imgcache::read(&u)).await.ok().flatten();
                let (bytes, fresh) = match cached {
                    Some(b) => (Some(b), false),
                    None => {
                        let _permit = IMG_SEM.get().unwrap().clone().acquire_owned().await;
                        (api.image_bytes(&url_s).await.ok(), true)
                    }
                };
                let u = url_s.clone();
                let buf = match bytes {
                    Some(bytes) => tokio::task::spawn_blocking(move || {
                        let Ok(img) = image::load_from_memory(&bytes) else {
                            if !fresh {
                                imgcache::forget(&u); // damaged file: fetch it again next time
                            }
                            return None;
                        };
                        if fresh {
                            imgcache::write(&u, &bytes);
                        }
                        let rgb = img.to_rgb8();
                        let (w, h) = rgb.dimensions();
                        Some(SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(rgb.as_raw(), w, h))
                    })
                    .await
                    .ok()
                    .flatten(),
                    None => None,
                };
                (url_s, buf)
            },
            |app, (url, buf)| {
                // failed (network, HTTP, decode): forget it, so the next visit tries again
                let Some(buf) = buf else {
                    app.inflight.remove(&url);
                    return;
                };
                let img = Image::from_rgb8(buf);
                // decoded pictures in memory: backdrops ~1.5 MB each, posters ~0.35 MB; the ones
                // shown longest ago make room (the disk cache brings them back quickly)
                if url.contains("/Images/Backdrop") {
                    app.backdrops.insert(url.clone(), img.clone());
                } else {
                    app.images.insert(url.clone(), img.clone());
                }
                for (epoch, slot, idx) in app.inflight.remove(&url).unwrap_or_default() {
                    if epoch == app.epoch {
                        app.apply_image(slot, idx, &url, img.clone());
                    }
                }
            },
        );
    }

    fn apply_image(&mut self, slot: ImgSlot, _idx: usize, url: &str, img: Image) {
        let set = |m: &VecModel<Card>, i: usize| {
            if let Some(mut c) = m.row_data(i) {
                c.img = img.clone();
                c.has_img = true;
                m.set_row_data(i, c);
            }
        };
        match slot {
            ImgSlot::Shelf(r, c) => {
                if let Some(m) = self.shelf_models.get(r)
                    && self.shelves.get(r).and_then(|s| s.items.get(c)).map(|i| i.image.as_str()) == Some(url)
                {
                    set(m, c);
                }
            }
            ImgSlot::Show(r, c) => {
                if let Some(m) = self.show_models.get(r) {
                    set(m, c);
                }
            }
            ImgSlot::Grid(pos) => {
                let (lo, _) = self.grid_window;
                if pos >= lo {
                    set(&self.grid_model, pos - lo);
                }
            }
            ImgSlot::Episode(pos) => {
                let (lo, _) = self.ep_window;
                if pos >= lo {
                    set(&self.ep_model, pos - lo);
                }
            }
            ImgSlot::Search(pos) => set(&self.search_model, pos),
            ImgSlot::Hero => {
                if self.hero_url == url {
                    self.ui.set_hero_backdrop(img);
                    self.ui.set_hero_has_backdrop(true);
                    self.hero_shown = true;
                }
            }
            ImgSlot::DetailBackdrop => self.ui.set_detail_backdrop(img),
            ImgSlot::DetailCast(i) => {
                if let Some(m) = self.ui.get_detail_cast().as_any().downcast_ref::<VecModel<Card>>() {
                    set(m, i);
                }
            }
            ImgSlot::DetailSimilar(i) => {
                if let Some(m) = self.ui.get_detail_similar().as_any().downcast_ref::<VecModel<Card>>() {
                    set(m, i);
                }
            }
            ImgSlot::DetailPoster => {
                self.ui.set_detail_poster(img);
                self.ui.set_detail_has_poster(true);
            }
            ImgSlot::Backdrop => self.ui.set_series_backdrop(img),
            ImgSlot::Chooser => {
                let mut c = self.ui.get_chooser_card();
                c.img = img;
                c.has_img = true;
                self.ui.set_chooser_card(c);
            }
        }
    }

    // ---------------------------------------------------------------- home
    fn load_home(&mut self) {
        self.ensure_cast();
        let (api, nav) = (self.api.clone(), self.nav_gen);
        spawn(async move { api.home().await }, move |app, r| match r {
            _ if app.nav_gen != nav || !matches!(app.page, Page::Home) || app.ui.get_page() == "login" => {} // you've moved on
            Ok(shelves) => app.show_home(shelves),
            Err(e) => app.status(trf("Couldn't load home: {error}", &[("error", &format!("{e:#}"))])),
        });
    }

    fn show_home(&mut self, shelves: Vec<ApiShelf>) {
        self.update_notice();
        eprintln!(
            "[home] {} shelves: {}",
            shelves.len(),
            shelves.iter().map(|s| format!("{}({})", s.title, s.items.len())).collect::<Vec<_>>().join(", ")
        );
        self.epoch += 1;
        // keep the focused item if it still exists
        let prev_id = self
            .shelves
            .get(self.focus_row)
            .and_then(|s| s.items.get(*self.shelf_cols.get(self.focus_row).unwrap_or(&0)))
            .map(|i| i.id.clone());
        let prev_title = self.shelves.get(self.focus_row).map(|s| s.title.clone());
        self.shelves = shelves;
        self.shelf_cols = vec![0; self.shelves.len()];
        self.focus_row = 0;
        if let Some(t) = prev_title
            && let Some(r) = self.shelves.iter().position(|s| s.title == t)
        {
            self.focus_row = r;
            if let Some(id) = prev_id
                && let Some(c) = self.shelves[r].items.iter().position(|i| i.id == id)
            {
                self.shelf_cols[r] = c;
            }
        }
        self.shelf_models.clear();
        let mut rows = vec![];
        let mut y = 0.0;
        for (ri, s) in self.shelves.iter().enumerate() {
            let m =
                Rc::new(VecModel::from(s.items.iter().enumerate().map(|(i, it)| self.card(it, i)).collect::<Vec<_>>()));
            rows.push(Shelf {
                title: shelf_title(&s.title).into(),
                wide: s.wide,
                items: ModelRc::from(m.clone()),
                col: self.shelf_cols[ri] as i32,
                y,
                scroll_x: 0.0,
            });
            self.shelf_models.push(m);
            y += shelf_h(s.wide);
        }
        self.shelves_model.set_vec(rows);
        self.page = Page::Home;
        self.stack.clear();
        self.ui.set_page("home".into());
        self.update_home_scroll();
        for (ri, s) in self.shelves.clone().iter().enumerate() {
            for (ci, it) in s.items.iter().enumerate().take(12) {
                self.want_image(&it.image, ImgSlot::Shelf(ri, ci), ci);
            }
        }
    }

    /// Shows `it` in the home banner. Text changes at once; the backdrop loads once focus
    /// has rested for a moment, so scrolling quickly never waits on big images.
    fn set_hero(&mut self, it: &Item) {
        let (title, subtitle) = match it.kind.as_str() {
            "Episode" => (it.title.clone(), it.subtitle.clone()),
            _ => (it.title.clone(), String::new()),
        };
        self.ui.set_hero_title(title.into());
        self.ui.set_hero_subtitle(subtitle.into());
        let meta = match it.kind.as_str() {
            "CollectionFolder" | "UserView" | "Folder" | "BoxSet" => tr("Library").to_string(),
            "App" => tr("App").to_string(),
            _ => it.meta.clone(),
        };
        self.ui.set_hero_meta(meta.into());
        self.ui.set_hero_overview(it.overview.clone().into());
        if it.backdrop == self.hero_url && self.hero_shown {
            return;
        }
        self.hero_url = it.backdrop.clone();
        self.hero_shown = false;
        self.ui.set_hero_has_backdrop(false);
        if it.backdrop.is_empty() {
            self.hero_timer.stop();
            return;
        }
        if let Some(img) = self.backdrops.get(&it.backdrop).cloned() {
            self.ui.set_hero_backdrop(img);
            self.ui.set_hero_has_backdrop(true);
            self.hero_shown = true;
            return;
        }
        let url = it.backdrop.clone();
        self.hero_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(220), move || {
            with_app(|a| {
                if a.hero_url == url {
                    a.want_image(&url, ImgSlot::Hero, 0);
                }
            })
        });
    }

    fn update_home_scroll(&mut self) {
        let r = self.focus_row;
        if let Some(mut row) = self.shelves_model.row_data(r) {
            let s = &self.shelves[r];
            let step = (if s.wide { wide_w() } else { home_poster_w() }) + GAP;
            let col = self.shelf_cols[r];
            let visible = ((SCREEN_W - 2.0 * MARGIN) / step).floor() as usize;
            let max_first = s.items.len().saturating_sub(visible);
            let first = col.saturating_sub(1).min(max_first);
            row.col = col as i32;
            row.scroll_x = first as f32 * step;
            let y = row.y;
            self.shelves_model.set_row_data(r, row);
            self.ui.set_focus_row(r as i32);
            self.ui.set_home_scroll((y - 8.0).max(0.0));
            let hero = s.items.get(col).cloned();
            // prefetch images around the focus
            let urls: Vec<_> =
                s.items.iter().enumerate().skip(first).take(visible + 4).map(|(i, it)| (i, it.image.clone())).collect();
            for (i, u) in urls {
                self.want_image(&u, ImgSlot::Shelf(r, i), i);
            }
            if let Some(it) = hero {
                self.set_hero(&it);
            }
        }
    }

    fn home_key(&mut self, k: &str) -> bool {
        // no rows (the home request failed, or this user has nothing yet): the header still
        // works, and OK on nothing tries again
        if self.shelves.is_empty() && self.header_focus.is_none() {
            match k {
                "up" => {
                    self.header_focus = Some(0);
                    self.ui.set_header_focus(0);
                }
                "ok" => self.load_home(),
                _ => {}
            }
            return true;
        }
        if let Some(h) = self.header_focus {
            let nh = match k {
                "left" => Some(h.saturating_sub(1)),
                "right" => Some((h + 1).min(if self.api.cfg.profiles { 3 } else { 2 })),
                "down" => None,
                "ok" => {
                    match h {
                        0 => self.open_search(String::new()),
                        1 => self.open_history(),
                        2 => self.open_settings(),
                        _ => self.open_profiles(),
                    }
                    return true;
                }
                _ => Some(h),
            };
            self.header_focus = nh;
            self.ui.set_header_focus(nh.map_or(-1, |n| n as i32));
            if nh.is_none() {
                self.ui.set_focus_row(self.focus_row as i32); // focus back on the shelves
            }
            return true;
        }
        let r = self.focus_row;
        match k {
            "up" if r == 0 => {
                self.header_focus = Some(0);
                self.ui.set_header_focus(0);
                self.ui.set_focus_row(-1); // only one thing looks focused
                return true;
            }
            "up" if r > 0 => self.focus_row -= 1,
            "down" if r + 1 < self.shelves.len() => self.focus_row += 1,
            "left" if self.shelf_cols[r] > 0 => self.shelf_cols[r] -= 1,
            "right" if self.shelf_cols[r] + 1 < self.shelves[r].items.len() => self.shelf_cols[r] += 1,
            "ok" => {
                if let Some(it) = self.shelves[r].items.get(self.shelf_cols[r]).cloned() {
                    self.open(it);
                }
                return true;
            }
            "refresh" | "home" => {
                self.load_home();
                return true;
            }
            _ => return false,
        }
        // previous row keeps its col; just re-mark focus on old row
        if let Some(mut row) = self.shelves_model.row_data(r) {
            row.col = self.shelf_cols[r] as i32;
            self.shelves_model.set_row_data(r, row);
        }
        self.update_home_scroll();
        true
    }

    // ---------------------------------------------------------------- open/dispatch
    fn open(&mut self, it: Item) {
        match it.kind.as_str() {
            "Series" => self.open_series(it, None),
            "Season" => {
                let sid = it.series_id.clone();
                let season_id = it.id.clone();
                let (api, nav) = (self.api.clone(), self.nav_gen);
                spawn(async move { api.get_item(&sid).await }, move |app, r| {
                    if let (Ok(series), true) = (r, app.nav_gen == nav) {
                        app.open_series(series, Some(season_id));
                    }
                });
            }
            "Movie" | "Video" | "MusicVideo" => self.open_detail(it),
            "Episode" => self.open_chooser(it),
            "App" => self.launch_app(&it),
            _ => self.open_grid(it), // libraries, collections, folders
        }
    }

    /// Runs a configured app (`apps` in config.json). Couchfin keeps running; kiosk setups
    /// usually make the command end the session so the app can take over the screen.
    fn launch_app(&mut self, it: &Item) {
        let Some(app) = it.id.parse::<usize>().ok().and_then(|n| self.api.cfg.apps.get(n)) else { return };
        eprintln!("[apps] {}: {}", app.name, app.command);
        match std::process::Command::new("sh").arg("-c").arg(&app.command).spawn() {
            Ok(mut child) => {
                std::thread::spawn(move || child.wait()); // reap it, no zombie
                self.status(trf("Opening {app}…", &[("app", &app.name)]))
            }
            Err(e) => {
                self.status(trf("Couldn't open {app}: {error}", &[("app", &app.name), ("error", &e.to_string())]))
            }
        }
    }

    fn push(&mut self) {
        self.nav_gen += 1;
        let cur = std::mem::replace(&mut self.page, Page::Home);
        self.stack.push(cur);
    }

    fn back(&mut self) -> bool {
        if let Some(prev) = self.stack.pop() {
            self.nav_gen += 1;
            self.page = prev.clone();
            match prev {
                Page::Home => {
                    self.ui.set_page("home".into());
                    self.load_home(); // progress may have changed
                }
                Page::Grid { .. } => self.render_grid(),
                Page::Series { .. } => self.render_series(),
                Page::Search { .. } => self.render_search(),
                Page::Settings { .. } => self.render_settings(),
                Page::Detail { .. } => self.render_detail(),
            }
            true
        } else {
            false
        }
    }

    // ---------------------------------------------------------------- search
    fn open_search(&mut self, first: String) {
        self.open_search_in(first, None);
    }

    fn open_search_in(&mut self, first: String, scope: Option<Rc<Scope>>) {
        self.header_focus = None;
        self.ui.set_header_focus(-1);
        self.push();
        self.page = Page::Search { query: String::new(), results: vec![], area: 0, kb: 0, res: 0, scope };
        self.search_seq += 1;
        SEARCH_SEQ.store(self.search_seq, std::sync::atomic::Ordering::Relaxed);
        self.ui.set_search_keys(ModelRc::from(Rc::new(VecModel::from(
            SEARCH_KEYS.iter().map(|k| SharedString::from(*k)).collect::<Vec<_>>(),
        ))));
        self.render_search();
        if !first.is_empty() {
            self.search_edit(|q| q.push_str(&first));
        }
    }

    fn render_search(&mut self) {
        let Page::Search { query, results, area, kb, res, scope } = &self.page else { return };
        let (query, results, area, kb, res) = (query.clone(), results.clone(), *area, *kb, *res);
        let scoped = scope.as_ref().map(|s| s.title.clone());
        self.ui.set_search_title(match &scoped {
            Some(t) => trf("Search in {library}", &[("library", t)]).into(),
            None => tr("Search").into(),
        });
        self.epoch += 1;
        self.ui.set_page("search".into());
        self.ui.set_search_query(query.clone().into());
        self.ui.set_search_hint(
            if query.is_empty() {
                match &scoped {
                    Some(_) => tr("Type to search this library (pinyin and romanised Korean work too)").to_string(),
                    None => tr("Find movies, shows and episodes").to_string(),
                }
            } else if results.is_empty() {
                trf("Nothing found for “{query}”", &[("query", &query)])
            } else if results.len() == 1 {
                tr("1 result").to_string()
            } else {
                trf("{count} results", &[("count", &results.len().to_string())])
            }
            .into(),
        );
        let cards: Vec<_> = results.iter().enumerate().map(|(i, it)| self.card(it, i)).collect();
        self.search_model.set_vec(cards);
        for (i, it) in results.iter().enumerate() {
            self.want_image(&it.image, ImgSlot::Search(i), i);
        }
        self.ui.set_search_area(area as i32);
        self.ui.set_search_kb_focus(kb as i32);
        self.ui.set_search_res_focus(res as i32);
        self.ui.set_search_scroll(((res / res_cols()) as f32 * res_row_h() - res_row_h()).max(0.0));
    }

    /// Changes the query, then searches once typing pauses for 350 ms.
    fn search_edit(&mut self, f: impl FnOnce(&mut String)) {
        let Page::Search { query, .. } = &mut self.page else { return };
        f(query);
        let term = query.trim().to_string();
        self.ui.set_search_query(query.clone().into());
        self.search_seq += 1;
        let seq = self.search_seq;
        if term.is_empty() {
            if let Page::Search { results, res, area, .. } = &mut self.page {
                results.clear();
                *res = 0;
                *area = 0;
            }
            self.render_search();
            return;
        }
        // inside a library: filter what is already loaded, right away
        if let Page::Search { scope: Some(sc), results, res, .. } = &mut self.page {
            let q = collate::latin(&term);
            let q_tight: String = q.chars().filter(|c| !c.is_whitespace()).collect();
            let raw = term.to_lowercase();
            *results = sc
                .items
                .iter()
                .filter(|it| {
                    let l = collate::latin(&it.title);
                    it.title.to_lowercase().contains(&raw)
                        || l.contains(&q)
                        || l.chars().filter(|c| !c.is_whitespace()).collect::<String>().contains(&q_tight)
                        || collate::initials(&it.title).starts_with(&q_tight)
                })
                .take(200)
                .cloned()
                .collect();
            *res = 0;
            self.render_search();
            return;
        }
        self.ui.set_search_hint(tr("Searching…").into());
        let api = self.api.clone();
        spawn(
            async move {
                tokio::time::sleep(Duration::from_millis(350)).await;
                if SEARCH_SEQ.load(std::sync::atomic::Ordering::Relaxed) != seq {
                    return None; // a newer keystroke superseded this one
                }
                Some(api.search(&term).await)
            },
            move |app, r| {
                let Some(r) = r else { return };
                if app.search_seq != seq || !matches!(app.page, Page::Search { .. }) {
                    return;
                }
                match r {
                    Ok(list) => {
                        if let Page::Search { results, res, area, .. } = &mut app.page {
                            if list.is_empty() {
                                *area = 0; // nothing to focus on the right
                            }
                            *results = list;
                            *res = 0;
                        }
                        app.render_search();
                    }
                    Err(e) => {
                        app.ui.set_search_hint(trf("Search failed: {error}", &[("error", &format!("{e:#}"))]).into())
                    }
                }
            },
        );
        SEARCH_SEQ.store(seq, std::sync::atomic::Ordering::Relaxed);
    }

    fn search_key(&mut self, k: &str) -> bool {
        let Page::Search { results, area, kb, res, .. } = &mut self.page else { return false };
        let n_keys = SEARCH_KEYS.len();
        let n_res = results.len();
        if let Some(c) = k.strip_prefix("char:") {
            let typed: String = c.chars().filter(|ch| ch.is_alphanumeric() || *ch == ' ').collect();
            if !typed.is_empty() {
                self.search_edit(|q| q.push_str(&typed.to_lowercase()));
            }
            return true;
        }
        if k == "delete" {
            self.search_edit(|q| {
                q.pop();
            });
            return true;
        }
        if *area == 1 && n_res == 0 {
            *area = 0;
        }
        if *area == 0 {
            let f = (*kb).min(n_keys - 1);
            match k {
                "left" if f % KB_COLS > 0 => *kb -= 1,
                "right" if (f + 1) % KB_COLS != 0 && f + 1 < n_keys => *kb += 1,
                "right" if n_res > 0 => {
                    *area = 1;
                    *res = ((f / KB_COLS) * res_cols()).min(n_res - 1) / res_cols() * res_cols();
                }
                "up" if f >= KB_COLS => *kb -= KB_COLS,
                "down" if f + KB_COLS < n_keys => *kb += KB_COLS,
                "down" if f / KB_COLS < (n_keys - 1) / KB_COLS => *kb = n_keys - 1,
                "ok" => {
                    let key = SEARCH_KEYS[f];
                    match key {
                        "space" => self.search_edit(|q| q.push(' ')),
                        "del" => self.search_edit(|q| {
                            q.pop();
                        }),
                        "clear" => self.search_edit(|q| q.clear()),
                        _ => self.search_edit(|q| q.push_str(key)),
                    }
                    return true;
                }
                "left" | "right" | "up" | "down" => return true,
                _ => return false,
            }
        } else {
            let f = *res;
            match k {
                "left" if f % res_cols() > 0 => *res -= 1,
                "left" => {
                    *area = 0;
                    // same row on the keyboard, rightmost key (the last row is shorter)
                    let row_start = ((f / res_cols()) * KB_COLS).min(n_keys - 1) / KB_COLS * KB_COLS;
                    *kb = (row_start + KB_COLS - 1).min(n_keys - 1);
                }
                "right" if (f + 1) % res_cols() != 0 && f + 1 < n_res => *res += 1,
                "up" if f >= res_cols() => *res -= res_cols(),
                "down" if f + res_cols() < n_res => *res += res_cols(),
                "down" if f / res_cols() < (n_res - 1) / res_cols() => *res = n_res - 1,
                "ok" => {
                    if let Some(it) = results.get(f).cloned() {
                        self.open(it);
                    }
                    return true;
                }
                "right" | "up" | "down" => return true,
                _ => return false,
            }
        }
        let (area, kb, res) = (*area, *kb, *res);
        self.ui.set_search_area(area as i32);
        self.ui.set_search_kb_focus(kb as i32);
        self.ui.set_search_res_focus(res as i32);
        self.ui.set_search_scroll(((res / res_cols()) as f32 * res_row_h() - res_row_h()).max(0.0));
        true
    }

    // ---------------------------------------------------------------- history
    fn open_history(&mut self) {
        self.header_focus = None;
        self.ui.set_header_focus(-1);
        self.ui.set_focus_row(self.focus_row as i32);
        let (api, nav) = (self.api.clone(), self.nav_gen);
        self.status(tr("Loading…"));
        spawn(async move { api.history().await }, move |app, r| match r {
            _ if app.nav_gen != nav => {}
            Ok(mut items) if !items.is_empty() => {
                for it in &mut items {
                    let when = played_label(&it.last_played);
                    it.subtitle = if it.kind == "Episode" { format!("{when} · {}", it.subtitle) } else { when };
                }
                app.push();
                let view = app.view_for("history");
                app.page = Page::Grid {
                    title: tr("History").into(),
                    key: "history".into(),
                    all: items.clone(),
                    items,
                    filter: "all".into(),
                    focus: 0,
                    view,
                    sort: Sort::Added, // unused: History stays in watched order
                    letters: vec![],
                    zone: Zone::Items,
                    rows: vec![],
                    row: 0,
                };
                app.ui.set_status("".into());
                app.render_grid();
            }
            Ok(_) => app.status(tr("Nothing watched yet")),
            Err(e) => app.status(trf("Couldn't load history: {error}", &[("error", &format!("{e:#}"))])),
        });
    }

    // ---------------------------------------------------------------- detail (movies)
    fn open_detail(&mut self, it: Item) {
        self.push();
        let id = it.id.clone();
        self.page = Page::Detail { item: it, focus: 0, extras: Rc::default(), zone: 0, cast: 0, sim: 0 };
        self.render_detail();
        // library lists don't carry the description and genres: fetch the full item, and the
        // cast, similar titles and trailers
        let (api, want, uid) = (self.api.clone(), id.clone(), self.api.cfg.user_id.clone());
        spawn(async move { tokio::join!(api.get_item(&want), api.extras(&want)) }, move |app, (full, extras)| {
            if let Page::Detail { item, extras: ex, .. } = &mut app.page
                && item.id == id
                && app.api.cfg.user_id == uid
            {
                if let Ok(full) = full {
                    *item = full;
                }
                if let Ok(e) = extras {
                    *ex = Rc::new(e);
                }
                app.render_detail();
            }
        });
    }

    fn detail_options(it: &Item, ex: &api::Extras) -> Vec<(String, DetailAction)> {
        let mut o = vec![];
        if it.progress > 0.01 && it.progress < 0.95 && it.runtime_min > 0 {
            let at = it.progress as f64 * it.runtime_min as f64 * 60.0;
            o.push((trf("Resume {time}", &[("time", &fmt_time(at))]), DetailAction::Play { resume: true }));
            o.push((tr("Start over").into(), DetailAction::Play { resume: false }));
        } else {
            o.push((tr("Play").into(), DetailAction::Play { resume: false }));
        }
        if !ex.local_trailers.is_empty() || (!ex.remote_trailers.is_empty() && player::can_play_web()) {
            o.push((tr("Trailer").into(), DetailAction::Trailer));
        }
        o.push(if it.played {
            (tr("Mark unwatched").into(), DetailAction::SetPlayed(false))
        } else {
            (tr("Mark watched").into(), DetailAction::SetPlayed(true))
        });
        o.push(if it.favorite {
            (tr("♥ Favourite").into(), DetailAction::Favorite(false))
        } else {
            (tr("♡ Favourite").into(), DetailAction::Favorite(true))
        });
        o
    }

    fn render_detail(&mut self) {
        self.epoch += 1;
        let Page::Detail { item, focus, extras, zone, cast, sim } = &self.page else { return };
        let (it, focus, ex, zone, cast, sim) = (item.clone(), *focus, extras.clone(), *zone, *cast, *sim);
        let opts = Self::detail_options(&it, &ex);
        self.ui.set_detail_title(it.title.clone().into());
        self.ui.set_detail_meta(it.meta.clone().into());
        self.ui.set_detail_overview(it.overview.clone().into());
        self.ui.set_detail_progress(if it.played { 0.0 } else { it.progress });
        self.ui.set_detail_options(ModelRc::from(Rc::new(VecModel::from(
            opts.iter().map(|(t, _)| SharedString::from(t.as_str())).collect::<Vec<_>>(),
        ))));
        self.ui.set_detail_focus(focus.min(opts.len() - 1) as i32);
        self.ui.set_detail_backdrop(Image::default());
        self.ui.set_detail_poster(Image::default());
        self.ui.set_detail_has_poster(false);
        let cast_cards: Vec<Card> = ex
            .people
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let img = self.images.get(&p.image).cloned();
                Card {
                    id: p.id.clone().into(),
                    title: p.name.clone().into(),
                    subtitle: p.role.clone().into(),
                    has_img: img.is_some(),
                    img: img.unwrap_or_default(),
                    pos: i as i32,
                    ..Default::default()
                }
            })
            .collect();
        let sim_cards: Vec<Card> = ex.similar.iter().enumerate().map(|(i, it)| self.card(it, i)).collect();
        self.ui.set_detail_cast(ModelRc::from(Rc::new(VecModel::from(cast_cards))));
        self.ui.set_detail_similar(ModelRc::from(Rc::new(VecModel::from(sim_cards))));
        self.set_detail_zone(zone, cast, sim);
        self.ui.set_page("detail".into());
        let poster = self.api.image_url(&it.id, "Primary", 230 * 2, 345 * 2, "");
        self.want_image(&it.backdrop, ImgSlot::DetailBackdrop, 0);
        self.want_image(&poster, ImgSlot::DetailPoster, 0);
        for (i, p) in ex.people.iter().enumerate() {
            self.want_image(&p.image, ImgSlot::DetailCast(i), i);
        }
        for (i, s) in ex.similar.iter().enumerate() {
            self.want_image(&s.image, ImgSlot::DetailSimilar(i), i);
        }
    }

    fn set_detail_zone(&mut self, zone: u8, cast: usize, sim: usize) {
        self.ui.set_detail_zone(zone as i32);
        self.ui.set_detail_cast_col(cast as i32);
        self.ui.set_detail_sim_col(sim as i32);
    }

    fn detail_key(&mut self, k: &str) -> bool {
        let Page::Detail { item, focus, extras, zone, cast, sim } = &mut self.page else { return false };
        let ex = extras.clone();
        let opts = Self::detail_options(item, &ex);
        // the rows below the buttons, top to bottom: 1 cast, 2 more like this
        let zones: Vec<u8> = [(1u8, !ex.people.is_empty()), (2, !ex.similar.is_empty())]
            .into_iter()
            .filter(|z| z.1)
            .map(|z| z.0)
            .collect();
        let below = zones.iter().copied().find(|z| *z > *zone);
        let above = zones.iter().copied().rev().find(|z| *z < *zone).unwrap_or(0);
        match (*zone, k) {
            (_, "down") if below.is_some() => *zone = below.unwrap_or(0),
            (z, "up") if z > 0 => *zone = above,
            (0, "left") if *focus > 0 => *focus -= 1,
            (0, "right") if *focus + 1 < opts.len() => *focus += 1,
            (1, "left") if *cast > 0 => *cast -= 1,
            (1, "right") if *cast + 1 < ex.people.len() => *cast += 1,
            (2, "left") if *sim > 0 => *sim -= 1,
            (2, "right") if *sim + 1 < ex.similar.len() => *sim += 1,
            (1, "ok") => {
                if let Some(p) = ex.people.get(*cast).cloned() {
                    self.open_person(p);
                }
                return true;
            }
            (2, "ok") => {
                if let Some(it) = ex.similar.get(*sim).cloned() {
                    self.open(it);
                }
                return true;
            }
            (0, "ok") => {
                let it = item.clone();
                match opts[(*focus).min(opts.len() - 1)].1 {
                    DetailAction::Play { resume } => self.play(it, resume),
                    DetailAction::Favorite(fav) => self.set_favorite(it, fav),
                    DetailAction::SetPlayed(played) => self.set_watched(it, played),
                    DetailAction::Trailer => {
                        if let Some(t) = ex.local_trailers.first().cloned() {
                            self.play(t, false);
                        } else if let Some((name, url)) = ex.remote_trailers.first().cloned() {
                            self.play_web(format!("{} — {name}", it.title), url);
                        }
                    }
                }
                return true;
            }
            (_, "left" | "right" | "up" | "down") => return true,
            _ => return false,
        }
        let (z, f, c, s) = (*zone, *focus, *cast, *sim);
        self.ui.set_detail_focus(f as i32);
        self.set_detail_zone(z, c, s);
        true
    }

    /// A person's titles in this library, as a library page.
    fn open_person(&mut self, p: api::Person) {
        let (api, nav, id) = (self.api.clone(), self.nav_gen, p.id.clone());
        self.status(tr("Loading…"));
        spawn(async move { api.person_items(&id).await }, move |app, r| match r {
            _ if app.nav_gen != nav => {}
            Ok(items) if !items.is_empty() => {
                app.ui.set_status("".into());
                // one shared key: a person's page remembers its view and sort for every person
                app.show_list(p.name.clone(), "person".into(), items, Sort::Year);
            }
            Ok(_) => app.status(trf("Nothing else with {person} here", &[("person", &p.name)])),
            Err(e) => app.status(trf("Couldn't load: {error}", &[("error", &format!("{e:#}"))])),
        });
    }

    // ---------------------------------------------------------------- settings
    const CATS: [&'static str; 8] = [
        n_!("Playback"),
        n_!("Remote"),
        n_!("Sound"),
        n_!("Bluetooth"),
        n_!("Display"),
        n_!("Language"),
        n_!("Account"),
        n_!("About"),
    ];

    /// An icon for each of CATS.
    const CAT_ICONS: [&'static str; 8] = [
        icons::PLAYBACK,
        icons::REMOTE,
        icons::SOUND,
        icons::BLUETOOTH,
        icons::DISPLAY,
        icons::LANGUAGE,
        icons::ACCOUNT,
        icons::ABOUT,
    ];

    fn open_settings(&mut self) {
        self.header_focus = None;
        self.ui.set_header_focus(-1);
        self.push();
        self.page = Page::Settings { cat: 0, focus: 0, pane: 0 };
        self.render_settings();
    }

    /// Rows of one settings category: (id, label, value, description).
    fn settings_rows(&self, cat: usize) -> Vec<(SettingId, String, String, String)> {
        if cat == CAT_BT {
            return self.bt_rows();
        }
        let mut rows: Vec<_> =
            self.fixed_rows(cat).into_iter().map(|(id, l, v, d)| (id, l.to_string(), v, d.to_string())).collect();
        if cat == CAT_SOUND
            && let Some(o) = &self.outputs
        {
            let mut d = tr("Where the sound comes out: this box's speakers, the TV over HDMI, a USB sound card or headset, or a Bluetooth speaker. Automatic switches to whatever you plug in or connect, and back when it goes. Changes within a couple of seconds, a video that's playing included.").to_string();
            if o.choice != output::AUTO && o.choice != o.current {
                let chosen = o.options().iter().find(|x| x.0 == o.choice).map(|x| x.1.clone());
                let s = trf(
                    "{chosen} can't play right now, so sound goes to {current} until it can.",
                    &[
                        ("chosen", chosen.as_deref().unwrap_or(tr("The chosen output"))),
                        ("current", o.label(&o.current).unwrap_or(tr("the built-in output"))),
                    ],
                );
                d = format!("{s} {d}");
            }
            rows.insert(0, (SettingId::Output, tr("Sound output").into(), o.value(), d));
        }
        for r in rows.iter_mut().filter(|r| r.0 == SettingId::Update) {
            (r.2, r.3) = (self.update_value(), self.update_desc());
        }
        rows
    }

    /// Settings → Bluetooth: one row while there's no Bluetooth, else the switch, Find speakers
    /// and the speakers BlueZ knows.
    fn bt_rows(&self) -> Vec<(SettingId, String, String, String)> {
        let how_sound = tr(
            "Sound goes to the speaker once it's connected, and back to this device's own output when it disconnects. Bluetooth sound runs a fraction of a second late.",
        );
        let Some(_) = &self.bt.adapter else {
            let (v, d) = match &self.bt_error {
                Some(e) => (tr("Not available").to_string(), e.clone()),
                None => (tr("Looking…").to_string(), tr("Asking the Bluetooth service what's here.").to_string()),
            };
            return vec![(SettingId::Info, tr("Bluetooth").into(), v, d)];
        };
        let mut rows = vec![(
            SettingId::BtPower,
            tr("Bluetooth").to_string(),
            if self.bt.powered { tr("On") } else { tr("Off") }.to_string(),
            format!(
                "{} {how_sound}",
                tr("Play videos through Bluetooth speakers or headphones, and games with Bluetooth controllers.")
            ),
        )];
        if !self.bt.powered {
            return rows;
        }
        // the helper watches what plays; it can only with PipeWire
        if output::moves_itself(&self.audio_dir) {
            let mins = output::bt_sleep(&self.audio_dir);
            rows.push((
                SettingId::BtSleep,
                tr("Turn off idle speakers").to_string(),
                tr(BT_SLEEP.iter().find(|m| m.1 == mins).map_or(n_!("Never"), |m| m.0)).to_string(),
                tr("A Bluetooth speaker that plays nothing for this long is disconnected, so it can switch itself off and save its battery. Turn it on again to use it.").to_string(),
            ));
        }
        let searching = self.bt_search_until.is_some();
        let search = (
            SettingId::BtSearch,
            tr("Find speakers, headphones or controllers").to_string(),
            if searching { tr("Searching…").to_string() } else { String::new() },
            tr("Put it in pairing mode, then press OK here. Speakers and headphones: usually a long press on the Bluetooth button. Game controllers: hold the pairing button (on many, Home together with Share or Select). It shows up below in a few seconds.").to_string(),
        );
        // my devices first (connected, then paired), then Find speakers and what it found
        let mine = self.bt.devices.iter().filter(|d| d.paired || d.connected).count();
        for (i, d) in self.bt.devices.iter().enumerate().take(usize::from(u8::MAX)) {
            if i == mine {
                rows.push(search.clone());
            }
            let value = if self.bt_busy.as_deref() == Some(d.path.as_str()) {
                tr("Working…").to_string()
            } else {
                let st = if self.bt_plays_here(d) {
                    tr("Sound plays here")
                } else if d.connected {
                    tr("Connected")
                } else if d.paired {
                    tr("Not connected")
                } else {
                    tr("New")
                };
                match d.battery {
                    Some(b) if d.connected => format!("{st} · {b}%"),
                    _ => st.to_string(),
                }
            };
            let pad = d.kind == bluetooth::Kind::Gamepad;
            let desc = match (d.connected, d.paired) {
                (true, _) if pad => {
                    tr("Connected. Its buttons work in Couchfin and in games. OK to disconnect or forget it.").into()
                }
                (false, true) if pad => {
                    tr("Paired. Press its Home button to connect it, or OK here to connect or forget it.").into()
                }
                (true, _) if self.bt_can_play_here(d) => trf(
                    "Connected, but sound goes to {output} now. OK to play the sound here, disconnect or forget it.",
                    &[(
                        "output",
                        self.outputs.as_ref().and_then(|o| o.label(&o.current)).unwrap_or(tr("another output")),
                    )],
                ),
                (true, _) => trf("Playing through {device}. OK to disconnect or forget it.", &[("device", &d.name)]),
                (false, true) => format!("{} {how_sound}", tr("Paired. OK to connect, or forget it.")),
                _ => tr("Found nearby. OK pairs and connects it.").into(),
            };
            rows.push((SettingId::BtDevice(i as u8), d.name.clone(), value, desc));
        }
        if mine >= self.bt.devices.len() {
            rows.push(search);
        }
        rows
    }

    fn fixed_rows(&self, cat: usize) -> Vec<(SettingId, &'static str, String, &'static str)> {
        let c = &self.api.cfg;
        let k = &c.player_keys;
        let on = |b: bool| if b { tr("On") } else { tr("Off") }.to_string();
        let vol = match c.sound_volume {
            v if v < 0.2 => n_!("Quiet"),
            v if v < 0.45 => n_!("Medium"),
            _ => n_!("Loud"),
        };
        let key_desc = tr("What this remote button does while a video plays.");
        match cat {
            0 => vec![
                (
                    SettingId::SecondSub,
                    tr("Second subtitle"),
                    on(c.second_sub_on()),
                    tr(
                        "Two subtitles at once, for example one you know and one you're learning. While watching, the subtitle menu (▲) has a Bottom and a Top column: put any track on either line. Each show remembers its pair.",
                    ),
                ),
                (
                    SettingId::Conversion,
                    tr("Server conversion"),
                    tr(CONVERSIONS.iter().find(|m| m.0 == c.server_conversion).map_or(n_!("Automatic"), |m| m.1))
                        .into(),
                    tr("Automatic: the server converts only videos this device can't play smoothly by itself."),
                ),
                (
                    SettingId::MatchRate,
                    tr("Match frame rate"),
                    on(c.match_frame_rate),
                    tr(
                        "While a video plays, the TV switches to a refresh rate that suits it (a 25 fps film at 50 Hz), so motion doesn't stutter. The screen may go dark for a second when it starts and ends.",
                    ),
                ),
                (
                    SettingId::UpNext,
                    tr("Up next during credits"),
                    on(c.up_next),
                    tr("When an episode's end credits start, a card shows the next episode, with Play now and Cancel."),
                ),
                (
                    SettingId::Autoplay,
                    tr("Autoplay next episode"),
                    on(c.autoplay),
                    tr("The next episode starts by itself after a short countdown. Cancel stops it for that time."),
                ),
            ],
            1 => vec![
                (
                    SettingId::RemoteSetup,
                    tr("Set up remote"),
                    if !remote::helper_up() {
                        tr("Needs couchfin-remote").into()
                    } else if self.remote_map.is_empty() {
                        tr("Not set up").into()
                    } else {
                        format!("{} button(s) learned", self.remote_map.len())
                    },
                    if remote::helper_up() {
                        tr(
                            "For a new remote, or buttons that do nothing: press each of its buttons once when asked, so OK, Back, Home, Menu, play/pause… work here.",
                        )
                    } else {
                        tr("Learning buttons needs the couchfin-remote helper running on this device (see the README).")
                    },
                ),
                (SettingId::Key(0), tr("Up"), player::action_label(&k.up).into(), key_desc),
                (SettingId::Key(1), tr("Down"), player::action_label(&k.down).into(), key_desc),
                (SettingId::Key(2), tr("Left"), player::action_label(&k.left).into(), key_desc),
                (SettingId::Key(3), tr("Right"), player::action_label(&k.right).into(), key_desc),
                (
                    SettingId::Key(4),
                    tr("OK"),
                    player::action_label(&k.ok).into(),
                    tr("\"Show controls\" opens a bar with play/pause, seek, subtitles, audio and next episode."),
                ),
                (
                    SettingId::RemoteReset,
                    tr("Forget learned buttons"),
                    if self.remote_map.is_empty() { tr("Nothing learned").into() } else { String::new() },
                    tr(
                        "Puts every remote back the way it came: every button learned in Set up remote is forgotten. Asks before it does.",
                    ),
                ),
            ],
            2 => vec![
                (
                    SettingId::SoundMode,
                    tr("Video sound"),
                    player::sound_label(&c.sound_mode).into(),
                    tr(
                        "Night mode evens out the volume: quiet speech comes up, explosions and music come down. Clear voices lifts the dialogue over music and effects. Also on the control bar while watching.",
                    ),
                ),
                (
                    SettingId::Boost,
                    tr("Volume boost"),
                    player::boost_label(c.sound_boost),
                    tr(
                        "Makes videos louder, like Kodi's volume amplification, for quiet speakers or quietly mixed videos. Loud scenes are kept from crackling. Also under the control bar's Sound button, in 1 dB steps.",
                    ),
                ),
                (
                    SettingId::AudioDelay,
                    tr("Audio delay"),
                    player::delay_label(self.audio_delay()),
                    tr(
                        "Moves the sound to match the picture. Bluetooth speakers play late, so choose Sound … earlier when lips move before you hear them. Kept for each speaker or output separately. Also under the control bar's Sound button, in 25 ms steps.",
                    ),
                ),
                (
                    SettingId::Sounds,
                    tr("Interface sounds"),
                    on(c.sounds),
                    tr("Soft clicks when you move, select and go back."),
                ),
                (SettingId::Volume, tr("Sound volume"), tr(vol).into(), tr("How loud the interface sounds are.")),
            ],
            CAT_DISPLAY => vec![
                (
                    SettingId::Size,
                    tr("Menu size"),
                    tr(SIZES
                        .iter()
                        .min_by(|a, b| (a.1 - c.ui_scale).abs().total_cmp(&(b.1 - c.ui_scale).abs()))
                        .unwrap()
                        .0)
                    .into(),
                    tr(
                        "How big the menus' text and posters are. Choose Large or Extra large for a small TV or a far-away couch. Subtitle size is in Language.",
                    ),
                ),
                (
                    SettingId::Screensaver,
                    tr("Screensaver"),
                    tr(SAVER_MINS.iter().find(|m| m.1 == c.screensaver_min).map_or(n_!("Off"), |m| m.0)).into(),
                    tr("Starts when the remote hasn't been touched for a while."),
                ),
                (
                    SettingId::SaverStyle,
                    tr("Screensaver style"),
                    tr(SAVER_STYLES.iter().find(|m| m.0 == c.screensaver_style).map_or(n_!("Backdrops"), |m| m.1))
                        .into(),
                    tr(
                        "Backdrops: a slideshow of your titles. Night clock: a dim clock on black that drifts slowly, easy on the eyes and on the screen.",
                    ),
                ),
                (
                    SettingId::SaverPreview,
                    tr("Preview screensaver"),
                    String::new(),
                    tr("Press OK to see the screensaver now; any button brings you back here."),
                ),
            ],
            CAT_LANG => {
                let first = |v: &[String], none: &str| v.first().map_or_else(|| none.to_string(), |t| lang_label(t));
                let then = |v: &[String]| v.get(1).map_or_else(|| tr("Nothing else").to_string(), |t| lang_label(t));
                let auto = i18n::LANGUAGES
                    .iter()
                    .find(|l| l.0 == i18n::resolve("", &system_lang()))
                    .map_or("English", |l| l.2);
                let ui = match i18n::LANGUAGES.iter().find(|l| l.0 == c.ui_language) {
                    Some(l) => l.2.to_string(),
                    None => trf("Automatic ({language})", &[("language", auto)]),
                };
                let mut rows = vec![(
                    SettingId::UiLang,
                    tr("Interface language"),
                    ui,
                    tr(
                        "The language of menus, settings and the player's buttons. Titles and descriptions come from your Jellyfin server.",
                    ),
                )];
                rows.push((
                    SettingId::SubLang(0),
                    tr("First choice"),
                    first(&c.subtitle_prefs, tr("As in your Jellyfin profile")),
                    tr(
                        "The subtitle a video starts with. 简体中文 and 繁體中文 pick that script when the track says which; 中文 (any) takes either. Name has “…” picks a subtitle by a word in its name. A show keeps the one you switch to while watching.",
                    ),
                ));
                if !c.subtitle_prefs.is_empty() {
                    rows.push((
                        SettingId::SubLang(1),
                        tr("If not available"),
                        then(&c.subtitle_prefs),
                        tr("When a video has no subtitle in the first choice."),
                    ));
                }
                if c.second_sub_on() {
                    rows.push((
                        SettingId::TopLang,
                        tr("Top subtitle"),
                        first(&c.secondary_subtitle_prefs, tr("Choose while watching")),
                        tr("With the second subtitle on: the line on top in a show's first episode."),
                    ));
                }
                rows.push((
                    SettingId::SubSize,
                    tr("Subtitle size"),
                    tr(SUB_SIZES[near_i(c.sub_scale, &SUB_SIZES.map(|v| v.1))].0).into(),
                    tr("How big subtitles are in every video. Also on the control bar while watching."),
                ));
                rows.push((
                    SettingId::AudioLang(0),
                    tr("First choice"),
                    first(&c.audio_prefs, tr("As in your Jellyfin profile")),
                    tr("The language a video starts in, when it has more than one."),
                ));
                if !c.audio_prefs.is_empty() {
                    rows.push((
                        SettingId::AudioLang(1),
                        tr("If not available"),
                        then(&c.audio_prefs),
                        tr("When a video has no audio in the first choice."),
                    ));
                }
                rows
            }
            CAT_ACCOUNT => {
                let mut rows = vec![
                    (
                        SettingId::Info,
                        tr("Server"),
                        c.server.clone(),
                        tr("The Jellyfin server Couchfin is connected to."),
                    ),
                    (
                        SettingId::Profiles,
                        tr("Profiles"),
                        on(c.profiles),
                        tr(
                            "A profile button on Home to switch between people who have signed in here, without signing in again.",
                        ),
                    ),
                ];
                if c.profiles {
                    let locked = c.accounts.iter().any(|a| a.user_id == c.user_id && !a.pin.is_empty());
                    rows.push((
                        SettingId::SwitchUser,
                        tr("User"),
                        c.user_name.clone(),
                        tr("Switch to someone else who has signed in here, or add a user with Quick Connect."),
                    ));
                    rows.push((
                        SettingId::Pin,
                        tr("Profile PIN"),
                        if locked { tr("On") } else { tr("Off") }.into(),
                        tr("Asks for a 4-digit PIN before anyone switches to this profile. Kept on this TV only."),
                    ));
                }
                rows.push((
                    SettingId::SignOut,
                    tr("Sign out"),
                    c.user_name.clone(),
                    tr("Signs this user out of this TV. Signing in again needs the Jellyfin app or website on a phone, for the Quick Connect code. Asks before it does."),
                ));
                rows
            }
            _ => vec![
                (
                    SettingId::Power,
                    tr("Restart or turn off"),
                    String::new(),
                    tr(
                        "Restart this TV box, or turn it off. If the remote does nothing at all, unplug the power and plug it back in.",
                    ),
                ),
                (SettingId::Update, tr("Version"), String::new(), ""),
                (
                    SettingId::Info,
                    tr("Project"),
                    "github.com/chengkangzai/couchfin".into(),
                    tr("Free and open source (MIT or Apache-2.0). Bug reports and ideas welcome."),
                ),
            ],
        }
    }

    fn render_settings(&mut self) {
        let Page::Settings { cat, focus, pane } = self.page else { return };
        if cat == CAT_BT && self.bt_fetched.is_none_or(|t| t.elapsed() > Duration::from_secs(3)) {
            self.bt_refresh();
        }
        if cat == CAT_SOUND || cat == CAT_BT {
            self.outputs = output::read(&self.audio_dir);
        }
        self.ui.set_settings_cats(ModelRc::from(Rc::new(VecModel::from(
            Self::CATS.iter().map(|c| SharedString::from(tr(c))).collect::<Vec<_>>(),
        ))));
        self.ui.set_settings_cat_icons(ModelRc::from(Rc::new(VecModel::from(
            Self::CAT_ICONS.iter().map(|i| SharedString::from(*i)).collect::<Vec<_>>(),
        ))));
        let rows = self.settings_rows(cat);
        let desc = match pane {
            0 => tr("Choose a category with ▲ ▼, then press ▶ or OK.").to_string(),
            2 => tr("▲ ▼ choose, OK to pick, Back to cancel.").to_string(),
            _ => {
                let (id, d) = rows.get(focus).map_or((None, ""), |r| (Some(r.0), r.3.as_str()));
                let how = match id {
                    Some(SettingId::Sounds) => tr("OK switches it on or off."),
                    Some(
                        SettingId::Key(_)
                        | SettingId::Size
                        | SettingId::SubSize
                        | SettingId::Volume
                        | SettingId::SoundMode
                        | SettingId::Boost
                        | SettingId::AudioDelay
                        | SettingId::SubLang(_)
                        | SettingId::TopLang
                        | SettingId::UiLang
                        | SettingId::AudioLang(_)
                        | SettingId::Output,
                    ) => tr("Press OK to change."),
                    Some(SettingId::BtPower) => tr("OK switches it on or off."),
                    _ => "",
                };
                if how.is_empty() { d.to_string() } else { format!("{d}  {how}") }
            }
        };
        self.ui.set_settings_desc(desc.into());
        self.ui.set_settings(ModelRc::from(Rc::new(VecModel::from(
            rows.iter()
                .scan(0, |shift, (id, l, v, _)| {
                    let heading = self.setting_heading(*id);
                    *shift += i32::from(!heading.is_empty());
                    Some((*shift, heading, id, l, v))
                })
                .map(|(shift, heading, id, l, v)| SettingRow {
                    heading: heading.into(),
                    icon: self.setting_icon(*id).into(),
                    tone: match id {
                        SettingId::BtDevice(i) if self.bt.devices.get(usize::from(*i)).is_some_and(|d| d.connected) => {
                            "good"
                        }
                        SettingId::Update if self.update_new.is_some() => "good",
                        _ => "",
                    }
                    .into(),
                    shift,
                    gap: 0,
                    label: l.as_str().into(),
                    value: v.clone().into(),
                    kind: match id {
                        SettingId::Sounds
                        | SettingId::Profiles
                        | SettingId::UpNext
                        | SettingId::MatchRate
                        | SettingId::Autoplay
                        | SettingId::SecondSub
                        | SettingId::BtPower => "toggle",
                        SettingId::RemoteReset => "danger",
                        SettingId::SignOut
                        | SettingId::RemoteSetup
                        | SettingId::SaverPreview
                        | SettingId::BtSearch
                        | SettingId::Power
                        | SettingId::Update => "action",
                        SettingId::Info => "info",
                        _ => "choice",
                    }
                    .into(),
                })
                .scan((0, ""), |(gap, prev), mut row| {
                    // a group of buttons after settings starts a little lower, apart from them
                    let button = matches!(row.kind.as_str(), "action" | "danger");
                    if button && !prev.is_empty() && !matches!(*prev, "action" | "danger") && row.heading.is_empty() {
                        *gap += 1;
                    }
                    *prev = if button { "action" } else { "setting" };
                    row.gap = *gap;
                    Some(row)
                })
                .collect::<Vec<_>>(),
        ))));
        if pane == 2
            && let Some((id, label, _, _)) = rows.get(focus)
            && let Some((opts, cur)) = self.setting_options(*id)
        {
            self.ui.set_settings_picker_title(label.as_str().into());
            self.ui.set_settings_pick(self.settings_pick as i32);
            self.ui.set_settings_pick_cur(cur as i32);
            self.ui.set_settings_picker(ModelRc::from(Rc::new(VecModel::from(
                opts.into_iter().map(SharedString::from).collect::<Vec<_>>(),
            ))));
        }
        self.ui.set_settings_cat(cat as i32);
        self.ui.set_settings_pane(pane as i32);
        self.ui.set_settings_focus(focus as i32);
        self.ui.set_page("settings".into());
    }

    /// A section title drawn above a row, pushing it down.
    fn setting_heading(&self, id: SettingId) -> &'static str {
        match id {
            // a heading of its own above a row that undoes things
            SettingId::Key(0) => tr("During a video"),
            // Language: the subtitle and the audio choices, each under its own heading
            SettingId::SubLang(0) => tr("Subtitles"),
            SettingId::AudioLang(0) => tr("Audio"),
            SettingId::RemoteReset => tr("Reset"),
            SettingId::BtSearch => tr("Add a device"),
            SettingId::BtDevice(0) if self.bt.devices.first().is_some_and(|d| d.paired || d.connected) => {
                tr("My devices")
            }
            _ => "",
        }
    }

    /// The icon drawn before a row's name (SVG path commands on a 24 × 24 grid), "" for none.
    fn setting_icon(&self, id: SettingId) -> &'static str {
        use bluetooth::Kind;
        match id {
            SettingId::BtPower => icons::BLUETOOTH,
            SettingId::BtSearch => icons::SEARCH,
            SettingId::Key(0) => icons::KEY_UP,
            SettingId::Key(1) => icons::KEY_DOWN,
            SettingId::Key(2) => icons::KEY_LEFT,
            SettingId::Key(3) => icons::KEY_RIGHT,
            SettingId::Key(_) => icons::KEY_OK,
            // buttons
            SettingId::RemoteSetup => icons::REMOTE,
            SettingId::SaverPreview => icons::PLAY,
            SettingId::Power => icons::POWER,
            SettingId::Update => icons::UPDATE,
            SettingId::SignOut => icons::SIGN_OUT,
            SettingId::RemoteReset => icons::DELETE,
            SettingId::BtDevice(i) => kind_icon(self.bt.devices.get(usize::from(i)).map_or(Kind::Speaker, |d| d.kind)),
            // settings
            SettingId::Conversion => icons::CONVERT,
            SettingId::SecondSub | SettingId::SubLang(_) | SettingId::TopLang => icons::SUBTITLES,
            SettingId::UpNext => icons::UP_NEXT,
            SettingId::Autoplay => icons::AUTOPLAY,
            SettingId::MatchRate => icons::RATE,
            SettingId::Screensaver => icons::CLOCK,
            SettingId::SaverStyle => icons::PICTURE,
            SettingId::Profiles | SettingId::SwitchUser => icons::PEOPLE,
            SettingId::Pin => icons::LOCK,
            SettingId::Size => icons::SIZE,
            SettingId::SubSize => icons::SUBTITLES,
            SettingId::Sounds => icons::NOTE,
            SettingId::Volume => icons::VOLUME_LOW,
            SettingId::SoundMode => icons::EQUALIZER,
            SettingId::Boost => icons::SOUND,
            SettingId::AudioDelay => icons::TIMER,
            SettingId::Output => icons::SPEAKER,
            SettingId::BtSleep => icons::POWER,
            SettingId::UiLang => icons::LANGUAGE,
            SettingId::AudioLang(_) => icons::VOICE,
            // a fact: the server (Account), the project (About), Bluetooth's state
            SettingId::Info => match self.page {
                Page::Settings { cat: CAT_ACCOUNT, .. } => icons::SERVER,
                Page::Settings { cat: CAT_BT, .. } => icons::BLUETOOTH,
                _ => icons::CODE,
            },
        }
    }

    /// The choices of a list setting, and which one is current. None for switches and buttons.
    fn setting_options(&self, id: SettingId) -> Option<(Vec<String>, usize)> {
        let c = &self.api.cfg;
        let near = |v: f32, list: &[f32]| {
            list.iter().enumerate().min_by(|a, b| (a.1 - v).abs().total_cmp(&(b.1 - v).abs())).map_or(0, |x| x.0)
        };
        Some(match id {
            SettingId::Key(n) => {
                let k = &c.player_keys;
                let cur = [&k.up, &k.down, &k.left, &k.right, &k.ok][n as usize];
                (
                    player::ACTIONS.iter().map(|a| tr(a.1).to_string()).collect(),
                    player::ACTIONS.iter().position(|a| a.0 == cur.as_str()).unwrap_or(0),
                )
            }
            SettingId::Volume => {
                (VOLUMES.iter().map(|v| tr(v.0).to_string()).collect(), near(c.sound_volume, &VOLUMES.map(|v| v.1)))
            }
            SettingId::SubSize => {
                (SUB_SIZES.iter().map(|v| tr(v.0).to_string()).collect(), near(c.sub_scale, &SUB_SIZES.map(|v| v.1)))
            }
            SettingId::SignOut => {
                (vec![tr("Stay signed in").into(), trf("Sign out {user}", &[("user", &c.user_name)])], 0)
            }
            SettingId::Size => {
                (SIZES.iter().map(|v| tr(v.0).to_string()).collect(), near(c.ui_scale, &SIZES.map(|v| v.1)))
            }
            SettingId::SwitchUser => {
                let mut names: Vec<String> = c.accounts.iter().map(|a| a.user_name.clone()).collect();
                names.push(tr("Add a user…").into());
                (names, c.accounts.iter().position(|a| a.user_id == c.user_id).unwrap_or(0))
            }
            SettingId::Pin => (
                vec![tr("Off").into(), tr("Set a new PIN…").into()],
                usize::from(c.accounts.iter().any(|a| a.user_id == c.user_id && !a.pin.is_empty())),
            ),
            SettingId::SaverStyle => (
                SAVER_STYLES.iter().map(|m| tr(m.1).to_string()).collect(),
                SAVER_STYLES.iter().position(|m| m.0 == c.screensaver_style).unwrap_or(0),
            ),
            SettingId::Screensaver => (
                SAVER_MINS.iter().map(|m| tr(m.0).to_string()).collect(),
                SAVER_MINS.iter().position(|m| m.1 == c.screensaver_min).unwrap_or(0),
            ),
            SettingId::BtDevice(i) => {
                let d = self.bt.devices.get(usize::from(i))?;
                let acts = bluetooth::actions(d, self.bt_can_play_here(d));
                (acts.into_iter().map(|a| bluetooth::action_label(a, d).to_string()).collect(), 0)
            }
            SettingId::RemoteReset => {
                let n = self.remote_map.len();
                (
                    vec![
                        tr("Keep them").into(),
                        if n == 1 {
                            tr("Forget 1 learned button").into()
                        } else {
                            trf("Forget {count} learned buttons", &[("count", &n.to_string())])
                        },
                    ],
                    0,
                )
            }
            SettingId::Boost => {
                let steps: Vec<i32> = (0..=player::BOOST_MAX).step_by(2).collect();
                (
                    steps.iter().map(|d| player::boost_label(*d)).collect(),
                    steps.iter().enumerate().min_by_key(|(_, d)| (*d - c.sound_boost).abs()).map_or(0, |x| x.0),
                )
            }
            SettingId::UiLang => {
                let opts = std::iter::once(tr("Automatic").to_string())
                    .chain(i18n::LANGUAGES.iter().map(|l| l.2.to_string()))
                    .collect();
                let cur = i18n::LANGUAGES.iter().position(|l| l.0 == c.ui_language).map_or(0, |i| i + 1);
                (opts, cur)
            }
            SettingId::SubLang(_) | SettingId::AudioLang(_) | SettingId::TopLang => {
                let (list, n, none) = match id {
                    SettingId::SubLang(n) => (&c.subtitle_prefs, usize::from(n), tr("As in your Jellyfin profile")),
                    SettingId::AudioLang(n) => (&c.audio_prefs, usize::from(n), tr("As in your Jellyfin profile")),
                    _ => (&c.secondary_subtitle_prefs, 0, tr("Choose while watching")),
                };
                let none = if n > 0 { tr("Nothing else") } else { none };
                let mut opts: Vec<String> =
                    std::iter::once(none.to_string()).chain(LANGS.iter().map(|l| tr(l.1).to_string())).collect();
                let cur = match list.get(n) {
                    None => 0,
                    Some(t) => match LANGS.iter().position(|l| l.0.eq_ignore_ascii_case(t)) {
                        Some(i) => i + 1,
                        None => {
                            // written by hand in config.json: offered as it is, named as a tag
                            opts.push(lang_label(t));
                            opts.len() - 1
                        }
                    },
                };
                (opts, cur)
            }
            SettingId::AudioDelay => {
                let cur = self.audio_delay();
                (
                    DELAY_STEPS.iter().map(|d| player::delay_label(*d)).collect(),
                    DELAY_STEPS.iter().enumerate().min_by_key(|(_, d)| (*d - cur).abs()).map_or(0, |x| x.0),
                )
            }
            SettingId::SoundMode => (
                player::SOUND_MODES.iter().map(|m| tr(m.1).to_string()).collect(),
                player::SOUND_MODES.iter().position(|m| m.0 == c.sound_mode).unwrap_or(0),
            ),
            SettingId::BtSleep => {
                let mins = output::bt_sleep(&self.audio_dir);
                (
                    BT_SLEEP.iter().map(|m| tr(m.0).to_string()).collect(),
                    BT_SLEEP.iter().position(|m| m.1 == mins).unwrap_or(0),
                )
            }
            SettingId::Output => {
                let o = self.outputs.as_ref()?.options();
                let cur = self.outputs.as_ref().map_or(0, |x| o.iter().position(|p| p.0 == x.choice).unwrap_or(0));
                (o.into_iter().map(|p| p.1).collect(), cur)
            }
            SettingId::Conversion => (
                CONVERSIONS.iter().map(|m| tr(m.1).to_string()).collect(),
                CONVERSIONS.iter().position(|m| m.0 == c.server_conversion).unwrap_or(0),
            ),
            _ => return None,
        })
    }

    /// Asks the tv-audio-follow helper to send sound to `id` (or "auto").
    /// Every 2 s: when the sound output changes (chosen in Settings, or a Bluetooth speaker
    /// connecting or going), the interface sounds move there now, not at the next start.
    fn watch_output(&mut self) {
        let now = output::current(&self.audio_dir);
        if now == self.out_current {
            return;
        }
        let first = self.out_current.is_empty();
        let before = std::mem::replace(&mut self.out_current, now);
        if !first {
            if !output::moves_itself(&self.audio_dir) {
                self.sounds.reopen();
            }
            // the helper turned an idle speaker off: say so, or it looks like it dropped out
            if before.starts_with("bt:") && output::slept(&self.audio_dir) == before {
                let name =
                    self.outputs.as_ref().and_then(|o| o.label(&before)).unwrap_or(tr("The speaker")).to_string();
                self.status_for(
                    trf(
                        "{speaker} was disconnected to save its battery: nothing played for a while.",
                        &[("speaker", &name)],
                    ),
                    10,
                );
                self.outputs = output::read(&self.audio_dir);
                if matches!(self.page, Page::Settings { cat: CAT_SOUND | CAT_BT, .. }) {
                    self.render_settings();
                }
                return;
            }
            // a device just plugged in or connected took over (Automatic): say where sound went
            if let Some(o) = output::read(&self.audio_dir)
                && o.choice == output::AUTO
                && let Some(label) = o.label(&o.current)
            {
                let msg = trf("Sound now plays through {output}.", &[("output", label)]);
                match &self.player_ctl {
                    Some(tx) if self.playing => {
                        let _ = tx.send(cast::Cmd::Osd(msg));
                    }
                    _ => self.status(msg),
                }
                self.outputs = Some(o);
            }
            if matches!(self.page, Page::Settings { cat: CAT_SOUND | CAT_BT, .. }) {
                self.render_settings();
            }
        }
    }

    fn use_output(&mut self, id: &str, label: &str) {
        match output::choose(&self.audio_dir, id) {
            Ok(()) => {
                if let Some(o) = &mut self.outputs {
                    o.choice = id.to_string();
                }
                let label = label.split(':').next().unwrap_or(label);
                self.status(trf("Sound output: {output}.", &[("output", label)]));
            }
            Err(e) => self.status(trf("Couldn't change the sound output: {error}", &[("error", &e.to_string())])),
        }
    }

    // ---------------------------------------------------------------- bluetooth
    /// Asks BlueZ again and redraws Settings → Bluetooth when that's on screen.
    fn bt_refresh(&mut self) {
        self.bt_fetched = Some(Instant::now());
        spawn(bluetooth::state(), |app, r| {
            match r {
                Ok(st) => {
                    app.bt = st;
                    app.bt_error = None;
                    app.show_batteries();
                }
                Err(e) => {
                    app.bt = Default::default();
                    app.bt_error = Some(bluetooth::explain(&e));
                }
            }
            app.bt_fetched = Some(Instant::now());
            app.bt_redraw();
        });
    }

    /// Every minute: the charge of connected speakers and controllers, next to the clock, and a
    /// word when one runs low (once at 35%, once at 20%), over a film too.
    fn battery_check(&mut self) {
        spawn(bluetooth::state(), |app, r| {
            // no Bluetooth here, or it is off: nothing to say
            if let Ok(st) = r {
                app.battery_update(st);
            }
        });
    }

    fn battery_update(&mut self, st: bluetooth::State) {
        let fresh = self.bt.devices != st.devices;
        self.bt = st;
        self.show_batteries();
        for (name, p, level) in self.battery_watch.check(&self.bt.devices) {
            let msg = bluetooth::battery_message(&name, p, level);
            match &self.player_ctl {
                Some(tx) if self.playing => {
                    let _ = tx.send(cast::Cmd::Osd(msg));
                }
                _ => self.status_for(msg, 10),
            }
        }
        if fresh {
            self.bt_redraw();
        }
    }

    fn show_batteries(&self) {
        let chips: Vec<BatteryChip> = self
            .bt
            .devices
            .iter()
            .filter(|d| d.connected)
            .filter_map(|d| {
                let b = d.battery?;
                Some(BatteryChip {
                    icon: kind_icon(d.kind).into(),
                    text: format!("{b}%").into(),
                    low: b <= bluetooth::BATTERY_WARN[1],
                })
            })
            .collect();
        self.ui.set_batteries(ModelRc::new(VecModel::from(chips)));
    }

    /// Whether sound goes to this connected speaker now (as the output helper reports it).
    fn bt_plays_here(&self, d: &bluetooth::Device) -> bool {
        d.connected && self.outputs.as_ref().is_some_and(|o| o.current == format!("bt:{}", d.address))
    }

    /// Connected, ready to play, but sound goes elsewhere: "Play the sound here" is offered.
    fn bt_can_play_here(&self, d: &bluetooth::Device) -> bool {
        let id = format!("bt:{}", d.address);
        d.connected && self.outputs.as_ref().is_some_and(|o| o.label(&id).is_some() && o.current != id)
    }

    fn bt_redraw(&mut self) {
        if let Page::Settings { cat: CAT_BT, focus, pane } = self.page {
            let n = self.settings_rows(CAT_BT).len();
            // a picker for a speaker that has gone away closes
            let pane = if pane == 2 && focus >= n { 1 } else { pane };
            self.page = Page::Settings { cat: CAT_BT, focus: focus.min(n.saturating_sub(1)), pane };
            self.render_settings();
        }
    }

    fn bt_power(&mut self, on: bool) {
        let Some(adapter) = self.bt.adapter.clone() else { return };
        self.status(if on { tr("Turning Bluetooth on…") } else { tr("Turning Bluetooth off…") });
        spawn(async move { bluetooth::set_powered(&adapter, on).await }, move |app, r| {
            match r {
                Ok(()) => app.status(if on { tr("Bluetooth is on") } else { tr("Bluetooth is off") }),
                Err(e) => app.status(bluetooth::explain(&e)),
            }
            if !on {
                app.bt_search_until = None;
            }
            app.bt_refresh();
        });
    }

    /// Searches for 20 s, listing speakers as they turn up.
    fn bt_search(&mut self) {
        let Some(adapter) = self.bt.adapter.clone() else { return };
        self.bt_search_until = Some(Instant::now() + Duration::from_secs(20));
        self.status(tr("Looking for devices in pairing mode…"));
        self.render_settings();
        spawn(async move { bluetooth::search(&adapter).await }, |app, r| match r {
            Ok(()) => app.bt_poll(),
            Err(e) => {
                app.bt_search_until = None;
                app.status(bluetooth::explain(&e));
                app.bt_refresh();
            }
        });
    }

    fn bt_poll(&mut self) {
        spawn(
            async {
                tokio::time::sleep(Duration::from_secs(2)).await;
                bluetooth::state().await
            },
            |app, r| {
                if let Ok(st) = r {
                    app.bt = st;
                }
                let over = app.bt_search_until.is_none_or(|t| Instant::now() >= t);
                if over {
                    app.bt_search_until = None;
                    if let Some(adapter) = app.bt.adapter.clone() {
                        spawn(async move { bluetooth::stop_search(&adapter).await }, |app, _| app.bt_refresh());
                    }
                    let n = app.bt.devices.iter().filter(|d| !d.paired).count();
                    app.status(match n {
                        0 => tr("Nothing found. Is it in pairing mode?").to_string(),
                        1 => tr("Found 1 device").to_string(),
                        n => trf("Found {count} devices", &[("count", &n.to_string())]),
                    });
                } else {
                    app.bt_poll();
                }
                app.bt_redraw();
            },
        );
    }

    fn bt_run(&mut self, a: bluetooth::Action, d: bluetooth::Device) {
        use bluetooth::Action;
        if a == Action::PlayHere {
            self.use_output(&format!("bt:{}", d.address), &d.name);
            return;
        }
        self.bt_busy = Some(d.path.clone());
        self.render_settings();
        let name = d.name.clone();
        self.status(match a {
            Action::Connect if !d.paired => trf("Pairing with {device}…", &[("device", &name)]),
            Action::Connect => trf("Connecting to {device}…", &[("device", &name)]),
            Action::Disconnect => trf("Disconnecting {device}…", &[("device", &name)]),
            Action::Forget => trf("Forgetting {device}…", &[("device", &name)]),
            Action::PlayHere => String::new(),
        });
        spawn(
            async move {
                match a {
                    Action::Connect => bluetooth::connect(&d).await,
                    Action::Disconnect => bluetooth::disconnect(&d).await,
                    Action::Forget => bluetooth::forget(&d).await,
                    Action::PlayHere => Ok(()),
                }
            },
            move |app, r| {
                app.bt_busy = None;
                match r {
                    Ok(()) => app.status(match a {
                        Action::Connect => trf("Connected to {device}", &[("device", &name)]),
                        Action::Disconnect => trf("{device} disconnected", &[("device", &name)]),
                        Action::Forget => trf("{device} forgotten", &[("device", &name)]),
                        Action::PlayHere => String::new(),
                    }),
                    Err(e) => app.status(bluetooth::explain(&e)),
                }
                app.bt_refresh();
            },
        );
    }

    /// Settings → Account → User: picks a saved account, or (past the end of the list) starts
    /// Quick Connect for a new one; Back on that screen returns to the current user.
    fn switch_user(&mut self, i: usize) {
        let cfg = &self.api.cfg;
        if let Some(a) = cfg.accounts.get(i).cloned() {
            if a.user_id == cfg.user_id {
                self.render_settings();
                return;
            }
            self.api.cfg.use_account(&a);
            self.save_cfg();
            self.refresh_profile_chip();
            self.status(trf("Switched to {user}", &[("user", &a.user_name)]));
            self.go_home();
        } else {
            self.login_return = cfg.accounts.iter().find(|a| a.user_id == cfg.user_id).cloned();
            self.stack.clear();
            self.page = Page::Home;
            quick_connect(self);
            if self.login_return.is_some() {
                self.status(tr("Press Back to cancel"));
            }
        }
    }

    /// A mouse click: put the focus where the click was, then do what OK does there.
    fn click(&mut self, what: &str, a: usize, b: usize) {
        // a click while something else has the screen goes to that first, like a key would
        if self.playing || self.wizard.is_some() || self.saver.is_some() {
            self.key("ok");
            return;
        }
        match (what, &mut self.page) {
            ("login", _) => self.login_focus = a,
            ("signinfield", _) | ("signinkey", _) | ("signinbtn", _) => {
                let Some(s) = &mut self.signin else { return };
                match what {
                    "signinfield" => {
                        s.focus = a;
                        s.kb = None;
                        self.render_signin();
                        return;
                    }
                    "signinkey" => s.kb = Some(a),
                    _ => {
                        s.kb = None;
                        s.focus = signin::BUTTON;
                    }
                }
            }
            ("profile", _) => self.picker = Some(a),
            ("chooser", _) => {
                let Some(c) = &mut self.chooser else { return };
                c.focus = a;
            }
            ("header", _) => {
                self.header_focus = Some(a);
                self.ui.set_header_focus(a as i32);
            }
            ("shelf", Page::Home) => {
                self.header_focus = None;
                self.ui.set_header_focus(-1);
                self.focus_row = a;
                if let Some(c) = self.shelf_cols.get_mut(a) {
                    *c = b;
                }
            }
            ("setcat", Page::Settings { .. }) => {
                self.page = Page::Settings { cat: a, focus: 0, pane: 0 };
                self.render_settings();
                return;
            }
            ("setrow", Page::Settings { cat, .. }) => self.page = Page::Settings { cat: *cat, focus: a, pane: 1 },
            ("setpick", Page::Settings { .. }) => self.settings_pick = a,
            ("searchkey", Page::Search { area, kb, .. }) => (*area, *kb) = (0, a),
            ("search", Page::Search { area, res, .. }) => (*area, *res) = (1, a),
            ("grid", Page::Grid { focus, zone, .. }) => (*focus, *zone) = (a, Zone::Items),
            ("detail", Page::Detail { zone, focus, .. }) => (*zone, *focus) = (0, a),
            ("cast", Page::Detail { zone, cast, .. }) => (*zone, *cast) = (1, a),
            ("similar", Page::Detail { zone, sim, .. }) => (*zone, *sim) = (2, a),
            ("season", Page::Series { season, pane, .. }) => (*season, *pane) = (a, 0),
            ("episode", Page::Series { ep, pane, .. }) => (*ep, *pane) = (a, 1),
            _ => return,
        }
        self.key("ok");
    }

    /// The mouse wheel (or a touchpad): every notch is a ▲ ▼ (◀ ▶ sideways).
    fn wheel(&mut self, dx: f32, dy: f32) {
        const NOTCH: f32 = 40.0;
        self.wheel.0 += dx;
        self.wheel.1 += dy;
        while self.wheel.1.abs() >= NOTCH {
            let up = self.wheel.1 > 0.0;
            self.wheel.1 -= NOTCH.copysign(self.wheel.1);
            self.key(if up { "up" } else { "down" });
        }
        while self.wheel.0.abs() >= NOTCH {
            let left = self.wheel.0 > 0.0;
            self.wheel.0 -= NOTCH.copysign(self.wheel.0);
            self.key(if left { "left" } else { "right" });
        }
    }

    /// The sign-in form: a password sign-in, or (server_only) a new server address.
    fn open_signin(&mut self, server_only: bool) {
        self.signin = Some(signin::SignIn::new(&self.api.cfg.server, server_only));
        self.render_signin();
    }

    fn signin_key(&mut self, k: &str) -> bool {
        let Some(s) = &mut self.signin else { return false };
        match s.press(k) {
            signin::Step::Typing => self.render_signin(),
            signin::Step::Cancel => {
                self.signin = None;
                self.ui.set_signin_open(false);
            }
            signin::Step::Submit => self.submit_signin(),
        }
        true
    }

    fn submit_signin(&mut self) {
        let Some(s) = &mut self.signin else { return };
        s.busy = true;
        s.error.clear();
        let (url, server_only) = (s.server_url(), s.server_only);
        let (user, pass) = (s.fields[signin::USER].trim().to_string(), s.fields[signin::PASSWORD].clone());
        let mut cfg = self.api.cfg.clone();
        let new_server = cfg.server != url;
        cfg.server = url;
        cfg.token.clear();
        // someone else is still signed in here: this sign-in is its own device (see Account)
        if !new_server && (self.login_return.is_some() || !cfg.accounts.is_empty()) {
            cfg.device_id = cfg.new_device_id();
        }
        self.render_signin();
        spawn(
            async move {
                let mut api = Jellyfin::new(cfg);
                let name = api.server_name().await.map_err(|e| {
                    trf("Can't reach a Jellyfin server there: {error}", &[("error", &format!("{e:#}"))])
                })?;
                if !server_only {
                    api.login_password(&user, &pass).await.map_err(|e| {
                        let e = format!("{e:#}");
                        if e.contains("401") { tr("Wrong user name or password").to_string() } else { e }
                    })?;
                }
                Ok::<_, String>((api.cfg, name))
            },
            move |app, r| match r {
                Err(e) => {
                    if let Some(s) = &mut app.signin {
                        s.busy = false;
                        s.error = e;
                    }
                    app.render_signin();
                }
                Ok((cfg, name)) => {
                    let c = &mut app.api.cfg;
                    if c.server != cfg.server {
                        // the accounts kept here belong to the old server
                        c.accounts.clear();
                        c.server = cfg.server;
                    }
                    app.signin = None;
                    app.ui.set_signin_open(false);
                    if server_only {
                        c.token.clear();
                        app.save_cfg();
                        app.status(trf("Connected to {server}", &[("server", &name)]));
                        quick_connect(app);
                        return;
                    }
                    let c = &mut app.api.cfg;
                    c.token = cfg.token;
                    c.user_id = cfg.user_id;
                    c.user_name = cfg.user_name;
                    c.device_id = cfg.device_id;
                    c.remember_account();
                    app.save_cfg();
                    app.login_gen += 1; // the Quick Connect code on screen is no longer wanted
                    LOGIN_GEN.store(app.login_gen, std::sync::atomic::Ordering::Relaxed);
                    app.login_return = None;
                    app.refresh_profile_chip();
                    app.go_home();
                }
            },
        );
    }

    fn render_signin(&mut self) {
        let Some(s) = &self.signin else {
            self.ui.set_signin_open(false);
            return;
        };
        let shown = |i: usize| -> SharedString {
            if i == signin::PASSWORD {
                "•".repeat(s.fields[i].chars().count()).into()
            } else {
                s.fields[i].clone().into()
            }
        };
        let fields: Vec<SharedString> = (0..3).map(shown).collect();
        self.ui.set_signin_fields(ModelRc::from(Rc::new(VecModel::from(fields))));
        let keys: Vec<SharedString> = (0..4 * signin::COLS + signin::WIDE.len())
            .map(|i| {
                match s.key_at(i).as_str() {
                    "shift" => tr("⇧ Shift").to_string(),
                    "symbols" => {
                        if s.symbols {
                            "ABC".into()
                        } else {
                            "#+=".into()
                        }
                    }
                    "space" => tr("Space").into(),
                    "del" => "⌫".into(),
                    "done" => tr("Done").into(),
                    c => c.to_string(),
                }
                .into()
            })
            .collect();
        self.ui.set_signin_keys(ModelRc::from(Rc::new(VecModel::from(keys))));
        self.ui.set_signin_server_only(s.server_only);
        self.ui.set_signin_focus(s.focus as i32);
        self.ui.set_signin_kb(s.kb.map_or(-1, |k| k as i32));
        self.ui.set_signin_upper(s.upper);
        self.ui.set_signin_error(s.error.clone().into());
        self.ui.set_signin_busy(s.busy);
        self.ui.set_signin_open(true);
    }

    /// Settings → Remote → Set up remote.
    fn open_remote_setup(&mut self) {
        if !remote::helper_up() {
            self.status(tr("Learning buttons needs the couchfin-remote helper (see the README)"));
            return;
        }
        let Some(rt) = RT.get() else { return };
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        rt.spawn(remote::session(rx, |m| {
            let _ = slint::invoke_from_event_loop(move || with_app(|a| a.remote_msg(m)));
        }));
        self.start_wizard(Some(tx));
    }

    fn start_wizard(&mut self, tx: Option<tokio::sync::mpsc::UnboundedSender<String>>) {
        self.wizard = Some(remote::Wizard::new(self.remote_map.clone()));
        self.remote_tx = tx;
        self.remote_saving = None;
        self.remote_last = std::time::Instant::now();
        self.remote_timer.start(slint::TimerMode::Repeated, Duration::from_secs(5), || {
            with_app(|a| {
                if a.wizard.is_some() && a.remote_last.elapsed() > Duration::from_secs(60) {
                    a.close_remote(Some(tr("Remote setup closed: no button for a minute").into()));
                }
            })
        });
        self.render_remote();
    }

    fn remote_msg(&mut self, m: remote::Msg) {
        match m {
            remote::Msg::Map(map) => {
                if let Some(w) = &mut self.wizard {
                    w.set_existing(map.clone());
                }
                self.remote_map = map;
            }
            remote::Msg::Key(raw) => {
                let Some(w) = &mut self.wizard else { return };
                if self.remote_saving.is_some() {
                    return;
                }
                self.remote_last = std::time::Instant::now();
                match w.press(raw) {
                    remote::Outcome::Continue => {
                        self.sounds.play(sound::Sfx::Move);
                        self.render_remote();
                    }
                    remote::Outcome::Save(map) => {
                        if let Some(tx) = &self.remote_tx {
                            let _ = tx.send(remote::set_cmd(&map));
                        }
                        self.remote_saving = Some(map);
                        self.render_remote();
                    }
                    remote::Outcome::Cancel => self.close_remote(None),
                }
            }
            remote::Msg::Ok => {
                if let Some(map) = self.remote_saving.take() {
                    let n = map.len();
                    self.remote_map = map;
                    self.close_remote(Some(if n == 0 {
                        tr("Saved: every button already works").into()
                    } else if n == 1 {
                        tr("Saved: 1 button learned").into()
                    } else {
                        trf("Saved: {count} buttons learned", &[("count", &n.to_string())])
                    }));
                }
            }
            remote::Msg::Error(e) => {
                if self.wizard.is_some() {
                    self.close_remote(Some(trf("Remote setup: {error}", &[("error", &e.to_string())])));
                }
            }
            remote::Msg::Closed => {
                if self.wizard.is_some() {
                    self.close_remote(Some(tr("Remote setup: lost the couchfin-remote helper").into()));
                }
            }
        }
    }

    fn close_remote(&mut self, note: Option<String>) {
        self.wizard = None;
        self.remote_tx = None; // ends the helper session
        self.remote_saving = None;
        self.remote_timer.stop();
        self.ui.set_remote_open(false);
        if matches!(self.page, Page::Settings { .. }) {
            self.render_settings();
        }
        if let Some(n) = note {
            self.status(n);
        }
    }

    fn render_remote(&mut self) {
        let Some(w) = &self.wizard else { return };
        let phase = match w.phase {
            remote::Phase::Intro { .. } => "intro",
            remote::Phase::Learning => "learn",
            remote::Phase::Summary { .. } => "summary",
        };
        let states: Vec<SharedString> = (0..remote::STEPS.len())
            .map(|j| {
                match phase {
                    "intro" => "wait",
                    _ if phase == "summary" || j < w.i => {
                        if w.got[j].is_some() {
                            "done"
                        } else {
                            "skip"
                        }
                    }
                    _ if j == w.i => "now",
                    _ => "wait",
                }
                .into()
            })
            .collect();
        self.ui.set_remote_states(ModelRc::from(Rc::new(VecModel::from(states))));
        self.ui.set_remote_phase(phase.into());
        self.ui.set_remote_msg(w.msg.clone().into());
        self.ui.set_remote_saving(self.remote_saving.is_some());
        self.ui.set_remote_can_skip(phase == "learn" && w.can_skip());
        match w.phase {
            remote::Phase::Intro { focus } => {
                self.ui.set_remote_title(tr("Teach Couchfin your remote").into());
                self.ui.set_remote_focus(focus as i32);
            }
            remote::Phase::Summary { focus } => {
                self.ui.set_remote_title(tr("All set?").into());
                self.ui.set_remote_focus(focus as i32);
                let rows: Vec<RemoteRow> = w
                    .summary()
                    .into_iter()
                    .map(|(st, v)| RemoteRow { glyph: st.glyph.into(), label: tr(st.label).into(), value: v.into() })
                    .collect();
                self.ui.set_remote_rows(ModelRc::from(Rc::new(VecModel::from(rows))));
            }
            remote::Phase::Learning => {
                let st = &remote::STEPS[w.i];
                self.ui.set_remote_key_glyph(st.glyph.into());
                self.ui.set_remote_key_label(tr(st.label).into());
                self.ui.set_remote_step(
                    trf(
                        "Button {number} of {total}",
                        &[("number", &(w.i + 1).to_string()), ("total", &remote::STEPS.len().to_string())],
                    )
                    .into(),
                );
                self.ui.set_remote_step_done(w.i as i32);
            }
        }
        self.ui.set_remote_open(true);
    }

    /// Settings → Account → Sign out, once confirmed.
    fn sign_out(&mut self) {
        self.stop_cast();
        let cfg = &mut self.api.cfg;
        let me = cfg.user_id.clone();
        cfg.accounts.retain(|a| a.user_id != me);
        cfg.token.clear();
        cfg.user_id.clear();
        cfg.user_name.clear();
        let _ = cfg.save();
        self.stack.clear();
        self.page = Page::Home;
        quick_connect(self);
    }

    /// Uses a server found on the network and carries on starting up with it.
    fn use_found_server(&mut self, f: &api::Found) {
        eprintln!("[discover] {} at {}", f.name, f.address);
        self.api.cfg.server = f.address.clone();
        self.save_cfg();
        // `self` is borrowed here; start() borrows the app again, so run it on the next tick.
        let weak = self.ui.as_weak();
        slint::Timer::single_shot(Duration::ZERO, move || start(weak));
    }

    /// The sign-in page with the server address being asked for, and why (`note`).
    fn ask_server_address(&mut self, note: &str) {
        self.ui.set_page("login".into());
        self.ui.set_login_code("".into());
        self.ui.set_login_note(note.into());
        self.ui.set_login_can_change_server(true);
        self.open_signin(true);
    }

    /// More than one Jellyfin server answered on the network: which one?
    fn open_server_choice(&mut self, found: Vec<api::Found>) {
        let it = Item { kind: SERVERS.into(), ..Default::default() };
        let mut options: Vec<(String, ChooserAction)> = found
            .into_iter()
            .map(|f| {
                let label = if f.name.is_empty() { f.address.clone() } else { format!("{} · {}", f.name, f.address) };
                (label, ChooserAction::Server(f))
            })
            .collect();
        options.push((tr("Type an address").to_string(), ChooserAction::TypeServer));
        self.ui.set_chooser_card(Card {
            title: tr("Which Jellyfin server?").into(),
            subtitle: tr("More than one answered on this network.").into(),
            ..Default::default()
        });
        self.ui.set_chooser_glyph("".into());
        self.ui.set_chooser_overview("".into());
        self.ui.set_chooser_options(ModelRc::from(Rc::new(VecModel::from(
            options.iter().map(|(t, _)| SharedString::from(t.as_str())).collect::<Vec<_>>(),
        ))));
        self.ui.set_chooser_focus(0);
        self.ui.set_chooser_open(true);
        self.chooser = Some(Chooser { item: it, from: From::default(), options, focus: 0, countdown: None });
    }

    /// The saved server didn't answer at start-up. The first tries only say so; after
    /// [`START_TRIES`] the sign-in page says which server, keeps trying by itself, and offers
    /// Try again and Change server.
    fn start_failed(&mut self, error: &str, ui_weak: slint::Weak<AppWindow>) {
        self.start_tries += 1;
        eprintln!("[login] server unreachable (try {}): {error}", self.start_tries);
        if self.start_tries < START_TRIES {
            self.status(trf("Server unreachable: {error} — retrying", &[("error", error)]));
            return start_later(self, ui_weak, 5);
        }
        if !self.ui.get_login_offline() {
            self.nav_gen += 1;
            self.ui.set_page("login".into());
            self.ui.set_login_offline(true);
            self.ui.set_login_code("".into());
            self.ui.set_login_can_change_server(true);
            self.login_focus = 0;
            self.ui.set_login_focus(0);
        }
        let server = self.api.cfg.server.clone();
        self.ui.set_login_note(trf("Can't reach {server}. Couchfin keeps trying.", &[("server", &server)]).into());
        start_later(self, ui_weak, 15);
    }

    /// Try again, on the can't-reach-the-server page.
    fn retry_start(&mut self) {
        self.start_gen += 1; // the waiting retry is replaced by this one
        self.status(tr("Trying again…"));
        let weak = self.ui.as_weak();
        slint::Timer::single_shot(Duration::ZERO, move || start(weak));
    }

    /// The server turned down a sign-in (HTTP 401: signed out from its dashboard, or the token
    /// expired). That account is forgotten here; if it is the one in use, the sign-in page
    /// opens with a word on why. Each token is handled once, so this never loops.
    fn server_signed_out(&mut self) {
        if self.playing {
            return; // after the video
        }
        let Some(tok) = api::take_rejected() else { return };
        let cfg = &mut self.api.cfg;
        let n = cfg.accounts.len();
        cfg.accounts.retain(|a| a.token != tok);
        let current = !cfg.token.is_empty() && cfg.token == tok;
        if !current {
            if cfg.accounts.len() != n {
                self.save_cfg();
            }
            return;
        }
        eprintln!("[login] the server no longer accepts this sign-in");
        self.stop_cast();
        let cfg = &mut self.api.cfg;
        cfg.token.clear();
        cfg.user_id.clear();
        cfg.user_name.clear();
        self.save_cfg();
        self.login_return = None;
        if self.chooser.is_some() {
            self.close_chooser();
        }
        self.pin = None;
        self.picker = None;
        self.stack.clear();
        self.page = Page::Home;
        if self.ui.get_page() != "login" {
            quick_connect(self);
        }
        self.ui.set_login_note(tr("The server signed this TV out. Sign in again.").into());
    }

    /// Settings → Remote → Forget learned buttons.
    fn reset_remote(&mut self) {
        if !remote::helper_up() {
            self.status(tr("The couchfin-remote helper isn't running"));
            return;
        }
        spawn(remote::send_once(remote::set_cmd(&[])), |a, r| match r {
            Ok(()) => {
                a.remote_map.clear();
                a.render_settings();
                a.status(tr("Every remote is back the way it came"));
            }
            Err(e) => a.status(trf("Couldn't reset the remote: {error}", &[("error", &e.to_string())])),
        });
    }

    /// The profile button on Home: name, initial and colour of who is signed in.
    fn refresh_profile_chip(&mut self) {
        let c = &self.api.cfg;
        self.ui.set_user(c.user_name.clone().into());
        self.ui.set_user_initial(profile_initial(&c.user_name).into());
        self.ui.set_user_tint(profile_tint(&c.user_name));
        self.ui.set_profiles_on(c.profiles);
    }

    /// "Who's watching?": everyone signed in here, then Add profile.
    fn open_profiles(&mut self) {
        let c = &self.api.cfg;
        let mut list: Vec<Profile> = c
            .accounts
            .iter()
            .map(|a| Profile {
                name: a.user_name.clone().into(),
                initial: profile_initial(&a.user_name).into(),
                tint: profile_tint(&a.user_name),
                locked: !a.pin.is_empty(),
                current: a.user_id == c.user_id,
                add: false,
            })
            .collect();
        list.push(Profile { name: tr("Add profile").into(), add: true, ..Default::default() });
        let focus = c.accounts.iter().position(|a| a.user_id == c.user_id).unwrap_or(0);
        self.picker = Some(focus);
        self.ui.set_profiles(ModelRc::from(Rc::new(VecModel::from(list))));
        self.ui.set_profiles_focus(focus as i32);
        self.ui.set_profiles_open(true);
    }

    fn close_profiles(&mut self) {
        self.picker = None;
        self.ui.set_profiles_open(false);
    }

    fn profiles_key(&mut self, k: &str) -> bool {
        let Some(f) = self.picker else { return false };
        let n = self.api.cfg.accounts.len() + 1;
        match k {
            "left" => self.picker = Some(f.saturating_sub(1)),
            "right" => self.picker = Some((f + 1).min(n - 1)),
            "back" | "home" => self.close_profiles(),
            "ok" => {
                self.close_profiles();
                self.pick_profile(f);
                return true;
            }
            _ => return true,
        }
        if let Some(f) = self.picker {
            self.ui.set_profiles_focus(f as i32);
        }
        true
    }

    /// Switches to saved account `i` (past the end: add one), asking for its PIN if it has one.
    fn pick_profile(&mut self, i: usize) {
        let c = &self.api.cfg;
        match c.accounts.get(i) {
            Some(a) if !a.pin.is_empty() && a.user_id != c.user_id => {
                let title = trf("Enter {user}'s PIN", &[("user", &a.user_name)]);
                self.open_pin(PinMode::Unlock(i), title);
            }
            _ => self.switch_user(i),
        }
    }

    fn open_pin(&mut self, mode: PinMode, title: String) {
        self.pin = Some(PinPad { mode, digits: String::new(), cur: 0 });
        self.ui.set_pin_title(title.into());
        self.ui.set_pin_error("".into());
        self.ui.set_pin_open(true);
        self.render_pin();
    }

    fn render_pin(&mut self) {
        if let Some(p) = &self.pin {
            self.ui.set_pin_len(p.digits.len() as i32);
            self.ui.set_pin_cur(p.cur as i32);
        }
    }

    fn close_pin(&mut self) {
        self.pin = None;
        self.ui.set_pin_open(false);
    }

    /// PIN pad: ▲ ▼ pick the digit, OK (or ▶) takes it, ◀ deletes; number keys type directly.
    /// Back with nothing typed cancels.
    fn pin_key(&mut self, k: &str) -> bool {
        let Some(p) = self.pin.as_mut() else { return false };
        let typed = match p.press(k) {
            PinStep::Cancel => {
                self.close_pin();
                return true;
            }
            PinStep::Typing => {
                self.ui.set_pin_error("".into());
                self.render_pin();
                return true;
            }
            PinStep::Done(d) => d,
        };
        let mode = p.mode.clone();
        match mode {
            PinMode::Unlock(i) => {
                let ok = self.api.cfg.accounts.get(i).is_some_and(|a| a.pin == a.pin_hash(&typed));
                if ok {
                    self.close_pin();
                    self.switch_user(i);
                    return true;
                }
                self.ui.set_pin_error(tr("Wrong PIN — try again").into());
            }
            PinMode::Set => {
                if let Some(p) = self.pin.as_mut() {
                    p.mode = PinMode::Confirm(typed);
                }
                self.ui.set_pin_title(tr("Type the same PIN again").into());
                self.ui.set_pin_error("".into());
            }
            PinMode::Confirm(first) => {
                if first != typed {
                    if let Some(p) = self.pin.as_mut() {
                        p.mode = PinMode::Set;
                    }
                    self.ui.set_pin_title(tr("Choose a 4-digit PIN").into());
                    self.ui.set_pin_error(tr("The two PINs were different — start again").into());
                } else {
                    let c = &mut self.api.cfg;
                    let me = c.user_id.clone();
                    if let Some(a) = c.accounts.iter_mut().find(|a| a.user_id == me) {
                        a.pin = a.pin_hash(&typed);
                    }
                    self.close_pin();
                    if self.save_cfg() {
                        self.status(tr("PIN set: it is asked before switching to this profile"));
                    }
                    self.render_settings();
                    return true;
                }
            }
        }
        self.render_pin();
        true
    }

    /// Runs the command configured for `event` in "hooks" (see `Config::hooks`), if any.
    fn hook(&self, event: &str) {
        let Some(cmd) = self.api.cfg.hooks.get(event).filter(|c| !c.trim().is_empty()).cloned() else { return };
        eprintln!("[hook] {event}: {cmd}");
        #[cfg(test)]
        HOOKS_RUN.with(|h| h.borrow_mut().push(cmd));
        #[cfg(not(test))]
        std::thread::spawn(move || {
            if let Err(e) = std::process::Command::new("sh").arg("-c").arg(&cmd).status() {
                eprintln!("[hook] {cmd}: {e}");
            }
        });
    }

    /// Back to a fresh home screen (after the user changed).
    fn go_home(&mut self) {
        self.stack.clear();
        self.nav_gen += 1;
        self.page = Page::Home;
        // nothing of the previous user stays on screen while the new home loads
        self.show_home(vec![]);
        self.ui.set_hero_title("".into());
        self.ui.set_hero_subtitle("".into());
        self.ui.set_hero_meta("".into());
        self.ui.set_hero_overview("".into());
        self.ui.set_hero_has_backdrop(false);
        self.hero_url.clear();
        self.focus_row = 0;
        self.header_focus = None;
        self.ui.set_header_focus(-1);
        self.ui.set_page("home".into());
        self.load_home();
    }

    /// Remote in Settings: ▲ ▼ move, ◀ ▶ move between the two panels only, OK acts on the
    /// highlighted setting (flip a switch, or open its list of choices). Left/right never change
    /// a value, so moving around can't change a setting by accident.
    fn settings_key(&mut self, k: &str) -> bool {
        let Page::Settings { cat, focus, pane } = self.page else { return false };
        const N_CATS: usize = App::CATS.len();
        if pane == 0 {
            match k {
                // the list wraps: Up from the first category goes to the last, and Down back again
                "up" => self.page = Page::Settings { cat: (cat + N_CATS - 1) % N_CATS, focus: 0, pane },
                "down" => self.page = Page::Settings { cat: (cat + 1) % N_CATS, focus: 0, pane },
                "right" | "ok" => self.page = Page::Settings { cat, focus: 0, pane: 1 },
                "left" => return true,
                _ => return false,
            }
            self.render_settings();
            return true;
        }
        let rows = self.settings_rows(cat);
        // Bluetooth rows come and go as speakers are found or forgotten
        let Some(id) = rows.get(focus).map(|r| r.0) else {
            self.page = Page::Settings { cat, focus: rows.len().saturating_sub(1), pane: 1 };
            self.render_settings();
            return true;
        };
        if pane == 2 {
            let n = self.setting_options(id).map_or(0, |o| o.0.len());
            match k {
                "up" => self.settings_pick = self.settings_pick.saturating_sub(1),
                "down" => self.settings_pick = (self.settings_pick + 1).min(n.saturating_sub(1)),
                "pageup" => self.settings_pick = self.settings_pick.saturating_sub(5),
                "pagedown" => self.settings_pick = (self.settings_pick + 5).min(n.saturating_sub(1)),
                "back" | "left" => self.page = Page::Settings { cat, focus, pane: 1 },
                "ok" if id == SettingId::SwitchUser => {
                    self.page = Page::Settings { cat, focus, pane: 1 };
                    self.render_settings();
                    self.pick_profile(self.settings_pick);
                    return true;
                }
                "ok" if id == SettingId::Pin => {
                    self.page = Page::Settings { cat, focus, pane: 1 };
                    if self.settings_pick == 0 {
                        let c = &mut self.api.cfg;
                        let me = c.user_id.clone();
                        c.accounts.iter_mut().filter(|a| a.user_id == me).for_each(|a| a.pin.clear());
                        self.after_setting_change();
                        self.status(tr("PIN removed"));
                    } else {
                        self.render_settings();
                        self.open_pin(PinMode::Set, tr("Choose a 4-digit PIN").into());
                    }
                    return true;
                }
                "ok" if matches!(id, SettingId::BtDevice(_)) => {
                    self.page = Page::Settings { cat, focus, pane: 1 };
                    if let SettingId::BtDevice(i) = id
                        && let Some(d) = self.bt.devices.get(usize::from(i)).cloned()
                        && let Some(a) =
                            bluetooth::actions(&d, self.bt_can_play_here(&d)).get(self.settings_pick).copied()
                    {
                        self.bt_run(a, d);
                    }
                    self.render_settings();
                    return true;
                }
                "ok" if id == SettingId::BtSleep => {
                    self.page = Page::Settings { cat, focus, pane: 1 };
                    let mins = BT_SLEEP.get(self.settings_pick).map_or(0, |m| m.1);
                    if let Err(e) = output::set_bt_sleep(&self.audio_dir, mins) {
                        self.status(trf("Couldn't change the setting: {error}", &[("error", &e.to_string())]));
                    }
                    self.render_settings();
                    return true;
                }
                "ok" if id == SettingId::Output => {
                    self.page = Page::Settings { cat, focus, pane: 1 };
                    let pick = self.outputs.as_ref().and_then(|o| o.options().into_iter().nth(self.settings_pick));
                    if let Some((oid, label)) = pick {
                        self.use_output(&oid, &label);
                    }
                    self.render_settings();
                    return true;
                }
                "ok" if id == SettingId::SignOut => {
                    if self.settings_pick == 1 {
                        self.sign_out();
                    } else {
                        self.page = Page::Settings { cat, focus, pane: 1 };
                        self.render_settings();
                    }
                    return true;
                }
                "ok" if id == SettingId::RemoteReset => {
                    self.page = Page::Settings { cat, focus, pane: 1 };
                    if self.settings_pick == 1 {
                        self.reset_remote();
                    }
                    self.render_settings();
                    return true;
                }
                "ok" => {
                    self.set_option(id, self.settings_pick);
                    self.page = Page::Settings { cat, focus, pane: 1 };
                    self.after_setting_change();
                    return true;
                }
                "right" => return true,
                _ => return false,
            }
            self.render_settings();
            return true;
        }
        match k {
            "up" if focus > 0 => self.page = Page::Settings { cat, focus: focus - 1, pane },
            "down" if focus + 1 < rows.len() => self.page = Page::Settings { cat, focus: focus + 1, pane },
            "up" | "down" | "right" => return true,
            "back" | "left" => self.page = Page::Settings { cat, focus, pane: 0 },
            "ok" => match id {
                SettingId::Sounds => {
                    self.api.cfg.sounds = !self.api.cfg.sounds;
                    self.after_setting_change();
                    return true;
                }
                SettingId::SecondSub => {
                    self.api.cfg.second_subtitle = Some(!self.api.cfg.second_sub_on());
                    self.after_setting_change();
                    return true;
                }
                SettingId::UpNext => {
                    self.api.cfg.up_next = !self.api.cfg.up_next;
                    self.after_setting_change();
                    return true;
                }
                SettingId::MatchRate => {
                    self.api.cfg.match_frame_rate = !self.api.cfg.match_frame_rate;
                    self.after_setting_change();
                    return true;
                }
                SettingId::Autoplay => {
                    self.api.cfg.autoplay = !self.api.cfg.autoplay;
                    self.after_setting_change();
                    return true;
                }
                SettingId::Profiles => {
                    self.api.cfg.profiles = !self.api.cfg.profiles;
                    self.after_setting_change();
                    self.refresh_profile_chip();
                    return true;
                }
                SettingId::SignOut => {
                    // a question first, with "Stay signed in" highlighted
                    self.settings_pick = 0;
                    self.page = Page::Settings { cat, focus, pane: 2 };
                }
                SettingId::Info => return true,
                SettingId::RemoteSetup => {
                    self.open_remote_setup();
                    return true;
                }
                SettingId::RemoteReset => {
                    if self.remote_map.is_empty() {
                        self.status(tr("No buttons have been learned"));
                        return true;
                    }
                    // a question first, with "Keep them" highlighted
                    self.settings_pick = 0;
                    self.page = Page::Settings { cat, focus, pane: 2 };
                }
                SettingId::BtPower => {
                    self.bt_power(!self.bt.powered);
                    return true;
                }
                SettingId::BtSearch => {
                    self.bt_search();
                    return true;
                }
                SettingId::BtDevice(_) if self.bt_busy.is_some() => {
                    self.status(tr("Wait a moment: Bluetooth is busy"));
                    return true;
                }
                SettingId::Power => {
                    self.open_power_menu();
                    return true;
                }
                SettingId::Update => {
                    self.update_ok();
                    return true;
                }
                SettingId::SaverPreview => {
                    self.saver_preview = true;
                    self.start_saver();
                    return true;
                }
                _ => {
                    self.settings_pick = self.setting_options(id).map_or(0, |o| o.1);
                    self.page = Page::Settings { cat, focus, pane: 2 };
                }
            },
            _ => return false,
        }
        self.render_settings();
        true
    }

    fn set_option(&mut self, id: SettingId, i: usize) {
        let cfg = &mut self.api.cfg;
        match id {
            SettingId::Key(n) => {
                let slot = match n {
                    0 => &mut cfg.player_keys.up,
                    1 => &mut cfg.player_keys.down,
                    2 => &mut cfg.player_keys.left,
                    3 => &mut cfg.player_keys.right,
                    _ => &mut cfg.player_keys.ok,
                };
                if let Some(a) = player::ACTIONS.get(i) {
                    *slot = a.0.to_string();
                }
            }
            SettingId::Volume => cfg.sound_volume = VOLUMES[i.min(VOLUMES.len() - 1)].1,
            SettingId::Size => cfg.ui_scale = SIZES[i.min(SIZES.len() - 1)].1,
            SettingId::SubSize => cfg.sub_scale = SUB_SIZES[i.min(SUB_SIZES.len() - 1)].1,
            SettingId::Boost => cfg.sound_boost = (i as i32 * 2).clamp(0, player::BOOST_MAX),
            SettingId::UiLang => {
                cfg.ui_language =
                    i.checked_sub(1).and_then(|k| i18n::LANGUAGES.get(k)).map_or(String::new(), |l| l.0.into())
            }
            SettingId::SubLang(_) | SettingId::AudioLang(_) | SettingId::TopLang => {
                // the token for choice i: 0 = none, then LANGS, then a hand-written one kept as is
                let (list, n) = match id {
                    SettingId::SubLang(n) => (&mut cfg.subtitle_prefs, usize::from(n)),
                    SettingId::AudioLang(n) => (&mut cfg.audio_prefs, usize::from(n)),
                    _ => {
                        // the top subtitle's list also switches the second subtitle on when
                        // nobody said otherwise: keep it as it is now
                        cfg.second_subtitle =
                            Some(cfg.second_subtitle.unwrap_or(!cfg.secondary_subtitle_prefs.is_empty()));
                        (&mut cfg.secondary_subtitle_prefs, 0)
                    }
                };
                let token = match i {
                    0 => None,
                    i if i <= LANGS.len() => Some(LANGS[i - 1].0.to_string()),
                    _ => list.get(n).cloned(),
                };
                match token {
                    None => list.truncate(n),
                    Some(t) => {
                        if n < list.len() {
                            list[n] = t.clone();
                        } else {
                            list.push(t.clone());
                        }
                        // the same language twice says nothing
                        let mut k = 0;
                        list.retain(|x| {
                            k += 1;
                            k - 1 == n || !x.eq_ignore_ascii_case(&t)
                        });
                    }
                }
            }
            SettingId::AudioDelay => {
                let key = output::delay_key(self.outputs.as_ref());
                match DELAY_STEPS.get(i).copied().unwrap_or(0) {
                    0 => cfg.audio_delays.remove(&key),
                    ms => cfg.audio_delays.insert(key, ms),
                };
            }
            SettingId::SoundMode => cfg.sound_mode = player::SOUND_MODES[i.min(player::SOUND_MODES.len() - 1)].0.into(),
            SettingId::Conversion => cfg.server_conversion = CONVERSIONS[i.min(CONVERSIONS.len() - 1)].0.into(),
            SettingId::Screensaver => cfg.screensaver_min = SAVER_MINS[i.min(SAVER_MINS.len() - 1)].1,
            SettingId::SaverStyle => cfg.screensaver_style = SAVER_STYLES[i.min(SAVER_STYLES.len() - 1)].0.into(),
            _ => {}
        }
    }

    fn after_setting_change(&mut self) {
        self.apply_language();
        self.save_cfg();
        self.arm_saver();
        self.sounds.set(self.api.cfg.sounds, self.api.cfg.sound_volume);
        self.apply_scale();
        self.render_settings();
    }

    /// Puts the interface in Settings → Language → Interface language (or the system's).
    fn apply_language(&mut self) {
        let lang = i18n::resolve(&self.api.cfg.ui_language, &system_lang());
        i18n::set_language(lang);
        i18n::select_slint(lang);
        i18n::set_font(lang);
        self.ui.set_font_family(i18n::font(lang).into());
    }

    /// Pushes Settings → Display → Size to the UI (sizes and how many columns fit).
    fn apply_scale(&mut self) {
        set_scale(self.api.cfg.ui_scale);
        self.ui.global::<Theme>().set_scale(sc());
        self.ui.set_grid_cols(grid_cols() as i32);
        self.ui.set_grid_poster_w(grid_poster_w());
        self.ui.set_home_poster_w(home_poster_w());
        self.ui.set_show_card_w(show_card_w());
        self.ui.set_search_res_cols(res_cols() as i32);
    }

    // ---------------------------------------------------------------- grid
    fn open_grid(&mut self, lib: Item) {
        let (api, nav) = (self.api.clone(), self.nav_gen);
        let (title, key) = (lib.title.clone(), lib.id.clone());
        self.status(tr("Loading…"));
        spawn(async move { api.library(&lib).await }, move |app, r| match r {
            _ if app.nav_gen != nav => {}
            Ok(mut items) if !items.is_empty() => {
                app.push();
                let view = app.view_for(&key);
                let sort = app.api.cfg.library_sorts.get(&key).map(|v| Sort::from_id(v)).unwrap_or(Sort::Name);
                let letters = sort_items(&mut items, sort);
                app.page = Page::Grid {
                    title,
                    key,
                    all: items.clone(),
                    items,
                    filter: "all".into(),
                    focus: 0,
                    view,
                    sort,
                    letters,
                    zone: Zone::Items,
                    rows: vec![],
                    row: 0,
                };
                app.ui.set_status("".into());
                app.render_grid();
            }
            Ok(_) => app.status(tr("Nothing here")),
            Err(e) => app.status(trf("Couldn't open: {error}", &[("error", &format!("{e:#}"))])),
        });
    }

    /// A library-style page for a list of titles fetched elsewhere (a person's films…).
    fn show_list(&mut self, title: String, key: String, mut items: Vec<Item>, default_sort: Sort) {
        self.push();
        let view = self.view_for(&key);
        let sort = self.api.cfg.library_sorts.get(&key).map(|v| Sort::from_id(v)).unwrap_or(default_sort);
        let letters = sort_items(&mut items, sort);
        self.page = Page::Grid {
            title,
            key,
            all: items.clone(),
            items,
            filter: "all".into(),
            focus: 0,
            view,
            sort,
            letters,
            zone: Zone::Items,
            rows: vec![],
            row: 0,
        };
        self.render_grid();
    }

    fn view_for(&self, key: &str) -> View {
        self.api.cfg.library_views.get(key).map(|v| View::from_id(v)).unwrap_or(View::Grid)
    }

    fn render_grid(&mut self) {
        self.epoch += 1;
        let Page::Grid { title, key, items, focus, view, sort, letters, zone, .. } = &self.page else { return };
        let (title, n, focus, view, zone) = (title.clone(), items.len(), *focus, *view, *zone);
        let sort_label = if key == "history" { "" } else { sort.label() };
        let filter_label = match &self.page {
            Page::Grid { key, .. } if key == "history" => String::new(),
            Page::Grid { all, filter, .. } => {
                filter_options(all).into_iter().find(|f| &f.0 == filter).map(|f| f.1).unwrap_or_default()
            }
            _ => String::new(),
        };
        self.ui.set_grid_filter(filter_label.into());
        let letter_model: Vec<SharedString> = letters.iter().map(|l| l.0.clone().into()).collect();
        self.ui.set_grid_title(title.into());
        self.ui.set_grid_count(n as i32);
        self.ui.set_grid_view(view.id().into());
        self.ui.set_grid_sort(sort_label.into());
        self.ui.set_grid_letters(ModelRc::from(Rc::new(VecModel::from(letter_model))));
        self.set_grid_zone(zone);
        self.grid_window = (usize::MAX, 0);
        if view == View::Showcase {
            // the banner's backdrop is per page; start clean so the home one never shows here
            self.hero_url.clear();
            self.hero_shown = false;
            self.ui.set_hero_has_backdrop(false);
        }
        self.ui.set_page("grid".into());
        if view == View::Showcase {
            self.render_showcase();
        } else {
            self.update_grid(focus);
        }
    }

    /// Builds the Showcase rows' models (cards use the 16:9 pictures).
    fn render_showcase(&mut self) {
        let Page::Grid { items, rows, sort, key, .. } = &mut self.page else { return };
        if rows.is_empty() {
            *rows = build_rows(items, *sort, key == "history");
        }
        let (items, rows) = (items.clone(), rows.clone());
        self.show_models.clear();
        let mut shelves = vec![];
        for (r, row) in rows.iter().enumerate() {
            let cards: Vec<Card> = row
                .idx
                .iter()
                .enumerate()
                .map(|(c, &i)| {
                    let it = &items[i];
                    let mut card = self.card(it, c);
                    let img = self.images.get(&it.thumb).cloned();
                    card.has_img = img.is_some();
                    card.img = img.unwrap_or_default();
                    card
                })
                .collect();
            let m = Rc::new(VecModel::from(cards));
            shelves.push(Shelf {
                title: row.title.clone().into(),
                wide: true,
                items: ModelRc::from(m.clone()),
                col: row.col as i32,
                y: r as f32 * show_row_h(),
                scroll_x: 0.0,
            });
            self.show_models.push(m);
        }
        self.show_rows_model.set_vec(shelves);
        self.update_showcase();
    }

    /// Moves the Showcase to its focused row and card: rows above slide away, the focused card
    /// sits at the left like Netflix, and the banner shows it.
    fn update_showcase(&mut self) {
        let Page::Grid { items, rows, row, focus, .. } = &mut self.page else { return };
        let Some(cur) = rows.get(*row) else { return };
        *focus = cur.idx.get(cur.col).copied().unwrap_or(0);
        let (r, it) = (*row, items.get(*focus).cloned());
        let step = show_card_w() + GAP;
        let visible = ((SCREEN_W - MARGIN) / step).ceil() as usize + 1;
        // pictures for the focused row and the one below it
        let mut wants = vec![];
        for rr in r..(r + 2).min(rows.len()) {
            let col = rows[rr].col;
            for c in col.saturating_sub(1)..(col + visible).min(rows[rr].idx.len()) {
                wants.push((items[rows[rr].idx[c]].thumb.clone(), rr, c));
            }
        }
        let cols: Vec<usize> = rows.iter().map(|x| x.col).collect();
        for (i, col) in cols.into_iter().enumerate() {
            if let Some(mut sh) = self.show_rows_model.row_data(i) {
                sh.col = col as i32;
                sh.scroll_x = col as f32 * step;
                self.show_rows_model.set_row_data(i, sh);
            }
        }
        self.ui.set_show_row(r as i32);
        self.ui.set_show_scroll(r as f32 * show_row_h());
        for (u, rr, c) in wants {
            self.want_image(&u, ImgSlot::Show(rr, c), c);
        }
        if let Some(it) = it {
            self.set_hero(&it);
        }
    }

    fn set_grid_zone(&mut self, zone: Zone) {
        let (name, chip, letter) = match zone {
            Zone::Items => ("items", -1, -1),
            Zone::Bar(c) | Zone::Menu(c, _) => ("bar", c as i32, -1),
            Zone::Rail(l) => ("rail", -1, l as i32),
        };
        self.ui.set_grid_zone(name.into());
        self.ui.set_grid_chip(chip);
        let (menu, sel, cur, opts): (i32, usize, usize, Vec<String>) = match (zone, &self.page) {
            (Zone::Menu(1, sel), Page::Grid { all, filter, .. }) => {
                let f = filter_options(all);
                (1, sel, f.iter().position(|x| &x.0 == filter).unwrap_or(0), f.into_iter().map(|x| x.1).collect())
            }
            (Zone::Menu(2, sel), Page::Grid { sort, .. }) => (
                2,
                sel,
                Sort::ALL.iter().position(|x| x == sort).unwrap_or(0),
                Sort::ALL.iter().map(|x| x.label().to_string()).collect(),
            ),
            (Zone::Menu(_, sel), Page::Grid { view, .. }) => (
                3,
                sel,
                View::ALL.iter().position(|x| x == view).unwrap_or(0),
                View::ALL.iter().map(|x| x.label().to_string()).collect(),
            ),
            _ => (-1, 0, 0, vec![]),
        };
        self.ui.set_grid_menu(menu);
        self.ui.set_grid_menu_sel(sel as i32);
        self.ui.set_grid_menu_cur(cur as i32);
        self.ui.set_grid_menu_items(ModelRc::from(Rc::new(VecModel::from(
            opts.into_iter().map(SharedString::from).collect::<Vec<_>>(),
        ))));
        if letter >= 0 {
            self.ui.set_grid_letter(letter);
        }
    }

    /// The rail letter that the item at `focus` is filed under.
    fn letter_of(letters: &[(String, usize)], focus: usize) -> usize {
        letters.iter().rposition(|l| l.1 <= focus).unwrap_or(0)
    }

    fn update_grid(&mut self, focus: usize) {
        let Page::Grid { items, view, letters, .. } = &self.page else { return };
        self.ui.set_grid_letter(Self::letter_of(letters, focus) as i32);
        let view = *view;
        let cols = view.cols();
        let row = focus / cols;
        // rows kept in the model behind / ahead of the focused one
        let (behind, ahead) = match view {
            View::Grid => (2, 4),
            View::List | View::Showcase => (3, 6),
        };
        let lo = row.saturating_sub(behind) * cols;
        let hi = ((row + ahead) * cols).min(items.len());
        let focused = items.get(focus).cloned();
        if (lo, hi) != self.grid_window {
            // copy just the visible slice (a library can hold thousands of items)
            let visible: Vec<Item> = items[lo..hi].to_vec();
            self.grid_window = (lo, hi);
            let cards: Vec<_> = visible.iter().enumerate().map(|(i, it)| self.card(it, lo + i)).collect();
            self.grid_model.set_vec(cards);
            for (i, it) in visible.iter().enumerate() {
                self.want_image(&it.image, ImgSlot::Grid(lo + i), lo + i);
            }
        }
        self.ui.set_grid_focus(focus as i32);
        let scroll = match view {
            View::Grid => row as f32 * grid_row_h() - 150.0,
            _ => row as f32 * list_row_h() - list_row_h(),
        };
        self.ui.set_grid_scroll(scroll.max(0.0));
        let _ = focused;
    }

    fn grid_key(&mut self, k: &str) -> bool {
        let Page::Grid { key, items, all, filter, focus, view, sort, letters, zone, rows, row, .. } = &mut self.page
        else {
            return false;
        };
        let history = key == "history";
        match *zone {
            Zone::Bar(c) => {
                // History has no Filter or Sort button
                let skip = |c: usize| history && (c == 1 || c == 2);
                let nz = match k {
                    "left" => (0..c).rev().find(|&x| !skip(x)).map(Zone::Bar),
                    "right" => (c + 1..4).find(|&x| !skip(x)).map(Zone::Bar),
                    "down" | "back" => Some(Zone::Items),
                    "up" => None,
                    "ok" if c == 0 => {
                        let scope = Scope { title: self.ui.get_grid_title().to_string(), items: all.clone() };
                        self.open_search_in(String::new(), Some(Rc::new(scope)));
                        return true;
                    }
                    // open the dropdown on the current choice
                    "ok" if c == 1 => {
                        Some(Zone::Menu(1, filter_options(all).iter().position(|x| &x.0 == filter).unwrap_or(0)))
                    }
                    "ok" if c == 2 => Some(Zone::Menu(2, Sort::ALL.iter().position(|x| x == sort).unwrap_or(0))),
                    "ok" => Some(Zone::Menu(3, View::ALL.iter().position(|x| x == view).unwrap_or(0))),
                    _ => return false,
                };
                if let Some(z) = nz {
                    *zone = z;
                    self.set_grid_zone(z);
                }
                return true;
            }
            Zone::Menu(c, sel) => {
                let n_opts = match c {
                    1 => filter_options(all).len(),
                    2 => Sort::ALL.len(),
                    _ => View::ALL.len(),
                };
                match k {
                    "up" => *zone = Zone::Menu(c, sel.saturating_sub(1)),
                    "down" => *zone = Zone::Menu(c, (sel + 1).min(n_opts - 1)),
                    "pageup" => *zone = Zone::Menu(c, sel.saturating_sub(6)),
                    "pagedown" => *zone = Zone::Menu(c, (sel + 6).min(n_opts - 1)),
                    "back" | "left" | "right" => *zone = Zone::Bar(c),
                    "ok" => {
                        *zone = Zone::Items;
                        if c == 1 {
                            let (next, label) = filter_options(all).swap_remove(sel);
                            let shown: Vec<Item> = all.iter().filter(|it| passes(it, &next)).cloned().collect();
                            if shown.is_empty() {
                                // an empty page has nothing to focus: keep what is shown
                                self.set_grid_zone(Zone::Items);
                                self.status(trf("No titles match “{filter}”", &[("filter", &label)]));
                                return true;
                            }
                            {
                                *items = shown;
                                *filter = next;
                                *letters = sort_items(items, *sort);
                                rows.clear();
                                *focus = 0;
                                *row = 0;
                            }
                        } else if c == 2 {
                            let next = Sort::ALL[sel];
                            if next != *sort {
                                *sort = next;
                                let cur = items.get(*focus).map(|it| it.id.clone());
                                *letters = sort_items(items, next);
                                rows.clear();
                                // keep the same item focused
                                *focus = cur.and_then(|id| items.iter().position(|it| it.id == id)).unwrap_or(0);
                                self.api.cfg.library_sorts.insert(key.clone(), next.id().into());
                                self.save_cfg();
                            }
                        } else {
                            let v = View::ALL[sel];
                            if v != *view {
                                *view = v;
                                self.api.cfg.library_views.insert(key.clone(), v.id().into());
                                self.save_cfg();
                            }
                        }
                        self.render_grid();
                        return true;
                    }
                    _ => return false,
                }
                let z = *zone;
                self.set_grid_zone(z);
                return true;
            }
            Zone::Rail(l) => {
                let nl = match k {
                    "up" => l.saturating_sub(1),
                    "down" => (l + 1).min(letters.len().saturating_sub(1)),
                    "pageup" => l.saturating_sub(5),
                    "pagedown" => (l + 5).min(letters.len().saturating_sub(1)),
                    "left" | "ok" | "back" => {
                        *zone = Zone::Items;
                        self.set_grid_zone(Zone::Items);
                        return true;
                    }
                    "right" => return true,
                    _ => return false,
                };
                // the list follows the rail, so you see where a letter starts as you move
                let f = letters.get(nl).map(|x| x.1).unwrap_or(0);
                *zone = Zone::Rail(nl);
                *focus = f;
                self.set_grid_zone(Zone::Rail(nl));
                self.update_grid(f);
                return true;
            }
            Zone::Items => {}
        }
        if *view == View::Showcase {
            let Some(cur) = rows.get_mut(*row) else { return false };
            match k {
                "left" if cur.col > 0 => cur.col -= 1,
                "right" if cur.col + 1 < cur.idx.len() => cur.col += 1,
                "pageup" => cur.col = cur.col.saturating_sub(5),
                "pagedown" => cur.col = (cur.col + 5).min(cur.idx.len() - 1),
                "up" if *row > 0 => *row -= 1,
                "up" => {
                    *zone = Zone::Bar(3);
                    self.set_grid_zone(Zone::Bar(3));
                    return true;
                }
                "down" if *row + 1 < rows.len() => *row += 1,
                "ok" => {
                    let it = items[*focus].clone();
                    self.open(it);
                    return true;
                }
                "left" | "right" | "down" => return true,
                _ => return false,
            }
            self.update_showcase();
            return true;
        }
        let n = items.len();
        let f = *focus;
        let cols = view.cols();
        let nf = match k {
            "left" if f % cols > 0 => f - 1,
            "right" if f + 1 < n && (f + 1) % cols != 0 => f + 1,
            // past the right edge: the A–Z rail
            "right" if !letters.is_empty() => {
                let z = Zone::Rail(Self::letter_of(letters, f));
                *zone = z;
                self.set_grid_zone(z);
                return true;
            }
            "up" if f >= cols => f - cols,
            "up" => {
                let z = Zone::Bar(3);
                *zone = z;
                self.set_grid_zone(z);
                return true;
            }
            "down" if f + cols < n => f + cols,
            "down" if f / cols < (n - 1) / cols => n - 1,
            "pagedown" => (f + cols * 3).min(n - 1),
            "pageup" => f.saturating_sub(cols * 3),
            "ok" => {
                let it = items[f].clone();
                self.open(it);
                return true;
            }
            _ => return false,
        };
        *focus = nf;
        self.update_grid(nf);
        true
    }

    /// Saves the config; false (and a message on screen) if it couldn't be written.
    fn save_cfg(&mut self) -> bool {
        match self.api.cfg.save() {
            Ok(()) => true,
            Err(e) => {
                self.status(trf("Couldn't save: {error}", &[("error", &format!("{e:#}"))]));
                false
            }
        }
    }

    // ---------------------------------------------------------------- series
    fn open_series(&mut self, series: Item, want_season: Option<String>) {
        let (api, nav) = (self.api.clone(), self.nav_gen);
        let sid = series.id.clone();
        spawn(async move { api.series(&sid).await }, move |app, r| match r {
            _ if app.nav_gen != nav => {}
            Ok((info, seasons)) => {
                // default season: the requested one, else the first with unwatched episodes
                let season = want_season
                    .and_then(|w| seasons.iter().position(|s| s.id == w))
                    .or_else(|| seasons.iter().position(|s| s.unplayed > 0))
                    .unwrap_or(0);
                app.push();
                app.page = Page::Series { series: info, seasons, season, eps: vec![], ep: 0, pane: 1 };
                app.render_series();
                app.load_episodes();
            }
            Err(e) => app.status(trf("Couldn't open series: {error}", &[("error", &format!("{e:#}"))])),
        });
    }

    fn render_series(&mut self) {
        self.epoch += 1;
        let Page::Series { series, seasons, season, eps, ep, pane } = &self.page else { return };
        let (series, seasons, season, eps, ep, pane) =
            (series.clone(), seasons.clone(), *season, eps.clone(), *ep, *pane);
        self.ui.set_series_title(series.title.clone().into());
        self.ui.set_series_overview(series.overview.clone().into());
        self.ui.set_series_backdrop(Image::default());
        let bd = self.api.image_url(&series.id, "Backdrop", 1280, 720, "");
        self.want_image(&bd, ImgSlot::Backdrop, 0);
        self.season_model.set_vec(seasons.iter().enumerate().map(|(i, s)| self.card(s, i)).collect::<Vec<_>>());
        self.ui.set_season_focus(season as i32);
        self.ui.set_series_pane(pane as i32);
        self.ui.set_ep_count(eps.len() as i32);
        self.ep_window = (usize::MAX, 0);
        self.ui.set_page("series".into());
        self.update_eps(ep);
    }

    fn load_episodes(&mut self) {
        let Page::Series { series, seasons, season, .. } = &self.page else { return };
        let Some(s) = seasons.get(*season) else { return };
        let (api, sid, season_id) = (self.api.clone(), series.id.clone(), s.id.clone());
        let epoch = self.epoch;
        spawn(async move { api.episodes(&sid, &season_id).await }, move |app, r| {
            if app.epoch != epoch {
                return;
            }
            if let (Ok(list), Page::Series { eps, ep, .. }) = (r, &mut app.page) {
                // focus the first not-fully-watched episode
                *ep = list.iter().position(|e| !e.played).unwrap_or(0);
                *eps = list;
                let (n, f) = (eps.len(), *ep);
                app.ui.set_ep_count(n as i32);
                app.ep_window = (usize::MAX, 0);
                app.update_eps(f);
            }
        });
    }

    fn update_eps(&mut self, focus: usize) {
        let Page::Series { eps, .. } = &self.page else { return };
        let eps = eps.clone();
        let lo = focus.saturating_sub(4);
        let hi = (focus + 7).min(eps.len());
        if (lo, hi) != self.ep_window {
            self.ep_window = (lo, hi);
            let cards: Vec<_> = (lo..hi)
                .map(|p| {
                    let e = &eps[p];
                    let mut c = self.card(e, p);
                    // series page shows "E3 · Title" and the overview instead of series name
                    c.title = format!("{}. {}", e.index, e.name).into();
                    let rt = if e.runtime_min > 0 { format!("{} min · ", e.runtime_min) } else { String::new() };
                    c.subtitle = format!("{rt}{}", e.overview).into();
                    c
                })
                .collect();
            self.ep_model.set_vec(cards);
            for p in lo..hi {
                self.want_image(&eps[p].image, ImgSlot::Episode(p), p);
            }
        }
        self.ui.set_ep_focus(focus as i32);
        self.ui.set_ep_scroll((focus as f32 * ep_row_h() - 160.0).max(0.0));
    }

    fn series_key(&mut self, k: &str) -> bool {
        let Page::Series { seasons, season, eps, ep, pane, .. } = &mut self.page else { return false };
        match (*pane, k) {
            (0, "up") if *season > 0 => {
                *season -= 1;
                self.season_changed();
            }
            (0, "down") if *season + 1 < seasons.len() => {
                *season += 1;
                self.season_changed();
            }
            // under the seasons: the show's options (favourite, mark watched)
            (0, "down") => {
                *pane = 2;
                self.ui.set_series_pane(2);
            }
            (2, "up" | "back") => {
                *pane = 0;
                self.ui.set_series_pane(0);
            }
            (2, "ok") => {
                return self.open_focused_menu();
            }
            (2, _) => {}
            (0, "right" | "ok") if !eps.is_empty() => {
                *pane = 1;
                self.ui.set_series_pane(1);
                let f = *ep;
                self.update_eps(f);
            }
            (1, "left") => {
                *pane = 0;
                self.ui.set_series_pane(0);
                self.ui.set_ep_focus(-1);
            }
            (1, "up") if *ep > 0 => {
                *ep -= 1;
                let f = *ep;
                self.update_eps(f);
            }
            (1, "down") if *ep + 1 < eps.len() => {
                *ep += 1;
                let f = *ep;
                self.update_eps(f);
            }
            (1, "pagedown") => {
                *ep = (*ep + 5).min(eps.len().saturating_sub(1));
                let f = *ep;
                self.update_eps(f);
            }
            (1, "pageup") => {
                *ep = ep.saturating_sub(5);
                let f = *ep;
                self.update_eps(f);
            }
            (1, "ok") => {
                if let Some(e) = eps.get(*ep).cloned() {
                    self.open_chooser(e);
                }
            }
            _ => return false,
        }
        true
    }

    fn season_changed(&mut self) {
        let Page::Series { season, eps, ep, .. } = &mut self.page else { return };
        let s = *season;
        eps.clear();
        *ep = 0;
        self.ui.set_season_focus(s as i32);
        self.ep_model.set_vec(vec![]);
        self.ep_window = (usize::MAX, 0);
        self.ui.set_ep_count(0);
        self.epoch += 1;
        self.load_episodes();
    }

    // ---------------------------------------------------------------- chooser
    /// OK on an episode: what to do with it.
    fn open_chooser(&mut self, it: Item) {
        let from = self.focused_item().map(|f| f.1).unwrap_or_default();
        self.open_menu(it, from);
    }

    /// The choices for one title, in the order they are shown.
    fn menu_options(&self, it: &Item, from: From) -> Vec<(String, ChooserAction)> {
        let mut o = vec![];
        let playable = matches!(it.kind.as_str(), "Episode" | "Movie" | "Video" | "MusicVideo");
        if playable {
            if it.progress > 0.01 && it.progress < 0.95 && it.runtime_min > 0 {
                let at = it.progress as f64 * it.runtime_min as f64 * 60.0;
                o.push((trf("Resume {time}", &[("time", &fmt_time(at))]), ChooserAction::Play { resume: true }));
                o.push((tr("Start over").into(), ChooserAction::Play { resume: false }));
            } else {
                o.push((tr("Play").into(), ChooserAction::Play { resume: false }));
            }
        }
        match it.kind.as_str() {
            "Series" if !matches!(self.page, Page::Series { .. }) => {
                o.push((tr("Open show").into(), ChooserAction::Open))
            }
            "Movie" | "Video" if !matches!(&self.page, Page::Detail { item: d, .. } if d.id == it.id) => {
                o.push((tr("Details").into(), ChooserAction::Open))
            }
            "BoxSet" => o.push((tr("Open").into(), ChooserAction::Open)),
            _ => {}
        }
        if it.kind == "Episode" && !matches!(self.page, Page::Series { .. }) && !it.series_id.is_empty() {
            o.push((tr("Go to series").into(), ChooserAction::OpenSeries(it.series_id.clone())));
        }
        o.push(if it.favorite {
            (tr("♥  Remove from Favourites").into(), ChooserAction::Favorite(false))
        } else {
            (tr("♡  Add to Favourites").into(), ChooserAction::Favorite(true))
        });
        if playable || it.kind == "Series" || it.kind == "Season" {
            let watched = it.played && (it.kind != "Series" || it.unplayed == 0);
            o.push(if watched {
                (tr("Mark unwatched").into(), ChooserAction::SetPlayed(false))
            } else {
                (tr("Mark watched").into(), ChooserAction::SetPlayed(true))
            });
        }
        if from.continue_row {
            o.push((tr("Remove from Continue Watching").into(), ChooserAction::RemoveContinue));
        }
        if from.history {
            o.push((tr("Remove from History").into(), ChooserAction::RemoveHistory));
        }
        o.push((tr("Close").into(), ChooserAction::Close));
        o
    }

    /// The title under the remote's focus, and the row it sits in.
    fn focused_item(&self) -> Option<(Item, From)> {
        match &self.page {
            Page::Home if self.header_focus.is_none() => {
                let s = self.shelves.get(self.focus_row)?;
                let it = s.items.get(*self.shelf_cols.get(self.focus_row)?)?.clone();
                Some((it, From { continue_row: s.title == api::CONTINUE, history: false }))
            }
            Page::Grid { items, focus, zone: Zone::Items, key, .. } => {
                Some((items.get(*focus)?.clone(), From { continue_row: false, history: key == "history" }))
            }
            Page::Search { results, area: 1, res, .. } => Some((results.get(*res)?.clone(), From::default())),
            Page::Series { series, pane: 0 | 2, .. } => Some((series.clone(), From::default())),
            Page::Series { eps, ep, pane: 1, .. } => Some((eps.get(*ep)?.clone(), From::default())),
            Page::Detail { extras, zone: 2, sim, .. } => Some((extras.similar.get(*sim)?.clone(), From::default())),
            Page::Detail { zone: 1, .. } => None, // a person, not a title
            Page::Detail { item, .. } => Some((item.clone(), From::default())),
            _ => None,
        }
    }

    /// The Menu key: choices for the focused title.
    fn open_focused_menu(&mut self) -> bool {
        match self.focused_item() {
            Some((it, from)) if !matches!(it.kind.as_str(), "App" | "CollectionFolder" | "UserView" | "Folder") => {
                self.open_menu(it, from);
                true
            }
            _ => false,
        }
    }

    fn open_menu(&mut self, it: Item, from: From) {
        let options = self.menu_options(&it, from);
        let card = self.card(&it, 0);
        self.ui.set_chooser_glyph("".into());
        self.ui.set_chooser_card(card);
        self.ui.set_chooser_overview(it.overview.clone().into());
        self.ui.set_chooser_options(ModelRc::from(Rc::new(VecModel::from(
            options.iter().map(|(t, _)| SharedString::from(t.as_str())).collect::<Vec<_>>(),
        ))));
        self.ui.set_chooser_focus(0);
        self.ui.set_chooser_open(true);
        self.want_image(&it.image, ImgSlot::Chooser, 0);
        self.chooser = Some(Chooser { item: it, from, options, focus: 0, countdown: None });
    }

    /// "Which version?" for a title with several (4K and 1080p files, a director's cut…).
    fn open_versions(&mut self, it: Item, resume: bool, versions: Vec<api::Version>) {
        self.open_menu(it, From::default());
        let options: Vec<(String, ChooserAction)> = versions
            .into_iter()
            .map(|v| {
                let label = if v.detail.is_empty() { v.name } else { format!("{} · {}", v.name, v.detail) };
                (label, ChooserAction::Version { id: v.id, resume })
            })
            .collect();
        self.ui.set_chooser_overview(tr("Which version?").into());
        self.ui.set_chooser_options(ModelRc::from(Rc::new(VecModel::from(
            options.iter().map(|(t, _)| SharedString::from(t.as_str())).collect::<Vec<_>>(),
        ))));
        if let Some(ch) = self.chooser.as_mut() {
            ch.options = options;
            ch.focus = 0;
        }
    }

    /// After an episode ends: show the next one and play it after a countdown.
    /// Any key stops the countdown and leaves the dialog open.
    fn open_next_episode(&mut self, it: Item) {
        self.open_chooser(it);
        if let Some(ch) = self.chooser.as_mut() {
            ch.countdown = Some(AUTOPLAY_SECS);
        }
        self.update_countdown_label();
        self.countdown_timer.start(slint::TimerMode::Repeated, Duration::from_secs(1), || {
            with_app(|app| {
                let Some(ch) = app.chooser.as_mut() else {
                    app.countdown_timer.stop();
                    return;
                };
                match ch.countdown {
                    Some(n) if n > 1 => {
                        ch.countdown = Some(n - 1);
                        app.update_countdown_label();
                    }
                    Some(_) => {
                        app.countdown_timer.stop();
                        let item = ch.item.clone();
                        let resume = matches!(ch.options[0].1, ChooserAction::Play { resume: true });
                        app.close_chooser();
                        app.play(item, resume);
                    }
                    None => app.countdown_timer.stop(),
                }
            });
        });
    }

    fn update_countdown_label(&mut self) {
        let Some(ch) = self.chooser.as_ref() else { return };
        let labels: Vec<SharedString> = ch
            .options
            .iter()
            .enumerate()
            .map(|(i, (t, _))| match (i, ch.countdown) {
                (0, Some(n)) => trf("Next episode in {seconds}", &[("seconds", &n.to_string())]).into(),
                _ => t.as_str().into(),
            })
            .collect();
        self.ui.set_chooser_options(ModelRc::from(Rc::new(VecModel::from(labels))));
    }

    fn chooser_key(&mut self, k: &str) -> bool {
        // any key stops the next-episode countdown (OK still plays right away)
        if self.chooser.as_ref().is_some_and(|c| c.countdown.is_some()) {
            self.countdown_timer.stop();
            if let Some(ch) = self.chooser.as_mut() {
                ch.countdown = None;
            }
            self.update_countdown_label();
        }
        let Some(ch) = self.chooser.as_mut() else { return false };
        match k {
            "up" | "left" if ch.focus > 0 => ch.focus -= 1,
            "down" | "right" if ch.focus + 1 < ch.options.len() => ch.focus += 1,
            // no server yet: Back types an address instead (there is no page to go back to)
            "back" if ch.item.kind == SERVERS => {
                self.close_chooser();
                self.ask_server_address(tr("Type the address of your Jellyfin server."));
                return true;
            }
            "back" | "menu" | "info" if ch.item.kind != SERVERS => {
                self.close_chooser();
                return true;
            }
            "ok" => {
                let action = ch.options[ch.focus].1.clone();
                let item = ch.item.clone();
                let from = ch.from;
                self.close_chooser();
                match action {
                    ChooserAction::Open => match item.kind.as_str() {
                        "Series" => self.open_series(item, None),
                        "BoxSet" => self.open_grid(item),
                        _ => self.open_detail(item),
                    },
                    ChooserAction::Favorite(fav) => self.set_favorite(item, fav),
                    ChooserAction::SetPlayed(played) => self.set_watched(item, played),
                    ChooserAction::RemoveContinue => self.remove_from_continue(item),
                    ChooserAction::RemoveHistory => self.remove_from_history(item, from),
                    ChooserAction::Play { resume } => self.play(item, resume),
                    ChooserAction::Version { id, resume } => {
                        self.play_source = Some(id);
                        self.play(item, resume);
                    }
                    ChooserAction::OpenSeries(id) => {
                        let (api, nav) = (self.api.clone(), self.nav_gen);
                        spawn(async move { api.get_item(&id).await }, move |app, r| {
                            if let (Ok(s), true) = (r, app.nav_gen == nav) {
                                app.open_series(s, None);
                            }
                        });
                    }
                    ChooserAction::Close => {}
                    ChooserAction::Reboot => self.power("reboot"),
                    ChooserAction::PowerOff => self.power("poweroff"),
                    ChooserAction::Server(f) => self.use_found_server(&f),
                    ChooserAction::TypeServer => {
                        self.ask_server_address(tr("Type the address of your Jellyfin server."))
                    }
                }
                return true;
            }
            _ => return true, // swallow other keys while the dialog is open
        }
        self.ui.set_chooser_focus(ch.focus as i32);
        true
    }

    /// Applies `f` to every copy of the title on the current page (and the page under it), so
    /// badges update without reloading the page.
    fn patch_item(&mut self, id: &str, f: impl Fn(&mut Item)) {
        let fix = |items: &mut Vec<Item>| items.iter_mut().filter(|i| i.id == id).for_each(&f);
        for page in std::iter::once(&mut self.page).chain(self.stack.iter_mut()) {
            match page {
                Page::Grid { items, all, filter, sort, letters, rows, focus, row, .. } => {
                    fix(items);
                    fix(all);
                    // titles join or leave the page as they start or stop matching the filter (favourited,
                    // unfavourited, watched under Not watched)
                    let (shown, f) = refilter(all, filter);
                    let now: std::collections::HashSet<&str> = items.iter().map(|i| i.id.as_str()).collect();
                    let same =
                        f == *filter && shown.len() == now.len() && shown.iter().all(|s| now.contains(s.id.as_str()));
                    if !same {
                        let cur = items.get(*focus).map(|it| it.id.clone());
                        *items = shown;
                        *filter = f;
                        *letters = sort_items(items, *sort);
                        rows.clear();
                        *row = 0;
                        *focus = cur
                            .and_then(|c| items.iter().position(|it| it.id == c))
                            .unwrap_or(*focus)
                            .min(items.len().saturating_sub(1));
                    }
                }
                Page::Search { results, scope, .. } => {
                    fix(results);
                    if let Some(sc) = scope {
                        fix(&mut Rc::make_mut(sc).items);
                    }
                }
                Page::Series { series, eps, .. } => {
                    fix(eps);
                    if series.id == id {
                        f(series);
                    }
                }
                Page::Detail { item, extras, .. } => {
                    if item.id == id {
                        f(item);
                    }
                    if extras.similar.iter().any(|i| i.id == id) {
                        fix(&mut Rc::make_mut(extras).similar);
                    }
                }
                _ => {}
            }
        }
        for s in &mut self.shelves {
            fix(&mut s.items);
        }
        self.redraw();
    }

    /// Draws the current page again from its state (after a title changed).
    fn redraw(&mut self) {
        match &self.page {
            Page::Home => {
                let rows: Vec<(usize, Vec<Card>)> = self
                    .shelves
                    .iter()
                    .enumerate()
                    .map(|(r, s)| (r, s.items.iter().enumerate().map(|(i, it)| self.card(it, i)).collect()))
                    .collect();
                for (r, cards) in rows {
                    if let Some(m) = self.shelf_models.get(r) {
                        for (i, mut c) in cards.into_iter().enumerate() {
                            if let Some(old) = m.row_data(i) {
                                c.img = old.img;
                                c.has_img = old.has_img;
                            }
                            m.set_row_data(i, c);
                        }
                    }
                }
            }
            Page::Grid { .. } => self.render_grid(),
            Page::Search { .. } => self.render_search(),
            Page::Series { .. } => {
                if let Page::Series { ep, .. } = &self.page {
                    let f = *ep;
                    self.ep_window = (usize::MAX, 0);
                    self.update_eps(f);
                }
            }
            Page::Detail { .. } => self.render_detail(),
            Page::Settings { .. } => {}
        }
    }

    fn set_favorite(&mut self, it: Item, fav: bool) {
        let (api, id, uid) = (self.api.clone(), it.id.clone(), self.api.cfg.user_id.clone());
        spawn(async move { api.set_favorite(&id, fav).await }, move |app, r| match r {
            _ if app.api.cfg.user_id != uid => {} // someone else is signed in now
            Ok(()) => {
                app.patch_item(&it.id, |i| i.favorite = fav);
                app.status(if fav { tr("Added to Favourites") } else { tr("Removed from Favourites") });
                if matches!(app.page, Page::Home) {
                    app.load_home(); // the Favourites row changes
                }
            }
            Err(e) => app.status(trf("Couldn't update: {error}", &[("error", &format!("{e:#}"))])),
        });
    }

    fn set_watched(&mut self, it: Item, played: bool) {
        let (api, id, uid) = (self.api.clone(), it.id.clone(), self.api.cfg.user_id.clone());
        spawn(async move { api.set_played(&id, played).await }, move |app, r| match r {
            _ if app.api.cfg.user_id != uid => {}
            Ok(()) => {
                app.patch_item(&it.id, |i| {
                    i.played = played;
                    i.progress = 0.0;
                    if played {
                        i.unplayed = 0;
                    }
                });
                app.status(if played { tr("Marked as watched") } else { tr("Marked as unwatched") });
                app.refresh_current();
            }
            Err(e) => app.status(trf("Couldn't update: {error}", &[("error", &format!("{e:#}"))])),
        });
    }

    /// Takes a card off Continue Watching. Something half-watched forgets its resume point (on
    /// the server, so every device agrees); a show's next episode is hidden on this TV, because
    /// Jellyfin can't hide Next Up episodes.
    fn remove_from_continue(&mut self, it: Item) {
        eprintln!("[menu] remove from Continue Watching: {} ({}, progress {:.2})", it.title, it.kind, it.progress);
        if it.progress > 0.0 {
            let (api, id, uid) = (self.api.clone(), it.id.clone(), self.api.cfg.user_id.clone());
            let episode = it.kind == "Episode";
            spawn(async move { api.clear_resume(&id).await }, move |app, r| match r {
                _ if app.api.cfg.user_id != uid => {}
                Ok(()) => {
                    // an episode without a resume point can come straight back as its show's
                    // next episode: hide it there too
                    if episode {
                        app.hide_next_up(it.id.clone());
                    }
                    app.status(tr("Removed from Continue Watching"));
                    app.load_home();
                }
                Err(e) => app.status(trf("Couldn't update: {error}", &[("error", &format!("{e:#}"))])),
            });
        } else {
            self.hide_next_up(it.id.clone());
            self.status(tr("Removed from Continue Watching"));
            self.load_home();
        }
    }

    fn hide_next_up(&mut self, id: String) {
        let hidden = &mut self.api.cfg.hidden_next_up;
        if !hidden.contains(&id) {
            hidden.push(id);
        }
        // keep the list short: old entries are episodes you have long moved past
        if hidden.len() > 200 {
            hidden.remove(0);
        }
        self.save_cfg();
    }

    /// Takes a title off History; it stays marked as watched.
    fn remove_from_history(&mut self, it: Item, from: From) {
        eprintln!("[menu] remove from History: {} ({})", it.title, it.kind);
        let (api, id, uid) = (self.api.clone(), it.id.clone(), self.api.cfg.user_id.clone());
        spawn(async move { api.forget_played_date(&id).await }, move |app, r| match r {
            _ if app.api.cfg.user_id != uid => {}
            Ok(()) => {
                app.status(tr("Removed from History"));
                if !from.history {
                    return;
                }
                if let Page::Grid { items, all, focus, rows, key, .. } = &mut app.page
                    && key == "history"
                {
                    items.retain(|i| i.id != it.id);
                    all.retain(|i| i.id != it.id);
                    *focus = (*focus).min(items.len().saturating_sub(1));
                    rows.clear(); // Showcase rows are rebuilt from the new list
                    if items.is_empty() {
                        app.back();
                        return;
                    }
                    app.render_grid();
                }
            }
            Err(e) => app.status(trf("Couldn't update: {error}", &[("error", &format!("{e:#}"))])),
        });
    }

    // ---------------------------------------------------------------- power
    /// Restart or turn off. Close is first, so a stray press does nothing.
    fn open_power_menu(&mut self) {
        if self.chooser.is_some() {
            self.close_chooser();
        }
        let it = Item {
            kind: "Power".into(),
            title: tr("This TV box").into(),
            name: tr("This TV box").into(),
            ..Default::default()
        };
        let options = vec![
            (tr("Close").to_string(), ChooserAction::Close),
            (tr("Restart").to_string(), ChooserAction::Reboot),
            (tr("Turn off").to_string(), ChooserAction::PowerOff),
        ];
        self.ui.set_chooser_card(Card {
            title: tr("This TV box").into(),
            subtitle: tr(
                "Restart it when something is stuck. After Turn off, unplug and plug in the power to start it again.",
            )
            .into(),
            ..Default::default()
        });
        self.ui.set_chooser_glyph("power".into());
        self.ui.set_chooser_overview("".into());
        self.ui.set_chooser_options(ModelRc::from(Rc::new(VecModel::from(
            options.iter().map(|(t, _)| SharedString::from(t.as_str())).collect::<Vec<_>>(),
        ))));
        self.ui.set_chooser_focus(0);
        self.ui.set_chooser_open(true);
        self.chooser = Some(Chooser { item: it, from: From::default(), options, focus: 0, countdown: None });
    }

    // ---------------------------------------------------------------- updates

    fn update_value(&self) -> String {
        let cur = update::current();
        if let Some(m) = &self.update_running {
            return m.clone();
        }
        match &self.update_new {
            Some(v) => trf("{current} · {version} is out", &[("current", &cur), ("version", v)]),
            None if self.update_checking => trf("{current} · Checking…", &[("current", &cur)]),
            None if self.update_checked => trf("{current} · Up to date", &[("current", &cur)]),
            None => cur,
        }
    }

    fn update_desc(&self) -> String {
        match &self.update_new {
            Some(v) if self.update_installer => trf(
                "Press OK to update to {version}. Couchfin restarts by itself when it's done, in about a minute.",
                &[("version", v)],
            ),
            Some(v) => trf(
                "Couchfin {version} is out. Get it from github.com/{repo}/releases, or update it the way you installed it.",
                &[("version", v), ("repo", update::REPO)],
            ),
            None => tr("Couchfin, a remote-first Jellyfin client. Press OK to look for a new version.").into(),
        }
    }

    /// The audio delay (ms) for the sound output playing now.
    fn audio_delay(&self) -> i32 {
        self.api.cfg.audio_delays.get(&output::delay_key(self.outputs.as_ref())).copied().unwrap_or(0)
    }

    fn refresh_settings(&mut self) {
        if matches!(self.page, Page::Settings { .. }) {
            self.render_settings();
        }
    }

    fn update_ok(&mut self) {
        if self.update_running.is_some() {
            self.status(tr("Updating: wait a moment"));
            return;
        }
        match self.update_new.clone() {
            Some(v) if self.update_installer => self.start_update(v),
            Some(v) => self.status(trf(
                "Get Couchfin {version} from github.com/{repo}/releases",
                &[("version", &v), ("repo", update::REPO)],
            )),
            None => self.check_updates(true),
        }
    }

    /// Asks GitHub for the newest release; once a day by itself, or when you press OK.
    fn check_updates(&mut self, manual: bool) {
        if self.update_checking || self.update_running.is_some() {
            return;
        }
        self.update_checking = true;
        self.refresh_settings();
        spawn(update::check(), move |app, r| {
            app.update_checking = false;
            match r {
                Ok(v) => {
                    app.update_checked = true;
                    app.update_new = v;
                    if manual {
                        match app.update_new.clone() {
                            Some(v) => app.status(trf("Couchfin {version} is out", &[("version", &v)])),
                            None => app.status(tr("Couchfin is up to date")),
                        }
                    }
                    app.update_notice();
                }
                Err(e) => {
                    eprintln!("[update] check failed: {e:#}");
                    if manual {
                        app.status(trf("Couldn't check for updates: {error}", &[("error", &format!("{e:#}"))]));
                    }
                }
            }
            app.refresh_settings();
        });
    }

    /// Says on Home, once per version, that a new one is out.
    fn update_notice(&mut self) {
        let Some(v) = self.update_new.clone() else { return };
        if self.api.cfg.update_seen == v || !matches!(self.page, Page::Home) || self.ui.get_page() == "login" {
            return;
        }
        self.api.cfg.update_seen = v.clone();
        let _ = self.api.cfg.save();
        self.status_for(trf("Couchfin {version} is out: Settings → About to update", &[("version", &v)]), 12);
    }

    /// Starts the couchfin-update service and follows it; restarts Couchfin when it's done.
    fn start_update(&mut self, v: String) {
        self.update_running = Some(trf("Updating to {version}…", &[("version", &v)]));
        self.status(trf("Updating to {version}…", &[("version", &v)]));
        self.refresh_settings();
        let dir = update::dir();
        let since = std::time::SystemTime::now();
        let d2 = dir.clone();
        self.update_timer.start(slint::TimerMode::Repeated, Duration::from_secs(1), move || {
            with_app(|a| {
                if let Some(s) = update::read_status_since(&d2, since)
                    && s.state == "working"
                    && a.update_running.as_ref() != Some(&s.message)
                {
                    a.update_running = Some(update_message(&s));
                    a.refresh_settings();
                }
            })
        });
        spawn(
            async { tokio::process::Command::new("systemctl").args(["start", update::UNIT]).output().await },
            move |app, r| {
                app.update_timer.stop();
                app.update_running = None;
                match (update::read_status_since(&dir, since), r) {
                    (Some(s), _) if s.state == "done" => {
                        app.status_for(
                            trf("Couchfin {version} is installed. Restarting…", &[("version", &s.version)]),
                            10,
                        );
                        slint::Timer::single_shot(Duration::from_secs(2), || with_app(|a| a.restart_self()));
                    }
                    (Some(s), _) if s.state == "current" => {
                        app.update_new = None;
                        app.status(tr("Couchfin is up to date"));
                    }
                    (Some(s), _) if s.state == "failed" => {
                        app.status_for(trf("Couldn't update: {error}", &[("error", &s.message)]), 10)
                    }
                    (_, Ok(o)) => {
                        let err = String::from_utf8_lossy(&o.stderr);
                        let why =
                            err.lines().find(|l| !l.trim().is_empty()).unwrap_or("it didn't start").trim().to_string();
                        app.status_for(trf("Couldn't update: {error}", &[("error", &why)]), 10);
                    }
                    (_, Err(e)) => app.status_for(trf("Couldn't update: {error}", &[("error", &e.to_string())]), 10),
                }
                app.refresh_settings();
            },
        );
    }

    /// Runs the new binary in place of this one (same arguments, same window manager slot).
    fn restart_self(&mut self) {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            match EXE.get().cloned().ok_or("where Couchfin is unknown") {
                Ok(exe) => {
                    eprintln!("[update] restarting {}", exe.display());
                    let err = std::process::Command::new(&exe).args(std::env::args_os().skip(1)).exec();
                    self.status_for(
                        trf(
                            "Couldn't restart ({error}). Restart the box to use the new version.",
                            &[("error", &err.to_string())],
                        ),
                        15,
                    );
                }
                Err(e) => self.status_for(
                    trf("Couldn't restart ({error}). Restart the box to use the new version.", &[("error", e)]),
                    15,
                ),
            }
        }
    }

    /// Runs the "reboot" or "poweroff" hook (default `systemctl reboot` / `systemctl poweroff`).
    fn power(&mut self, what: &'static str) {
        let cmd = self
            .api
            .cfg
            .hooks
            .get(what)
            .filter(|c| !c.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| format!("systemctl {what}"));
        self.status(if what == "reboot" { tr("Restarting…") } else { tr("Turning off…") });
        eprintln!("[power] {what}: {cmd}");
        #[cfg(test)]
        HOOKS_RUN.with(|h| h.borrow_mut().push(cmd));
        #[cfg(not(test))]
        spawn(
            async move {
                let out = tokio::process::Command::new("sh").arg("-c").arg(&cmd).output().await?;
                if out.status.success() {
                    Ok(())
                } else {
                    let err = String::from_utf8_lossy(&out.stderr);
                    anyhow::bail!("{}", err.lines().last().unwrap_or("it failed").trim())
                }
            },
            move |app, r: anyhow::Result<()>| {
                if let Err(e) = r {
                    let e = e.to_string();
                    app.status(if what == "reboot" {
                        trf("Couldn't restart: {error}", &[("error", &e)])
                    } else {
                        trf("Couldn't turn off: {error}", &[("error", &e)])
                    });
                }
            },
        );
    }

    fn close_chooser(&mut self) {
        self.countdown_timer.stop();
        self.chooser = None;
        self.ui.set_chooser_open(false);
    }

    // ---------------------------------------------------------------- playback
    fn play(&mut self, it: Item, resume: bool) {
        if self.playing {
            return;
        }
        self.hook("play");
        self.playing = true;
        // "Starting…" shows while the server is asked; the window hides only once mpv starts
        self.status(trf("Starting {title}…", &[("title", &it.title)]));
        let api = self.api.clone();
        let id = it.id.clone();
        // a show remembers the subtitle chosen in its earlier episodes
        let series_id = if it.kind == "Episode" { it.series_id.clone() } else { String::new() };
        let remembered = self.api.cfg.series_subs.get(&series_id).cloned();
        let remembered_top = self.api.cfg.series_top_subs.get(&series_id).cloned();
        let sid2 = series_id.clone();
        let start_at = self.start_at.take();
        let source = self.play_source.take();
        let it2 = it.clone();
        let (ctl_tx, ctl_rx) = tokio::sync::mpsc::unbounded_channel();
        self.player_ctl = Some(ctl_tx);
        let sound: player::SoundHook = std::sync::Arc::new(|name: &str| {
            if let Some(sfx) = sound::Sfx::from_name(name) {
                let _ = slint::invoke_from_event_loop(move || with_app(|a| a.sounds.play(sfx)));
            }
        });
        spawn(
            async move {
                let (p, next) = tokio::join!(api.playback(&id, source.as_deref()), api.next_episode(&id));
                let mut p = p?;
                // several versions and none chosen yet: ask first
                if source.is_none() && p.versions.len() > 1 {
                    return Ok(Played::Choose(p.versions, start_at));
                }
                p.remembered_sub = remembered;
                p.remembered_top = remembered_top;
                if let Some(max) = player::conversion(&p, &api.cfg.server_conversion) {
                    eprintln!("[player] asking the server to convert {} {}p", p.video_codec, p.height);
                    if let Err(e) = api.convert(&mut p, max).await {
                        // still try the original: mpv may manage, just less smoothly
                        eprintln!("[player] conversion: {e:#}");
                    }
                }
                let next = next.ok().flatten();
                let label =
                    next.as_ref().map(|n| if n.subtitle.is_empty() { n.title.clone() } else { n.subtitle.clone() });
                let start = start_at.unwrap_or(if resume { p.resume_sec } else { 0.0 });
                hide_for_video();
                let out = player::play(api.clone(), p.clone(), start, label, sound, ctl_rx).await;
                api.stop_conversion(&p).await;
                let out = out?;
                let next = if out.ended || out.next_requested { next } else { None };
                Ok::<_, anyhow::Error>(Played::Done(out, next))
            },
            move |app, r| {
                app.playing = false;
                app.player_ctl = None;
                let _ = app.ui.show();
                if app.fullscreen {
                    app.ui.window().set_fullscreen(true);
                }
                match r {
                    Ok(Played::Choose(versions, start_at)) => {
                        app.start_at = start_at;
                        app.open_versions(it2, resume, versions);
                    }
                    Ok(Played::Done(out, next)) => {
                        if !sid2.is_empty() && (out.sub_pick.is_some() || out.top_pick.is_some()) {
                            if let Some(pick) = out.sub_pick.clone() {
                                eprintln!("[player] remembering subtitle {pick:?} for series {sid2}");
                                app.api.cfg.series_subs.insert(sid2.clone(), pick);
                            }
                            if let Some(pick) = out.top_pick.clone() {
                                eprintln!("[player] remembering top subtitle {pick:?} for series {sid2}");
                                app.api.cfg.series_top_subs.insert(sid2.clone(), pick);
                            }
                            app.save_cfg();
                        }
                        app.after_playback(out, next);
                    }
                    Err(e) => app.status(trf("Playback failed: {error}", &[("error", &format!("{e:#}"))])),
                }
            },
        );
    }

    /// Starts Jellyfin remote control for whoever is signed in (again only when that changed).
    fn ensure_cast(&mut self) {
        let c = &self.api.cfg;
        if c.token.is_empty() {
            return self.stop_cast();
        }
        let who = format!("{}|{}|{}|{}", c.server, c.user_id, c.device_id, c.token);
        if who == self.cast_for && self.cast_task.is_some() {
            return;
        }
        self.stop_cast();
        let Some(rt) = RT.get() else { return }; // tests: no runtime, no socket
        let task = rt.spawn(cast::run(self.api.clone(), |c| {
            let _ = slint::invoke_from_event_loop(move || with_app(|a| a.cast_cmd(c)));
        }));
        self.cast_task = Some(task.abort_handle());
        self.cast_for = who;
    }

    fn stop_cast(&mut self) {
        if let Some(t) = self.cast_task.take() {
            t.abort();
        }
        self.cast_for.clear();
    }

    /// A command from a Jellyfin app. During a video it goes to the player (keys too, so the
    /// control bar works from the phone); otherwise it acts like the remote, except on the
    /// sign-in, PIN, profile and remote-setup screens, which stay with whoever is at the TV.
    fn cast_cmd(&mut self, c: cast::Cmd) {
        use cast::Cmd;
        if self.playing {
            let to_player = match c {
                Cmd::Play { ids, index, start } => {
                    self.cast_next = Some((ids, index, start));
                    Some(Cmd::Stop)
                }
                Cmd::Key("home") => Some(Cmd::Stop),
                Cmd::Text(_) | Cmd::Search | Cmd::Show(_) => None,
                other => Some(other),
            };
            if let (Some(c), Some(tx)) = (to_player, &self.player_ctl) {
                let _ = tx.send(c);
            }
            return;
        }
        if self.ui.get_page() == "login" || self.pin.is_some() || self.picker.is_some() || self.wizard.is_some() {
            return;
        }
        match c {
            Cmd::Key(k) => {
                if self.key(k) {
                    let sfx = match k {
                        "ok" => sound::Sfx::Select,
                        "back" | "home" => sound::Sfx::Back,
                        _ => sound::Sfx::Move,
                    };
                    self.sounds.play(sfx);
                }
            }
            Cmd::Text(t) => {
                if self.saver.is_some() {
                    self.stop_saver();
                }
                if !matches!(self.page, Page::Search { .. }) {
                    self.open_search(String::new());
                }
                self.search_edit(|q| *q = t);
            }
            Cmd::Search => {
                if !matches!(self.page, Page::Search { .. }) {
                    self.open_search(String::new());
                }
            }
            Cmd::Message(m) => self.status(m),
            Cmd::Show(id) => {
                let api = self.api.clone();
                spawn(async move { api.get_item(&id).await }, |app, r| match r {
                    Ok(it) => app.open(it),
                    Err(e) => app.status(trf("Couldn't open that: {error}", &[("error", &format!("{e:#}"))])),
                });
            }
            Cmd::Play { ids, index, start } => self.cast_play(ids, index, start),
            _ => {} // pause, volume… with nothing playing
        }
    }

    /// Plays what a phone asked for: a video at once (from `start`, or the beginning), anything
    /// else (a show, a season, a collection) opens its page to pick from.
    fn cast_play(&mut self, ids: Vec<String>, index: usize, start: Option<f64>) {
        let Some(id) = ids.get(index).cloned() else { return };
        let api = self.api.clone();
        spawn(async move { api.get_item(&id).await }, move |app, r| match r {
            Ok(it) if matches!(it.kind.as_str(), "Movie" | "Episode" | "Video" | "MusicVideo" | "Trailer") => {
                if app.saver.is_some() {
                    app.stop_saver();
                }
                app.start_at = start;
                app.play(it, false);
            }
            Ok(it) => app.open(it),
            Err(e) => app.status(trf("Couldn't play that: {error}", &[("error", &format!("{e:#}"))])),
        });
    }

    /// After a video: keep the subtitle style, refresh the page, and offer (or start) the next
    /// episode: at once after "Play now", after a countdown if autoplay is on and wasn't
    /// cancelled, otherwise just offered.
    fn after_playback(&mut self, out: player::Outcome, next: Option<Item>) {
        self.player_ctl = None;
        if let Some(e) = &out.error {
            self.status_for(trf("Couldn't play this: {error}", &[("error", e)]), 10);
        }
        // the phone asked for another title while this one played: that, not the next episode
        let next = if let Some((ids, index, start)) = self.cast_next.take() {
            self.cast_play(ids, index, start);
            None
        } else {
            next
        };
        if let Some((scale, pos)) = out.sub_style {
            self.api.cfg.sub_scale = scale;
            self.api.cfg.sub_pos = pos;
            self.save_cfg();
        }
        if let Some(mode) = out.sound_mode {
            self.api.cfg.sound_mode = mode;
            self.save_cfg();
        }
        if let Some(db) = out.sound_boost {
            self.api.cfg.sound_boost = db;
            self.save_cfg();
        }
        if let Some((key, ms)) = out.audio_delay {
            if ms == 0 {
                self.api.cfg.audio_delays.remove(&key);
            } else {
                self.api.cfg.audio_delays.insert(key, ms);
            }
            self.save_cfg();
        }
        self.refresh_current();
        match next {
            Some(n) if out.next_requested => self.play(n, false),
            Some(n) if self.api.cfg.autoplay && !out.autoplay_cancelled => self.open_next_episode(n),
            Some(n) => self.open_chooser(n),
            None => {}
        }
    }

    /// Plays a web video (a YouTube trailer) through mpv and yt-dlp.
    fn play_web(&mut self, title: String, url: String) {
        if self.playing {
            return;
        }
        self.playing = true;
        self.status(trf("Starting {title}…", &[("title", &title)]));
        let api = self.api.clone();
        let sound: player::SoundHook = std::sync::Arc::new(|_: &str| {});
        let (ctl_tx, ctl_rx) = tokio::sync::mpsc::unbounded_channel();
        self.player_ctl = Some(ctl_tx);
        spawn(
            async move {
                hide_for_video();
                player::play(api, api::Playback::web(title, url), 0.0, None, sound, ctl_rx).await
            },
            |app, r| {
                app.player_ctl = None;
                app.playing = false;
                let _ = app.ui.show();
                if app.fullscreen {
                    app.ui.window().set_fullscreen(true);
                }
                let err = match r {
                    Err(e) => Some(format!("{e:#}")),
                    Ok(out) => out.error,
                };
                if let Some(e) = err {
                    app.status(trf("Couldn't play the trailer: {error}", &[("error", &e)]));
                }
            },
        );
    }

    /// After playback: reload progress for whatever page we're on.
    fn refresh_current(&mut self) {
        match &self.page {
            Page::Home => self.load_home(),
            Page::Series { .. } => {
                let Page::Series { ep, .. } = &self.page else { return };
                let keep = *ep;
                let Page::Series { series, seasons, season, .. } = &self.page else { return };
                let (api, sid, season_id) = (
                    self.api.clone(),
                    series.id.clone(),
                    seasons.get(*season).map(|s| s.id.clone()).unwrap_or_default(),
                );
                let epoch = self.epoch;
                spawn(async move { api.episodes(&sid, &season_id).await }, move |app, r| {
                    if app.epoch != epoch {
                        return;
                    }
                    if let (Ok(list), Page::Series { eps, ep, .. }) = (r, &mut app.page) {
                        *ep = keep.min(list.len().saturating_sub(1));
                        *eps = list;
                        let f = *ep;
                        app.ep_window = (usize::MAX, 0);
                        app.update_eps(f);
                    }
                });
            }
            Page::Detail { item, .. } => {
                let (api, id, uid) = (self.api.clone(), item.id.clone(), self.api.cfg.user_id.clone());
                let want = id.clone();
                spawn(async move { api.get_item(&want).await }, move |app, r| {
                    if let (Ok(fresh), Page::Detail { item, .. }) = (r, &mut app.page)
                        && item.id == id
                        && app.api.cfg.user_id == uid
                    {
                        *item = fresh;
                        app.render_detail();
                    }
                });
            }
            Page::Grid { .. } | Page::Search { .. } | Page::Settings { .. } => {}
        }
    }

    // ---------------------------------------------------------------- screensaver
    /// (Re)starts the wait before the screensaver; Settings → Display → Screensaver.
    fn arm_saver(&mut self) {
        self.saver_preview = false; // a key during a preview's loading ends it
        self.saver_gen += 1; // a backdrop request still on its way no longer starts the saver
        let mins = self.api.cfg.screensaver_min;
        if mins == 0 {
            self.idle_timer.stop();
            return;
        }
        self.idle_timer.start(slint::TimerMode::SingleShot, Duration::from_secs(mins as u64 * 60), || {
            with_app(|a| a.start_saver())
        });
    }

    fn start_saver(&mut self) {
        // never over a video, the login screen, or a dialog waiting for an answer
        if self.playing || self.saver.is_some() || self.chooser.is_some() || self.api.cfg.token.is_empty() {
            self.arm_saver();
            return;
        }
        if self.api.cfg.screensaver_style == "clock" {
            // nothing to fetch: it starts at once, and works with the server down too
            if self.ui.get_page() == "login" {
                self.arm_saver();
                return;
            }
            // starts somewhere new each time
            let next = (chrono::Local::now().timestamp() / 60) as usize;
            self.saver = Some(Saver { items: vec![], next, front_b: false });
            if !self.saver_preview {
                self.hook("screensaver");
            }
            self.ui.set_saver_style("clock".into());
            self.ui.set_saver_on(true);
            self.saver_step();
            self.saver_timer
                .start(slint::TimerMode::Repeated, Duration::from_secs(60), || with_app(|a| a.saver_step()));
            return;
        }
        let (api, gen_now) = (self.api.clone(), self.saver_gen);
        spawn(async move { api.random_backdrops(40).await }, move |app, r| match r {
            _ if app.saver_gen != gen_now => {} // the remote was used meanwhile
            Ok(items)
                if !items.is_empty()
                    && !app.playing
                    && app.saver.is_none()
                    && app.chooser.is_none()
                    && app.ui.get_page() != "login" =>
            {
                app.saver = Some(Saver { items, next: 0, front_b: false });
                if !app.saver_preview {
                    app.hook("screensaver");
                }
                app.ui.set_saver_style("backdrops".into());
                app.ui.set_saver_a(Image::default());
                app.ui.set_saver_b(Image::default());
                app.ui.set_saver_on(true);
                app.saver_step();
                app.saver_timer.start(slint::TimerMode::Repeated, Duration::from_secs(SAVER_SECS), || {
                    with_app(|a| a.saver_step())
                });
            }
            _ => app.arm_saver(),
        });
    }

    /// Loads the next picture into the hidden slot; it fades in once loaded.
    fn saver_step(&mut self) {
        let Some(sv) = self.saver.as_mut() else { return };
        if sv.items.is_empty() {
            // the night clock: a new spot every minute
            sv.next += 1;
            let (x, y) = clock_spot(sv.next);
            let now = chrono::Local::now();
            self.ui.set_saver_x(x);
            self.ui.set_saver_y(y);
            self.ui.set_saver_date(now.format("%A, %-d %B").to_string().into());
            self.ui.set_saver_dim(clock_dim(chrono::Timelike::hour(&now)));
            return;
        }
        let it = sv.items[sv.next % sv.items.len()].clone();
        sv.next += 1;
        let slot_b = !sv.front_b;
        let url = it.backdrop.clone();
        let title = it.title.clone();
        let api = self.api.clone();
        spawn(
            async move {
                let bytes = match imgcache::read(&url) {
                    Some(b) => Some(b),
                    None => api.image_bytes(&url).await.ok(),
                };
                let buf = bytes.and_then(|b| {
                    let img = image::load_from_memory(&b).ok()?.to_rgb8();
                    let (w, h) = img.dimensions();
                    Some(SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(img.as_raw(), w, h))
                });
                (buf, title)
            },
            move |app, (buf, title)| {
                let Some(sv) = app.saver.as_mut() else { return };
                let Some(buf) = buf else { return };
                let img = Image::from_rgb8(buf);
                if slot_b {
                    app.ui.set_saver_b(img);
                } else {
                    app.ui.set_saver_a(img);
                }
                sv.front_b = slot_b;
                app.ui.set_saver_show_b(slot_b);
                app.ui.set_saver_title(title.into());
            },
        );
    }

    fn stop_saver(&mut self) {
        if self.saver.take().is_some() && !self.saver_preview {
            self.hook("wake");
        }
        self.saver_preview = false;
        self.saver_timer.stop();
        self.ui.set_saver_on(false);
        self.ui.set_saver_a(Image::default());
        self.ui.set_saver_b(Image::default());
        self.arm_saver();
    }

    // ---------------------------------------------------------------- keys
    fn key(&mut self, k: &str) -> bool {
        if self.playing {
            return true;
        }
        // F11 (on a PC): full screen or a window
        if k == "char:\u{f70e}" {
            self.fullscreen = !self.fullscreen;
            self.ui.window().set_fullscreen(self.fullscreen);
            return true;
        }
        // the remote wizard: Couchfin's own keys drive its intro and Back-twice-to-leave; the
        // buttons themselves come from the helper
        if let Some(w) = &mut self.wizard {
            match w.app_key(k, std::time::Instant::now()) {
                remote::Outcome::Cancel => self.close_remote(None),
                _ => self.render_remote(),
            }
            return true;
        }
        // any key wakes the screensaver, and does nothing else
        if self.saver.is_some() {
            self.stop_saver();
            return true;
        }
        self.arm_saver();
        if self.ui.get_page() == "login" {
            if self.signin.is_some() {
                return self.signin_key(k);
            }
            match k {
                "back" => {
                    if let Some(a) = self.login_return.take() {
                        self.login_gen += 1; // stop waiting for that code
                        LOGIN_GEN.store(self.login_gen, std::sync::atomic::Ordering::Relaxed);
                        self.api.cfg.use_account(&a);
                        self.go_home();
                    }
                }
                // changing the server only makes sense before anyone is signed in here
                "left" | "right" if self.login_return.is_none() => {
                    self.login_focus = usize::from(k == "right");
                    self.ui.set_login_focus(self.login_focus as i32);
                }
                "ok" if self.ui.get_login_offline() && self.login_focus == 0 => self.retry_start(),
                "ok" => self.open_signin(self.login_focus == 1),
                _ => {}
            }
            return true;
        }
        if self.pin.is_some() {
            return self.pin_key(k);
        }
        if self.picker.is_some() {
            return self.profiles_key(k);
        }
        if self.chooser.is_some() {
            return self.chooser_key(k);
        }
        if k == "home" && !matches!(self.page, Page::Home) {
            self.stack.clear();
            self.nav_gen += 1; // a page still loading must not open over Home
            self.page = Page::Home;
            self.ui.set_page("home".into());
            self.load_home();
            return true;
        }
        // settings handles Back itself (options pane -> category list)
        if matches!(self.page, Page::Settings { pane: 1 | 2, .. }) {
            return self.settings_key(k);
        }
        if k == "back" && matches!(self.page, Page::Grid { zone: Zone::Bar(_) | Zone::Menu(..) | Zone::Rail(_), .. }) {
            return self.grid_key(k);
        }
        if k == "back" {
            return self.back();
        }
        if matches!(self.page, Page::Settings { .. }) {
            return self.settings_key(k);
        }
        if matches!(k, "menu" | "info") {
            return self.open_focused_menu();
        }
        if matches!(self.page, Page::Search { .. }) {
            return self.search_key(k);
        }

        // typing a letter anywhere starts a search ("/" opens it empty)
        if let Some(c) = k.strip_prefix("char:") {
            if c == "/" {
                self.open_search(String::new());
                return true;
            }
            if c.chars().count() == 1 && c.chars().all(char::is_alphanumeric) {
                // on a library page, typing searches that library
                if let Page::Grid { all, key, .. } = &self.page
                    && key != "history"
                {
                    let scope = Scope { title: self.ui.get_grid_title().to_string(), items: all.clone() };
                    self.open_search_in(c.to_lowercase(), Some(Rc::new(scope)));
                } else {
                    self.open_search(c.to_lowercase());
                }
                return true;
            }
            return false;
        }
        if matches!(self.page, Page::Detail { .. }) {
            return self.detail_key(k);
        }
        match self.page {
            Page::Home => self.home_key(k),
            Page::Grid { .. } => self.grid_key(k),
            Page::Series { .. } => self.series_key(k),
            Page::Search { .. } | Page::Settings { .. } | Page::Detail { .. } => unreachable!(),
        }
    }
}

/// The update service's progress, in the interface's language. couchfin-update runs as root
/// and writes English; the messages it writes are matched here.
fn update_message(s: &update::Status) -> String {
    let v = s.version.as_str();
    if s.message == "Looking for a new version…" {
        tr("Looking for a new version…").to_string()
    } else if s.message == format!("Downloading {v}…") {
        trf("Downloading {version}…", &[("version", v)])
    } else if s.message == format!("Installing {v}…") {
        trf("Installing {version}…", &[("version", v)])
    } else {
        s.message.clone()
    }
}

/// Hides Couchfin's window for a video that is about to start (from the playback task).
/// Under sway our surface was composited over mpv's dmabuf video (video invisible). The event
/// loop keeps running (run_event_loop_until_quit).
fn hide_for_video() {
    let _ = slint::invoke_from_event_loop(|| {
        with_app(|a| {
            if a.playing {
                let _ = a.ui.hide();
            }
        })
    });
}

/// Start-up tries that may fail before the sign-in page says the server can't be reached.
const START_TRIES: u32 = 3;

// ---------------------------------------------------------------- login flow
fn start(ui_weak: slint::Weak<AppWindow>) {
    let api = with_app_get(|a| a.api.clone());
    if api.cfg.server.is_empty() {
        with_app(|a| a.ui.set_loading_text(tr("Looking for Jellyfin servers on your network…").into()));
        spawn(api::discover(Duration::from_secs(2)), move |app, found| match found.as_slice() {
            [f] => app.use_found_server(f),
            [] => {
                // nothing answered on the network: ask for the address
                app.ask_server_address(tr("No Jellyfin server answered on this network."));
                let _ = ui_weak;
            }
            _ => app.open_server_choice(found),
        });
        return;
    }
    let gen_now = with_app_get(|a| a.start_gen);
    spawn(async move { api.logged_in().await }, move |app, r| match r {
        _ if app.start_gen != gen_now => {} // a newer try, or another server was chosen
        Ok(signed_in) => {
            app.start_tries = 0;
            let was_offline = app.ui.get_login_offline();
            app.ui.set_login_offline(false);
            if was_offline {
                app.signin = None;
                app.ui.set_signin_open(false);
            }
            if !signed_in {
                return quick_connect(app);
            }
            // sign-ins from before accounts were kept: add them, so Switch user lists them
            if !app.api.cfg.accounts.iter().any(|a| a.user_id == app.api.cfg.user_id) {
                app.api.cfg.remember_account();
                app.save_cfg();
            }
            app.refresh_profile_chip();
            if was_offline { app.go_home() } else { app.load_home() }
        }
        Err(e) => app.start_failed(&format!("{e:#}"), ui_weak),
    });
}

/// Runs start() again after `secs`, unless something newer happened meanwhile.
fn start_later(app: &App, ui_weak: slint::Weak<AppWindow>, secs: u64) {
    let gen_now = app.start_gen;
    slint::Timer::single_shot(Duration::from_secs(secs), move || {
        if with_app_get(|a| a.start_gen == gen_now) {
            start(ui_weak);
        }
    });
}

/// Errors in a row while waiting for a Quick Connect code: a few are waited out (a Wi-Fi blip,
/// the server restarting); after [`Blips::MAX`] the code is given up.
#[derive(Default)]
struct Blips(u32);

impl Blips {
    const MAX: u32 = 5;

    fn ok(&mut self) {
        self.0 = 0;
    }

    /// One more error: whether that's too many in a row.
    fn give_up(&mut self) -> bool {
        self.0 += 1;
        self.0 > Self::MAX
    }
}

fn quick_connect(app: &mut App) {
    app.nav_gen += 1; // pages still loading must not replace the sign-in screen
    app.start_gen += 1; // no start-up retry may replace the code
    app.ui.set_login_offline(false);
    app.ui.set_page("login".into());
    app.ui.set_server(app.api.cfg.server.clone().into());
    app.ui.set_login_code("".into());
    app.ui.set_login_note("".into());
    app.ui.set_login_can_change_server(app.login_return.is_none());
    app.login_gen += 1;
    let gen_now = app.login_gen;
    LOGIN_GEN.store(gen_now, std::sync::atomic::Ordering::Relaxed);
    let mut api = app.api.clone();
    // a new sign-in must not reuse the current user's token, nor (if someone else is still
    // signed in here) their device id
    api.cfg.token.clear();
    if app.login_return.is_some() || !app.api.cfg.accounts.is_empty() {
        api.cfg.device_id = api.cfg.new_device_id();
    }
    spawn(
        async move {
            let (code, secret) = api.quick_connect_start().await?;
            eprintln!("[login] quick connect code {code}");
            let code2 = code.clone();
            let _ = slint::invoke_from_event_loop(move || {
                with_app(|a| {
                    // a code asked for before Back (or before a newer code) is not shown
                    if a.login_gen == gen_now {
                        a.ui.set_login_code(code2.into())
                    }
                })
            });
            let mut blips = Blips::default();
            for _ in 0..600 {
                tokio::time::sleep(Duration::from_secs(1)).await;
                if LOGIN_GEN.load(std::sync::atomic::Ordering::Relaxed) != gen_now {
                    anyhow::bail!("abandoned"); // Back while adding a user, or a newer code
                }
                match api.quick_connect_poll(&secret).await {
                    Ok(true) => return Ok(api.cfg),
                    Ok(false) => blips.ok(),
                    Err(e) => {
                        eprintln!("[login] quick connect poll: {e:#}");
                        if blips.give_up() {
                            return Err(e);
                        }
                    }
                }
            }
            anyhow::bail!("code expired")
        },
        move |app, r: anyhow::Result<api::Config>| match r {
            _ if app.login_gen != gen_now => {} // abandoned (Back while adding a user)
            Ok(cfg) => {
                // take only the new sign-in: settings changed while the code was showing stay
                let c = &mut app.api.cfg;
                c.token = cfg.token;
                c.user_id = cfg.user_id;
                c.user_name = cfg.user_name;
                c.device_id = cfg.device_id;
                c.remember_account();
                app.save_cfg();
                app.login_return = None;
                app.refresh_profile_chip();
                app.go_home();
            }
            Err(e) if format!("{e}") == "code expired" => quick_connect(app),
            Err(e) => {
                // e.g. Quick Connect is switched off on the server: offer a password instead
                eprintln!("[login] quick connect: {e:#}");
                app.ui.set_login_note(
                    trf("Quick Connect isn't available here ({error}).", &[("error", &format!("{e:#}"))]).into(),
                );
                app.login_focus = 0;
                app.ui.set_login_focus(0);
            }
        },
    );
}

/// Developer aid: `COUCHFIN_KEYS="wait:3000 up ok char:p"` presses keys after start-up, so UI
/// flows can be scripted (tests, screenshots) without a remote. Tokens are the key names used by
/// `App::key`; `wait:MS` pauses. Each key is pressed 700 ms after the previous one.
fn replay_keys() {
    let Ok(script) = std::env::var("COUCHFIN_KEYS") else { return };
    let mut at = Duration::from_millis(3000);
    for tok in script.split_whitespace().map(str::to_string) {
        if let Some(ms) = tok.strip_prefix("wait:").and_then(|m| m.parse().ok()) {
            at += Duration::from_millis(ms);
            continue;
        }
        at += Duration::from_millis(700);
        slint::Timer::single_shot(at, move || {
            eprintln!("[keys] {tok}");
            with_app(|a| {
                a.key(&tok);
            });
        });
    }
}

fn with_app_get<T>(f: impl FnOnce(&App) -> T) -> T {
    APP.with(|a| f(a.borrow().as_ref().expect("app")))
}

const HELP: &str = "\
Couchfin — a Jellyfin client for the TV, driven by a remote.

USAGE:
    couchfin [OPTIONS]

OPTIONS:
    --server URL     Jellyfin server, e.g. http://192.168.1.10:8096 (remembered).
                     Without it, Couchfin looks for a server on the local network.
    --user NAME      Sign in with a username and password instead of Quick Connect.
                     The password is read from $COUCHFIN_PASSWORD, or asked for.
    --fullscreen     Start fullscreen (what you want on a TV).
    --logout         Forget the saved sign-in.
    --volume up|down|mute
                     Change the volume and show it in the running Couchfin (for a TV box's
                     volume keys; see contrib/raspberry-pi/sway-kiosk.conf). Without a
                     running Couchfin it shows the same bar over whatever app is on
                     screen (Wayland compositors with layer-shell, like sway).
    -h, --help       Show this help.
    -V, --version    Show the version.

Settings live in ~/.config/couchfin/config.json.
";

fn arg_value(args: &[String], name: &str) -> Option<String> {
    let i = args.iter().position(|a| a == name)?;
    args.get(i + 1).cloned()
}

/// A Home row's title on screen. The server-side rows keep English titles (Continue Watching is
/// found by its title), so they're translated only here.
fn shelf_title(title: &str) -> String {
    match title {
        api::CONTINUE => tr(n_!("Continue Watching")).into(),
        api::FAVOURITES => tr(n_!("Favourites")).into(),
        "Libraries" => tr(n_!("Libraries")).into(),
        "Apps" => tr(n_!("Apps")).into(),
        t => match t.strip_prefix("Latest in ") {
            Some(lib) => trf("Latest in {library}", &[("library", lib)]),
            None => t.to_string(),
        },
    }
}

/// The system's language setting (LC_ALL, else LC_MESSAGES, else LANG), as gettext reads it.
fn system_lang() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .find(|v| !v.is_empty())
        .unwrap_or_default()
}

fn main() -> anyhow::Result<()> {
    if let Ok(exe) = std::env::current_exe() {
        let _ = EXE.set(exe);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        print!("{HELP}");
        return Ok(());
    }
    if args.iter().any(|a| a == "-V" || a == "--version") {
        println!("couchfin {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if let Some(k) = arg_value(&args, "--volume") {
        let k = match k.as_str() {
            "up" => "up",
            "down" => "down",
            "mute" => "mute",
            _ => anyhow::bail!("--volume takes up, down or mute"),
        };
        if !volume::send(k) {
            // no Couchfin on screen (another app is): change it, and show the bar over that app
            let cfg = api::Config::load();
            let b = volume::backend(&cfg.volume_control).ok_or_else(|| anyhow::anyhow!("no volume control found"))?;
            let lv = volume::press(&b, k).ok_or_else(|| anyhow::anyhow!("couldn't change the volume"))?;
            #[cfg(target_os = "linux")]
            if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                osd::run(&b, lv, i18n::resolve(&cfg.ui_language, &system_lang()));
            }
            #[cfg(not(target_os = "linux"))]
            let _ = lv;
        }
        return Ok(());
    }
    let known = ["--server", "--user", "--fullscreen", "--logout"];
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if !known.contains(&a.as_str()) {
            anyhow::bail!("unknown option {a:?} (see --help)");
        }
        if a == "--server" || a == "--user" {
            it.next();
        }
    }

    let mut cfg = api::Config::load();
    if let Some(server) = arg_value(&args, "--server") {
        let server = server.trim_end_matches('/').to_string();
        if server != cfg.server {
            // a sign-in belongs to one server: never send this token anywhere else
            cfg.accounts.clear();
            cfg.token.clear();
            cfg.user_id.clear();
            cfg.user_name.clear();
        }
        cfg.server = server;
        cfg.save()?;
    }
    if args.iter().any(|a| a == "--logout") {
        let me = cfg.user_id.clone();
        cfg.accounts.retain(|a| a.user_id != me);
        cfg.token.clear();
        cfg.user_id.clear();
        cfg.user_name.clear();
        cfg.save()?;
    }
    let fullscreen = args.iter().any(|a| a == "--fullscreen");

    RT.set(tokio::runtime::Builder::new_multi_thread().worker_threads(3).enable_all().build()?).ok();
    IMG_SEM.set(Arc::new(Semaphore::new(6))).ok();
    std::thread::spawn(imgcache::prune);
    // the remote helper (if installed) applies learned buttons while Couchfin runs
    RT.get().unwrap().spawn(remote::hold(|map| {
        let _ = slint::invoke_from_event_loop(move || with_app(|a| a.remote_map = map));
    }));
    // the volume keys (couchfin --volume)
    RT.get().unwrap().spawn(volume::listen(|k| {
        let _ = slint::invoke_from_event_loop(move || with_app(|a| a.volume_key(k)));
    }));

    if let Some(user) = arg_value(&args, "--user") {
        if cfg.server.is_empty() {
            anyhow::bail!("--user needs a server: add --server http://your-server:8096");
        }
        let password = match std::env::var("COUCHFIN_PASSWORD") {
            Ok(p) => p,
            Err(_) => {
                eprint!("Password for {user}: ");
                let mut line = String::new();
                std::io::stdin().read_line(&mut line)?;
                line.trim_end_matches(['\r', '\n']).to_string()
            }
        };
        let mut api = Jellyfin::new(cfg.clone());
        RT.get().unwrap().block_on(api.login_password(&user, &password))?;
        api.cfg.save()?;
        eprintln!("Signed in as {}", api.cfg.user_name);
        cfg = api.cfg;
    }

    let ui = AppWindow::new()?;
    if fullscreen {
        ui.window().set_fullscreen(true);
    }
    let log_keys = std::env::var_os("COUCHFIN_LOG_KEYS").is_some();
    ui.global::<Mouse>().on_click(|what, a, b| {
        let (a, b) = (a.max(0) as usize, b.max(0) as usize);
        let what = what.to_string();
        // after this event: the click may open a page, which must not happen mid-callback
        slint::Timer::single_shot(Duration::ZERO, move || with_app(|app| app.click(&what, a, b)));
    });
    ui.global::<Mouse>().on_back(|| {
        slint::Timer::single_shot(Duration::ZERO, || {
            with_app(|app| {
                app.key("back");
            })
        });
    });
    ui.global::<Mouse>().on_wheel(|dx, dy| {
        slint::Timer::single_shot(Duration::ZERO, move || with_app(|app| app.wheel(dx, dy)));
    });
    ui.on_key(move |k| {
        if log_keys {
            // what each remote button arrives as (for Settings → Remote and bug reports)
            eprintln!("[key] {}", k.escape_debug());
        }
        let mut handled = false;
        with_app(|a| {
            let was_playing = a.playing;
            handled = a.key(k.as_str());
            if handled && !was_playing {
                let sfx = match k.as_str() {
                    "ok" => Some(sound::Sfx::Select),
                    "back" | "home" => Some(sound::Sfx::Back),
                    "up" | "down" | "left" | "right" | "pageup" | "pagedown" => Some(sound::Sfx::Move),
                    _ => None,
                };
                if let Some(sfx) = sfx {
                    a.sounds.play(sfx);
                }
            }
        });
        handled
    });

    let weak = ui.as_weak();
    let app = new_app(&ui, cfg, fullscreen);
    APP.with(|a| *a.borrow_mut() = Some(app));
    with_app(|a| {
        a.apply_language();
        a.apply_scale();
        a.arm_saver();
        if let Some(kept) = api::Config::take_load_problem() {
            a.status_for(
                trf(
                    "Your settings file couldn't be read. It was kept as {file} and Couchfin started fresh.",
                    &[("file", &kept)],
                ),
                30,
            );
        }
    });

    // clock
    let clock = slint::Timer::default();
    let w2 = weak.clone();
    let tick = move || {
        if let Some(ui) = w2.upgrade() {
            ui.set_clock(chrono::Local::now().format("%H:%M").to_string().into());
        }
    };
    tick();
    clock.start(slint::TimerMode::Repeated, Duration::from_secs(15), tick);
    // the sound output: interface sounds follow it when it changes
    // speaker and controller batteries
    let battery_watch = slint::Timer::default();
    battery_watch.start(slint::TimerMode::Repeated, Duration::from_secs(60), || with_app(|a| a.battery_check()));
    slint::Timer::single_shot(Duration::from_secs(5), || with_app(|a| a.battery_check()));
    let output_watch = slint::Timer::default();
    output_watch.start(slint::TimerMode::Repeated, Duration::from_secs(2), || with_app(|a| a.watch_output()));

    start(weak);
    // new versions: shortly after starting, then once a day
    let update_check = slint::Timer::default();
    update_check
        .start(slint::TimerMode::Repeated, Duration::from_secs(24 * 3600), || with_app(|a| a.check_updates(false)));
    slint::Timer::single_shot(Duration::from_secs(30), || with_app(|a| a.check_updates(false)));
    replay_keys();
    ui.window().on_close_requested(|| {
        let _ = slint::quit_event_loop();
        slint::CloseRequestResponse::HideWindow
    });
    ui.show()?;
    slint::run_event_loop_until_quit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- the real App, driven by key presses, on Slint's headless testing backend --------
    // Nothing is fetched in tests (`spawn` has no runtime), so pages are set up directly.

    fn acct(id: &str, name: &str) -> api::Account {
        api::Account { user_id: id.into(), user_name: name.into(), token: format!("t-{id}"), ..Default::default() }
    }

    /// Signed in as "ck"; "gf" and a PIN-locked "kodi" (PIN 1234) are saved too.
    fn cfg(profiles: bool) -> api::Config {
        let mut c = api::Config { server: "http://test.invalid".into(), profiles, sounds: false, ..Default::default() };
        let mut kodi = acct("kodi", "kodi");
        kodi.pin = kodi.pin_hash("1234");
        c.accounts = vec![kodi, acct("ck", "CK"), acct("gf", "Yeen")];
        c.use_account(&c.accounts[1].clone());
        c
    }

    fn app(c: api::Config) -> App {
        thread_local!(static INIT: std::sync::Once = const { std::sync::Once::new() });
        INIT.with(|o| o.call_once(i_slint_backend_testing::init_no_event_loop));
        let ui = AppWindow::new().expect("window");
        let mut a = new_app(&ui, c, false);
        a.ui.set_page("home".into());
        a.show_home(vec![ApiShelf { title: "Movies".into(), wide: false, items: vec![item("m1", false)] }]);
        a
    }

    fn keys(a: &mut App, ks: &str) {
        for k in ks.split_whitespace() {
            a.key(k);
        }
    }

    #[test]
    fn profile_button_is_reachable_only_when_profiles_are_on() {
        let mut a = app(cfg(false));
        keys(&mut a, "up right right right right");
        assert_eq!(a.header_focus, Some(2), "stops at Settings");
        let mut a = app(cfg(true));
        keys(&mut a, "up right right right right");
        assert_eq!(a.header_focus, Some(3));
        keys(&mut a, "ok");
        assert_eq!(a.picker, Some(1), "picker opens on the current profile");
        assert!(a.ui.get_profiles_open());
    }

    #[test]
    fn switching_to_an_unlocked_profile_needs_no_pin() {
        let mut a = app(cfg(true));
        keys(&mut a, "up right right right ok right ok");
        assert!(a.pin.is_none());
        assert_eq!(a.api.cfg.user_id, "gf");
        assert_eq!(a.api.cfg.token, "t-gf");
        assert!(!a.ui.get_profiles_open());
    }

    #[test]
    fn a_locked_profile_asks_for_its_pin() {
        let mut a = app(cfg(true));
        keys(&mut a, "up right right right ok left ok");
        assert!(a.pin.is_some(), "PIN pad open");
        assert_eq!(a.api.cfg.user_id, "ck", "not switched yet");
        keys(&mut a, "char:1 char:2 char:3 char:5");
        assert_eq!(a.api.cfg.user_id, "ck", "wrong PIN keeps the profile");
        assert!(a.pin.is_some());
        // 1 2 3 4 with the arrows
        keys(&mut a, "up ok up up ok up up up ok up up up up ok");
        assert_eq!(a.api.cfg.user_id, "kodi");
        assert!(a.pin.is_none());
    }

    #[test]
    fn back_cancels_the_pin_pad_and_the_picker() {
        let mut a = app(cfg(true));
        keys(&mut a, "up right right right ok left ok back");
        assert!(a.pin.is_none());
        assert_eq!(a.api.cfg.user_id, "ck");
        keys(&mut a, "up right right right ok back");
        assert!(a.picker.is_none());
    }

    #[test]
    fn setting_a_pin_needs_it_twice() {
        let mut a = app(cfg(true));
        a.open_pin(PinMode::Set, String::new());
        let stored = |a: &App| a.api.cfg.accounts.iter().find(|x| x.user_id == "ck").unwrap().pin.clone();
        keys(&mut a, "char:4 char:4 char:4 char:4");
        assert!(stored(&a).is_empty(), "nothing saved after the first entry");
        keys(&mut a, "char:5 char:5 char:5 char:5");
        assert!(a.pin.is_some(), "different second PIN: start again");
        assert!(stored(&a).is_empty(), "nothing saved after a mismatch");
        keys(&mut a, "char:4 char:4 char:4 char:4 char:4 char:4 char:4 char:4");
        assert!(a.pin.is_none());
        let me = a.api.cfg.accounts.iter().find(|x| x.user_id == "ck").unwrap();
        assert_eq!(me.pin, me.pin_hash("4444"));
    }

    #[test]
    fn account_settings_show_user_and_pin_only_with_profiles() {
        let a = app(cfg(false));
        let ids: Vec<_> = a.settings_rows(CAT_ACCOUNT).iter().map(|r| r.0).collect();
        assert!(!ids.contains(&SettingId::SwitchUser) && !ids.contains(&SettingId::Pin));
        let a = app(cfg(true));
        let ids: Vec<_> = a.settings_rows(CAT_ACCOUNT).iter().map(|r| r.0).collect();
        assert!(ids.contains(&SettingId::SwitchUser) && ids.contains(&SettingId::Pin));
    }

    fn grid(a: &mut App, items: Vec<Item>, filter: &str) {
        let (shown, f) = refilter(&items, filter);
        a.page = Page::Grid {
            title: "Movies".into(),
            key: "lib".into(),
            items: shown,
            all: items,
            filter: f,
            focus: 0,
            view: View::ALL[0],
            sort: Sort::ALL[0],
            letters: vec![],
            zone: Zone::Items,
            rows: vec![],
            row: 0,
        };
    }

    fn shown_ids(a: &App) -> Vec<String> {
        match &a.page {
            Page::Grid { items, .. } => items.iter().map(|i| i.id.clone()).collect(),
            _ => vec![],
        }
    }

    #[test]
    fn unfavouriting_under_the_favourites_filter_removes_the_title() {
        let mut a = app(cfg(false));
        grid(&mut a, vec![item("a", true), item("b", true), item("c", false)], "favorites");
        a.patch_item("a", |i| i.favorite = false);
        assert_eq!(shown_ids(&a), ["b"]);
        a.patch_item("c", |i| i.favorite = true);
        let mut ids = shown_ids(&a);
        ids.sort();
        assert_eq!(ids, ["b", "c"]);
    }

    #[test]
    fn unfavouriting_the_only_favourite_drops_the_filter() {
        let mut a = app(cfg(false));
        grid(&mut a, vec![item("a", true)], "favorites");
        a.patch_item("a", |i| i.favorite = false);
        assert!(matches!(&a.page, Page::Grid { filter, .. } if filter == "all"));
        assert_eq!(shown_ids(&a), ["a"]);
    }

    #[test]
    fn header_still_works_when_home_failed_to_load() {
        let mut a = app(cfg(true));
        a.show_home(vec![]); // e.g. the new profile's home request failed
        keys(&mut a, "up right right");
        assert_eq!(a.header_focus, Some(2));
        keys(&mut a, "ok");
        assert!(matches!(a.page, Page::Settings { .. }), "Settings reachable");
    }

    #[test]
    fn home_key_leaves_settings() {
        let mut a = app(cfg(false));
        keys(&mut a, "up right right ok");
        assert!(matches!(a.page, Page::Settings { .. }));
        keys(&mut a, "right home");
        assert!(matches!(a.page, Page::Home));
        let mut a = app(cfg(false));
        keys(&mut a, "up right right ok home");
        assert!(matches!(a.page, Page::Home));
    }

    #[test]
    fn switching_profile_clears_the_old_profiles_rows() {
        let mut a = app(cfg(true));
        assert!(a.shelves_model.row_count() > 0);
        a.switch_user(2);
        assert_eq!(a.shelves_model.row_count(), 0, "no rows of the previous profile on screen");
        assert_eq!(a.ui.get_hero_title(), "");
    }

    #[test]
    fn hooks_run_on_play_and_on_waking_from_the_screensaver() {
        let mut c = cfg(false);
        c.hooks.insert("play".into(), "tv-cec-power on".into());
        c.hooks.insert("wake".into(), "tv-cec-power on".into());
        let mut a = app(c);
        HOOKS_RUN.with(|h| h.borrow_mut().clear());
        a.play(Item { kind: "Movie".into(), ..item("m", false) }, false);
        a.playing = false; // the video has ended (no player runs in tests)
        a.saver = Some(Saver { items: vec![item("b", false)], next: 0, front_b: false });
        keys(&mut a, "ok"); // any key wakes the screensaver
        assert!(a.saver.is_none());
        assert_eq!(HOOKS_RUN.with(|h| h.borrow().clone()), ["tv-cec-power on", "tv-cec-power on"]);
    }

    #[test]
    fn the_update_services_progress_is_translated() {
        // couchfin-update writes these (src/bin/couchfin-update.rs); keep the two in step
        let st = |m: &str, v: &str| update::Status { state: "working".into(), version: v.into(), message: m.into() };
        i18n::set_language("ja");
        assert_ne!(update_message(&st("Looking for a new version…", "")), "Looking for a new version…");
        assert_ne!(update_message(&st("Downloading 0.9.0…", "0.9.0")), "Downloading 0.9.0…");
        assert!(update_message(&st("Installing 0.9.0…", "0.9.0")).contains("0.9.0"));
        assert_ne!(update_message(&st("Installing 0.9.0…", "0.9.0")), "Installing 0.9.0…");
        assert_eq!(update_message(&st("apt failed", "0.9.0")), "apt failed", "anything else as it is");
        i18n::set_language("en");
    }

    #[test]
    fn the_settings_categories_wrap_around() {
        let mut a = app(cfg(false));
        let about = App::CATS.len() - 1;
        a.page = Page::Settings { cat: about, focus: 0, pane: 0 };
        a.key("down");
        assert!(matches!(a.page, Page::Settings { cat: 0, pane: 0, .. }), "About ▼ goes to Playback");
        a.key("up");
        assert!(matches!(a.page, Page::Settings { cat, pane: 0, .. } if cat == about), "Playback ▲ goes to About");
        assert_eq!(App::CATS[0], "Playback");
        assert_eq!(App::CATS[about], "About");
    }

    #[test]
    fn a_remote_button_can_jump_back_30_or_forward_10() {
        let mut a = app(cfg(false));
        let (opts, _) = a.setting_options(SettingId::Key(2)).unwrap();
        let i = opts.iter().position(|o| o == "Back 30 s").expect("Back 30 s offered");
        a.set_option(SettingId::Key(2), i);
        assert_eq!(a.api.cfg.player_keys.left, "seek-back-30");
        assert!(opts.iter().any(|o| o == "Forward 10 s"));
    }

    #[test]
    fn sign_out_asks_first_and_stay_is_highlighted() {
        let mut a = app(cfg(false));
        a.api.cfg.token = "t".into();
        a.api.cfg.user_name = "mei".into();
        let at = a.settings_rows(CAT_ACCOUNT).iter().position(|r| r.0 == SettingId::SignOut).unwrap();
        a.page = Page::Settings { cat: CAT_ACCOUNT, focus: at, pane: 1 };
        a.key("ok");
        assert!(matches!(a.page, Page::Settings { pane: 2, .. }), "a question, not signed out yet");
        assert_eq!(a.api.cfg.token, "t");
        let (opts, cur) = a.setting_options(SettingId::SignOut).unwrap();
        assert_eq!((opts.as_slice(), cur), (["Stay signed in".to_string(), "Sign out mei".to_string()].as_slice(), 0));
        a.key("ok"); // a stray second press keeps them signed in
        assert_eq!(a.api.cfg.token, "t");
        assert!(matches!(a.page, Page::Settings { pane: 1, .. }));
    }

    #[test]
    fn subtitle_size_is_under_language_and_menu_size_says_so() {
        let mut a = app(cfg(false));
        let rows = a.settings_rows(CAT_LANG);
        let r = rows.iter().find(|r| r.0 == SettingId::SubSize).expect("Subtitle size row");
        assert_eq!((r.1.as_str(), r.2.as_str()), ("Subtitle size", "Standard"));
        let (opts, _) = a.setting_options(SettingId::SubSize).unwrap();
        a.set_option(SettingId::SubSize, opts.iter().position(|o| o == "Extra large").unwrap());
        assert_eq!(a.api.cfg.sub_scale, 1.5);
        let display = a.settings_rows(CAT_DISPLAY);
        assert!(display.iter().any(|r| r.0 == SettingId::Size && r.1 == "Menu size"), "not just Size");
    }

    fn open_power_menu_from_settings(a: &mut App) {
        let about = App::CATS.len() - 1;
        a.page = Page::Settings { cat: about, focus: 0, pane: 1 };
        assert!(a.settings_rows(about)[0].0 == SettingId::Power);
        a.key("ok");
    }

    #[test]
    fn about_has_a_power_menu_that_starts_on_close() {
        let mut a = app(cfg(false));
        open_power_menu_from_settings(&mut a);
        let ch = a.chooser.as_ref().expect("power menu");
        let labels: Vec<&str> = ch.options.iter().map(|o| o.0.as_str()).collect();
        assert_eq!(labels, ["Close", "Restart", "Turn off"]);
        assert_eq!(ch.focus, 0, "a stray press changes nothing");
        assert_eq!(a.ui.get_chooser_glyph(), "power");
        keys(&mut a, "ok");
        assert!(a.chooser.is_none());
    }

    fn about_version_row(a: &App) -> (String, String) {
        let rows = a.settings_rows(App::CATS.len() - 1);
        let r = rows.iter().find(|r| r.0 == SettingId::Update).expect("version row");
        (r.2.clone(), r.3.clone())
    }

    #[test]
    fn about_shows_the_version_and_ok_looks_for_a_new_one() {
        let mut a = app(cfg(false));
        let about = App::CATS.len() - 1;
        let cur = env!("CARGO_PKG_VERSION");
        assert_eq!(about_version_row(&a).0, cur);
        let at = a.settings_rows(about).iter().position(|r| r.0 == SettingId::Update).unwrap();
        a.page = Page::Settings { cat: about, focus: at, pane: 1 };
        a.key("ok");
        assert!(a.update_checking);
        assert_eq!(about_version_row(&a).0, format!("{cur} · Checking…"));
        // the answer: nothing newer
        a.update_checking = false;
        a.update_checked = true;
        assert_eq!(about_version_row(&a).0, format!("{cur} · Up to date"));
    }

    #[test]
    fn a_new_version_without_the_updater_points_to_github() {
        let mut a = app(cfg(false));
        let about = App::CATS.len() - 1;
        a.update_new = Some("9.0.0".into());
        let (value, desc) = about_version_row(&a);
        assert!(value.ends_with("9.0.0 is out"), "{value}");
        assert!(desc.contains("github.com/chengkangzai/couchfin/releases"), "{desc}");
        let at = a.settings_rows(about).iter().position(|r| r.0 == SettingId::Update).unwrap();
        a.page = Page::Settings { cat: about, focus: at, pane: 1 };
        a.key("ok");
        assert!(a.update_running.is_none(), "nothing to run it with");
        assert!(a.ui.get_status().contains("Get Couchfin 9.0.0"), "{}", a.ui.get_status());
        // with the updater installed, OK starts it
        a.update_installer = true;
        assert!(about_version_row(&a).1.starts_with("Press OK to update to 9.0.0"));
        a.key("ok");
        assert_eq!(a.update_running.as_deref(), Some("Updating to 9.0.0…"));
    }

    #[test]
    fn home_announces_each_new_version_once() {
        let mut a = app(cfg(false));
        a.page = Page::Home;
        a.ui.set_page("home".into());
        a.update_new = Some("9.0.0".into());
        a.update_notice();
        assert!(a.ui.get_status().contains("Couchfin 9.0.0 is out"));
        assert_eq!(a.api.cfg.update_seen, "9.0.0");
        a.ui.set_status("".into());
        a.update_notice();
        assert_eq!(a.ui.get_status(), "", "only once");
        // not over another page
        a.update_new = Some("9.1.0".into());
        a.page = Page::Settings { cat: 0, focus: 0, pane: 0 };
        a.update_notice();
        assert_eq!(a.ui.get_status(), "");
    }

    #[test]
    fn restart_and_turn_off_run_systemctl_or_the_configured_hook() {
        let mut a = app(cfg(false));
        HOOKS_RUN.with(|h| h.borrow_mut().clear());
        open_power_menu_from_settings(&mut a);
        keys(&mut a, "down ok");
        a.api.cfg.hooks.insert("poweroff".into(), "sudo -n poweroff".into());
        open_power_menu_from_settings(&mut a);
        keys(&mut a, "down down ok");
        assert_eq!(HOOKS_RUN.with(|h| h.borrow().clone()), ["systemctl reboot", "sudo -n poweroff"]);
    }

    #[test]
    fn no_hook_configured_runs_nothing() {
        let mut a = app(cfg(false));
        HOOKS_RUN.with(|h| h.borrow_mut().clear());
        a.saver = Some(Saver { items: vec![item("b", false)], next: 0, front_b: false });
        keys(&mut a, "ok");
        assert!(HOOKS_RUN.with(|h| h.borrow().is_empty()));
    }

    fn outcome(ended: bool, cancelled: bool) -> player::Outcome {
        player::Outcome { ended, autoplay_cancelled: cancelled, ..Default::default() }
    }

    fn next_ep() -> Item {
        Item { kind: "Episode".into(), ..item("e2", false) }
    }

    #[test]
    fn a_sign_in_the_server_turned_down_goes_back_to_sign_in_once() {
        let mut a = app(cfg(true));
        // an old request for another account: that account is forgotten, nothing else changes
        api::note_rejected("t-gf");
        a.server_signed_out();
        assert_eq!(a.ui.get_page(), "home");
        assert!(!a.api.cfg.accounts.iter().any(|x| x.user_id == "gf"));
        // the account in use: back to the sign-in page, with a word on why
        api::note_rejected("t-ck");
        a.server_signed_out();
        assert_eq!(a.ui.get_page(), "login");
        assert!(a.api.cfg.token.is_empty());
        assert!(!a.api.cfg.accounts.iter().any(|x| x.user_id == "ck"));
        assert!(a.api.cfg.accounts.iter().any(|x| x.user_id == "kodi"), "other profiles stay");
        assert_eq!(a.ui.get_login_note(), "The server signed this TV out. Sign in again.");
        // nothing more to do: no second sign-in page
        let gen_now = a.login_gen;
        a.server_signed_out();
        assert_eq!(a.login_gen, gen_now);
    }

    #[test]
    fn an_unreachable_server_offers_try_again_and_change_server() {
        let mut a = app(cfg(false));
        a.ui.set_page("loading".into());
        for _ in 1..START_TRIES {
            a.start_failed("no answer", a.ui.as_weak());
            assert_eq!(a.ui.get_page(), "loading", "the first tries only say so");
        }
        a.start_failed("no answer", a.ui.as_weak());
        assert_eq!(a.ui.get_page(), "login");
        assert!(a.ui.get_login_offline());
        assert_eq!(a.ui.get_login_note(), "Can't reach http://test.invalid. Couchfin keeps trying.");
        // OK on Try again starts a new try, which replaces the waiting one
        let g = a.start_gen;
        keys(&mut a, "ok");
        assert_eq!(a.start_gen, g + 1);
        assert!(a.signin.is_none());
        // Change server asks for an address
        keys(&mut a, "right ok");
        assert!(a.signin.as_ref().is_some_and(|s| s.server_only));
    }

    #[test]
    fn when_several_servers_answer_the_remote_picks_one() {
        let mut a = app(api::Config::default());
        a.ui.set_page("loading".into());
        let found = |n: &str, ip: &str| api::Found { name: n.into(), address: format!("http://{ip}:8096") };
        a.open_server_choice(vec![found("Home", "192.168.1.10"), found("Office", "192.168.1.20")]);
        let labels: Vec<String> = a.chooser.as_ref().unwrap().options.iter().map(|o| o.0.clone()).collect();
        assert_eq!(labels, ["Home · http://192.168.1.10:8096", "Office · http://192.168.1.20:8096", "Type an address"]);
        keys(&mut a, "down ok");
        assert!(a.chooser.is_none());
        assert_eq!(a.api.cfg.server, "http://192.168.1.20:8096");
        // Back (or Type an address) asks for one instead
        a.open_server_choice(vec![found("Home", "192.168.1.10"), found("Office", "192.168.1.20")]);
        keys(&mut a, "back");
        assert!(a.chooser.is_none());
        assert_eq!(a.ui.get_page(), "login");
        assert!(a.signin.as_ref().is_some_and(|s| s.server_only));
    }

    #[test]
    fn quick_connect_waits_out_a_few_network_blips() {
        let mut b = Blips::default();
        for _ in 0..Blips::MAX {
            assert!(!b.give_up());
        }
        b.ok(); // an answer in between starts the count again
        for _ in 0..Blips::MAX {
            assert!(!b.give_up());
        }
        assert!(b.give_up(), "too many in a row");
    }

    #[test]
    fn a_video_that_cannot_be_played_says_why() {
        let mut a = app(cfg(false));
        let out = player::Outcome { error: Some("unrecognized file format".into()), ..Default::default() };
        a.after_playback(out, None);
        assert_eq!(a.ui.get_status(), "Couldn't play this: unrecognized file format");
        assert!(a.chooser.is_none());
    }

    #[test]
    fn after_an_episode_the_next_one_counts_down() {
        let mut a = app(cfg(false));
        a.after_playback(outcome(true, false), Some(next_ep()));
        let ch = a.chooser.as_ref().expect("next episode offered");
        assert_eq!(ch.item.id, "e2");
        assert_eq!(ch.countdown, Some(AUTOPLAY_SECS));
    }

    #[test]
    fn no_countdown_with_autoplay_off_or_after_cancel() {
        let mut c = cfg(false);
        c.autoplay = false;
        let mut a = app(c);
        a.after_playback(outcome(true, false), Some(next_ep()));
        assert_eq!(a.chooser.as_ref().map(|c| c.countdown), Some(None), "offered, not started");
        let mut a = app(cfg(false));
        a.after_playback(outcome(true, true), Some(next_ep()));
        assert_eq!(a.chooser.as_ref().map(|c| c.countdown), Some(None), "Cancel in Up next stops autoplay");
    }

    #[test]
    fn play_now_starts_the_next_episode_at_once() {
        let mut a = app(cfg(false));
        let out = player::Outcome { next_requested: true, ..Default::default() };
        a.after_playback(out, Some(next_ep()));
        assert!(a.playing);
        assert!(a.chooser.is_none());
    }

    fn helper_key(a: &mut App, key: &str) {
        a.remote_msg(remote::Msg::Key(remote::Raw::new("Air remote", key)));
    }

    #[test]
    fn remote_has_its_own_settings_category() {
        let a = app(cfg(false));
        let ids: Vec<_> = a.settings_rows(1).iter().map(|r| r.0).collect();
        assert!(ids.contains(&SettingId::RemoteSetup) && ids.contains(&SettingId::Key(0)));
        assert!(!a.settings_rows(0).iter().any(|r| r.0 == SettingId::Key(0)), "moved out of Playback");
    }

    #[test]
    fn the_remote_wizard_learns_from_the_helper_only() {
        let mut a = app(cfg(false));
        a.start_wizard(None);
        assert!(a.ui.get_remote_open());
        assert_eq!(a.ui.get_remote_phase(), "intro");
        // keys on the intro do nothing but the intro; learning starts with Start
        a.wizard.as_mut().unwrap().begin(std::time::Instant::now() - Duration::from_secs(1));
        a.render_remote();
        // Couchfin's own keys do nothing while it listens (the same press also comes from the helper)
        let page = a.ui.get_page();
        assert!(a.key("down"));
        assert_eq!(a.ui.get_page(), page);
        for k in ["KEY_UP", "KEY_DOWN", "KEY_LEFT", "KEY_RIGHT", "KEY_SELECT"] {
            helper_key(&mut a, k);
        }
        assert_eq!(a.wizard.as_ref().unwrap().i, 5);
        assert_eq!(a.ui.get_remote_key_label(), "Back");
        assert!(a.ui.get_remote_can_skip());
    }

    #[test]
    fn saving_the_remote_waits_for_the_helper() {
        let mut a = app(cfg(false));
        a.start_wizard(None);
        a.wizard.as_mut().unwrap().begin(std::time::Instant::now() - Duration::from_secs(1));
        for k in ["KEY_UP", "KEY_DOWN", "KEY_LEFT", "KEY_RIGHT", "KEY_SELECT"] {
            helper_key(&mut a, k);
        }
        while a.wizard.as_ref().is_some_and(|w| w.phase == remote::Phase::Learning) {
            helper_key(&mut a, "KEY_SELECT");
        }
        assert_eq!(a.ui.get_remote_phase(), "summary");
        helper_key(&mut a, "KEY_SELECT"); // Save
        assert!(a.remote_saving.is_some() && a.wizard.is_some(), "still open until the helper says so");
        a.remote_msg(remote::Msg::Ok);
        assert!(a.wizard.is_none() && !a.ui.get_remote_open());
        assert_eq!(a.remote_map.len(), 1);
        assert_eq!(a.remote_map[0].from, "KEY_SELECT");
    }

    #[test]
    fn opened_by_mistake_the_remote_wizard_closes_with_back() {
        let mut a = app(cfg(false));
        a.start_wizard(None);
        assert!(a.key("back"));
        assert!(a.wizard.is_none() && !a.ui.get_remote_open());
    }

    #[test]
    fn losing_the_helper_closes_the_remote_wizard() {
        let mut a = app(cfg(false));
        a.start_wizard(None);
        a.remote_msg(remote::Msg::Closed);
        assert!(a.wizard.is_none() && !a.ui.get_remote_open());
    }

    #[test]
    fn the_night_clock_needs_no_server_and_any_key_ends_it() {
        let mut c = cfg(false);
        c.screensaver_style = "clock".into();
        c.token = "t".into();
        let mut a = app(c);
        a.start_saver();
        assert!(a.saver.is_some(), "starts at once: nothing to fetch");
        assert_eq!(a.ui.get_saver_style(), "clock");
        assert!(!a.ui.get_saver_date().is_empty());
        let (x, y) = (a.ui.get_saver_x(), a.ui.get_saver_y());
        a.saver_step();
        assert!((a.ui.get_saver_x(), a.ui.get_saver_y()) != (x, y), "it drifts, so nothing burns in");
        assert!(a.key("down"));
        assert!(a.saver.is_none() && !a.ui.get_saver_on());
    }

    #[test]
    fn the_screensaver_can_be_previewed_from_settings() {
        let mut c = cfg(false);
        c.screensaver_style = "clock".into();
        c.screensaver_min = 0; // even when it's switched off
        c.token = "t".into();
        c.hooks.insert("screensaver".into(), "tv-idle-standby start 60".into());
        c.hooks.insert("wake".into(), "tv-cec-power on".into());
        let mut a = app(c);
        let focus = a.settings_rows(CAT_DISPLAY).iter().position(|r| r.0 == SettingId::SaverPreview).unwrap();
        a.page = Page::Settings { cat: CAT_DISPLAY, focus, pane: 1 };
        a.render_settings();
        HOOKS_RUN.with(|h| h.borrow_mut().clear());
        assert!(a.key("ok"));
        assert!(a.ui.get_saver_on());
        assert!(a.key("ok"), "any key ends the preview");
        assert!(!a.ui.get_saver_on());
        assert!(matches!(a.page, Page::Settings { cat: CAT_DISPLAY, .. }), "back where it was");
        assert!(HOOKS_RUN.with(|h| h.borrow().is_empty()), "a preview doesn't put the TV to sleep");
    }

    #[test]
    fn video_sound_mode_is_a_sound_setting_that_is_saved() {
        let mut a = app(cfg(false));
        let row = |a: &App| a.settings_rows(2).into_iter().find(|r| r.0 == SettingId::SoundMode).map(|r| r.2);
        assert_eq!(row(&a).as_deref(), Some("Off"), "off unless chosen");
        let (labels, cur) = a.setting_options(SettingId::SoundMode).unwrap();
        assert_eq!(labels, ["Off", "Night mode", "Clear voices"]);
        assert_eq!(cur, 0);
        a.set_option(SettingId::SoundMode, 2);
        assert_eq!(a.api.cfg.sound_mode, "voice");
        assert_eq!(row(&a).as_deref(), Some("Clear voices"));
    }

    #[test]
    fn volume_boost_is_a_sound_setting_in_db() {
        let mut a = app(cfg(false));
        let row = |a: &App| a.settings_rows(2).into_iter().find(|r| r.0 == SettingId::Boost).map(|r| r.2);
        assert_eq!(row(&a).as_deref(), Some("Off"));
        let (labels, cur) = a.setting_options(SettingId::Boost).unwrap();
        assert_eq!(labels.first().map(String::as_str), Some("Off"));
        assert_eq!(labels.last().map(String::as_str), Some("+20 dB"));
        assert_eq!(cur, 0);
        a.set_option(SettingId::Boost, 3);
        assert_eq!(a.api.cfg.sound_boost, 6);
        assert_eq!(row(&a).as_deref(), Some("+6 dB"));
        a.api.cfg.sound_boost = 5; // set to an odd step from the control bar
        assert_eq!(row(&a).as_deref(), Some("+5 dB"), "shown as it is");
    }

    #[test]
    fn language_settings_build_the_preference_lists() {
        let mut a = app(cfg(false));
        let ids = |a: &App| a.settings_rows(CAT_LANG).iter().map(|r| r.0).collect::<Vec<_>>();
        let value = |a: &App, id| a.settings_rows(CAT_LANG).into_iter().find(|r| r.0 == id).map(|r| r.2);
        assert_eq!(App::CATS[CAT_LANG], "Language");
        assert_eq!(
            ids(&a),
            [SettingId::UiLang, SettingId::SubLang(0), SettingId::SubSize, SettingId::AudioLang(0)],
            "no Then, no Top line yet"
        );
        assert_eq!(value(&a, SettingId::SubLang(0)).as_deref(), Some("As in your Jellyfin profile"));
        let pick = |a: &mut App, id, label: &str| {
            let (opts, _) = a.setting_options(id).unwrap();
            let i = opts.iter().position(|o| o == label).unwrap_or_else(|| panic!("{label} in {opts:?}"));
            a.set_option(id, i);
        };
        pick(&mut a, SettingId::SubLang(0), "繁體中文");
        assert_eq!(a.api.cfg.subtitle_prefs, ["zh-Hant"]);
        assert!(ids(&a).contains(&SettingId::SubLang(1)));
        pick(&mut a, SettingId::SubLang(1), "中文 (any)");
        assert_eq!(a.api.cfg.subtitle_prefs, ["zh-Hant", "zh"]);
        assert_eq!(value(&a, SettingId::SubLang(1)).as_deref(), Some("中文 (any)"));
        // the same language twice says nothing
        pick(&mut a, SettingId::SubLang(0), "中文 (any)");
        assert_eq!(a.api.cfg.subtitle_prefs, ["zh"]);
        pick(&mut a, SettingId::SubLang(0), "As in your Jellyfin profile");
        assert!(a.api.cfg.subtitle_prefs.is_empty());
        // audio works the same; Then → Nothing else drops the second choice
        pick(&mut a, SettingId::AudioLang(0), "日本語");
        pick(&mut a, SettingId::AudioLang(1), "English");
        assert_eq!(a.api.cfg.audio_prefs, ["ja", "en"]);
        pick(&mut a, SettingId::AudioLang(1), "Nothing else");
        assert_eq!(a.api.cfg.audio_prefs, ["ja"]);
        // the top line only with the second subtitle on, and choosing it doesn't switch that on
        a.api.cfg.second_subtitle = Some(true);
        assert!(ids(&a).contains(&SettingId::TopLang));
        pick(&mut a, SettingId::TopLang, "English");
        assert_eq!(a.api.cfg.secondary_subtitle_prefs, ["en"]);
        a.api.cfg.second_subtitle = None;
        a.api.cfg.secondary_subtitle_prefs.clear();
        a.set_option(SettingId::TopLang, 1);
        assert_eq!(a.api.cfg.second_subtitle, Some(false), "still off");
        // a hand-written entry is shown and kept
        a.api.cfg.subtitle_prefs = vec!["study".into()];
        let (opts, cur) = a.setting_options(SettingId::SubLang(0)).unwrap();
        assert_eq!(opts[cur], "Name has “study”", "a tag, not a language");
        a.set_option(SettingId::SubLang(0), cur);
        assert_eq!(a.api.cfg.subtitle_prefs, ["study"]);
    }

    #[test]
    fn audio_delay_is_kept_for_each_sound_output() {
        let mut a = app(cfg(false));
        let row = |a: &App| a.settings_rows(2).into_iter().find(|r| r.0 == SettingId::AudioDelay).map(|r| r.2);
        assert_eq!(row(&a).as_deref(), Some("Off"));
        let (labels, cur) = a.setting_options(SettingId::AudioDelay).unwrap();
        assert_eq!(labels[cur], "Off");
        assert_eq!(labels.first().map(String::as_str), Some("Sound 500 ms earlier"));
        assert_eq!(labels.last().map(String::as_str), Some("Sound 500 ms later"));
        // no helper: one delay for the box
        a.set_option(SettingId::AudioDelay, 7);
        assert_eq!(a.api.cfg.audio_delays.get("default"), Some(&-150));
        assert_eq!(row(&a).as_deref(), Some("Sound 150 ms earlier"));
        // with the helper, each output has its own
        a.outputs = Some(output::parse("jack\tSpeakers\nbt:AA\tX50\n", "bt:AA", "auto"));
        assert_eq!(row(&a).as_deref(), Some("Off"), "the speaker hasn't got one yet");
        a.set_option(SettingId::AudioDelay, 6);
        assert_eq!(a.api.cfg.audio_delays.get("bt:AA"), Some(&-200));
        a.outputs = Some(output::parse("jack\tSpeakers\nbt:AA\tX50\n", "jack", "jack"));
        assert_eq!(row(&a).as_deref(), Some("Off"), "the jack is on time");
        // back to Off forgets it
        a.outputs = Some(output::parse("jack\tSpeakers\nbt:AA\tX50\n", "bt:AA", "auto"));
        a.set_option(SettingId::AudioDelay, 10);
        assert!(!a.api.cfg.audio_delays.contains_key("bt:AA"));
    }

    fn speaker(name: &str, paired: bool, connected: bool) -> bluetooth::Device {
        bluetooth::Device {
            path: format!("/org/bluez/hci0/dev_{name}"),
            address: "00:11:22:33:44:55".into(),
            name: name.into(),
            paired,
            connected,
            audio: true,
            ..Default::default()
        }
    }

    fn with_bt(a: &mut App, powered: bool, devices: Vec<bluetooth::Device>) {
        a.bt = bluetooth::State { adapter: Some("/org/bluez/hci0".into()), powered, discovering: false, devices };
        a.bt_fetched = Some(Instant::now());
    }

    #[test]
    fn buttons_look_apart_and_the_remotes_keys_have_a_section() {
        let mut a = app(cfg(false));
        // Display: three settings, then Preview screensaver, a button a little further down
        a.page = Page::Settings { cat: CAT_DISPLAY, focus: 0, pane: 1 };
        a.render_settings();
        let rows = a.ui.get_settings();
        let last = rows.row_count() - 1;
        let preview = rows.row_data(last).unwrap();
        assert_eq!((preview.kind.as_str(), preview.icon.as_str()), ("action", icons::PLAY));
        assert_eq!(preview.gap, 1, "apart from the settings above it");
        assert_eq!(rows.row_data(0).unwrap().gap, 0);
        // Remote: Up, Down, Left, Right and OK under their own heading, each with its key
        a.page = Page::Settings { cat: 1, focus: 0, pane: 1 };
        a.render_settings();
        let rows = a.ui.get_settings();
        let all: Vec<SettingRow> = (0..rows.row_count()).map(|i| rows.row_data(i).unwrap()).collect();
        let up = all.iter().position(|r| r.label == "Up").expect("an Up row");
        assert_eq!(all[up].heading, "During a video");
        let labels: Vec<&str> = all[up..up + 5].iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, ["Up", "Down", "Left", "Right", "OK"]);
        let keys = [icons::KEY_UP, icons::KEY_DOWN, icons::KEY_LEFT, icons::KEY_RIGHT, icons::KEY_OK];
        assert!(all[up..up + 5].iter().zip(keys).all(|(r, k)| r.icon == k));
        // every category has its icon, and every row of every category has one too
        assert_eq!(a.ui.get_settings_cat_icons().row_count(), App::CATS.len());
        a.api.cfg.second_subtitle = Some(true); // shows the top-subtitle row
        a.api.cfg.subtitle_prefs = vec!["en".into()];
        a.api.cfg.audio_prefs = vec!["en".into()];
        for cat in 0..App::CATS.len() {
            a.page = Page::Settings { cat, focus: 0, pane: 1 };
            for (id, label, _, _) in a.settings_rows(cat) {
                assert!(!a.setting_icon(id).is_empty(), "{} › {label} has no icon", App::CATS[cat]);
            }
        }
    }

    /// Text marked for translation must also be translated where it is shown: every row, value
    /// and choice in Settings, in every language, is checked against the catalogue.
    #[test]
    fn every_settings_text_is_shown_translated() {
        let mut a = app(cfg(true));
        a.api.cfg.second_subtitle = Some(true);
        a.api.cfg.subtitle_prefs = vec!["en".into(), "ja".into()];
        a.api.cfg.audio_prefs = vec!["en".into(), "ja".into()];
        let mut found = vec![];
        for (lang, locale, _) in i18n::LANGUAGES.iter().skip(1) {
            i18n::set_language(lang);
            let po = std::fs::read_to_string(format!(
                "{}/lang/{locale}/LC_MESSAGES/couchfin.po",
                env!("CARGO_MANIFEST_DIR")
            ))
            .unwrap();
            let cat = i18n::parse_po(&po);
            // English left on screen although the catalogue has its translation
            let english = |t: &str| cat.get(t).is_some_and(|tr| tr != t);
            for c in 0..App::CATS.len() {
                a.page = Page::Settings { cat: c, focus: 0, pane: 1 };
                for (id, label, value, desc) in a.settings_rows(c) {
                    let mut texts = vec![label.to_string(), value.to_string(), desc.to_string()];
                    if let Some((opts, _)) = a.setting_options(id) {
                        texts.extend(opts);
                    }
                    for t in texts.into_iter().filter(|t| english(t)) {
                        found.push(format!("{lang}: {} › {label}: {t:?}", App::CATS[c]));
                    }
                }
            }
        }
        i18n::set_language("en");
        assert!(found.is_empty(), "shown in English although translated (a missing tr()):\n{}", found.join("\n"));
    }

    #[test]
    fn bluetooth_has_its_own_category_after_sound() {
        assert_eq!(App::CATS[CAT_BT], "Bluetooth");
        assert_eq!(App::CATS[CAT_BT - 1], "Sound");
        assert_eq!(App::CATS[CAT_DISPLAY], "Display");
        assert_eq!(App::CATS[CAT_ACCOUNT], "Account");
    }

    #[test]
    fn without_bluetooth_the_page_says_why() {
        let mut a = app(cfg(false));
        a.bt_error = Some("This device has no Bluetooth adapter.".into());
        let rows = a.settings_rows(CAT_BT);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].0 == SettingId::Info);
        assert_eq!(rows[0].2, "Not available");
        assert!(rows[0].3.contains("no Bluetooth adapter"));
    }

    #[test]
    fn a_game_controller_gets_its_own_icon_and_words() {
        let mut a = app(cfg(false));
        let pad = bluetooth::Device {
            kind: bluetooth::Kind::Gamepad,
            audio: false,
            ..speaker("8BitDo SN30 Pro", true, true)
        };
        with_bt(&mut a, true, vec![pad.clone(), bluetooth::Device { connected: false, ..pad }]);
        let rows = a.settings_rows(CAT_BT);
        assert!(rows[1].3.contains("in games"), "connected: {}", rows[1].3);
        assert!(rows[2].3.contains("Home button"), "paired, asleep: {}", rows[2].3);
        assert!(!rows[2].3.contains("speaker"), "no speaker talk for a pad");
        assert_eq!(a.setting_icon(SettingId::BtDevice(0)), icons::GAMEPAD);
        let search = rows.iter().find(|r| r.0 == SettingId::BtSearch).unwrap();
        assert!(search.1.contains("controllers"));
    }

    #[test]
    fn bluetooth_lists_speakers_under_the_switch() {
        let mut a = app(cfg(false));
        with_bt(&mut a, false, vec![speaker("Kitchen", true, false)]);
        let ids: Vec<_> = a.settings_rows(CAT_BT).iter().map(|r| r.0).collect();
        assert!(ids == [SettingId::BtPower], "switched off: only the switch");
        with_bt(&mut a, true, vec![speaker("JBL Go", true, true), speaker("Soundcore", false, false)]);
        let rows = a.settings_rows(CAT_BT);
        let ids: Vec<_> = rows.iter().map(|r| r.0).collect();
        assert!(
            ids == [SettingId::BtPower, SettingId::BtDevice(0), SettingId::BtSearch, SettingId::BtDevice(1)],
            "my devices, then Find speakers and what it found"
        );
        assert_eq!((rows[1].1.as_str(), rows[1].2.as_str()), ("JBL Go", "Connected"));
        assert_eq!((rows[3].1.as_str(), rows[3].2.as_str()), ("Soundcore", "New"));
        a.page = Page::Settings { cat: CAT_BT, focus: 0, pane: 1 };
        a.render_settings();
        let ui_rows = a.ui.get_settings();
        let row = |i| ui_rows.row_data(i).unwrap();
        assert_eq!(row(0).kind, "toggle");
        assert_eq!(row(0).icon, icons::BLUETOOTH);
        assert_eq!((row(1).heading.as_str(), row(1).tone.as_str()), ("My devices", "good"));
        assert_eq!((row(2).kind.as_str(), row(2).heading.as_str()), ("action", "Add a device"));
        assert_eq!(row(3).tone, "", "a found speaker isn't connected");
    }

    #[test]
    fn ok_on_a_found_speaker_pairs_it_and_shows_it_working() {
        let mut a = app(cfg(false));
        with_bt(&mut a, true, vec![speaker("Soundcore", false, false)]);
        a.page = Page::Settings { cat: CAT_BT, focus: 2, pane: 1 };
        a.key("ok");
        assert!(matches!(a.page, Page::Settings { pane: 2, .. }), "OK shows what can be done");
        assert_eq!(a.setting_options(SettingId::BtDevice(0)).unwrap().0, ["Pair and connect"]);
        a.key("ok");
        assert!(matches!(a.page, Page::Settings { cat: CAT_BT, focus: 2, pane: 1 }));
        assert_eq!(a.bt_busy.as_deref(), Some("/org/bluez/hci0/dev_Soundcore"));
        assert_eq!(a.settings_rows(CAT_BT)[2].2, "Working…");
        a.key("ok");
        assert!(matches!(a.page, Page::Settings { pane: 1, .. }), "no second pairing while one runs");
    }

    #[test]
    fn a_paired_speaker_can_be_forgotten() {
        let mut a = app(cfg(false));
        with_bt(&mut a, true, vec![speaker("Kitchen", true, false)]);
        a.page = Page::Settings { cat: CAT_BT, focus: 1, pane: 1 };
        assert_eq!(a.settings_rows(CAT_BT)[1].2, "Not connected");
        a.key("ok");
        assert_eq!(a.setting_options(SettingId::BtDevice(0)).unwrap().0, ["Connect", "Forget this device"]);
        a.key("down");
        a.key("ok");
        assert!(a.bt_busy.is_some(), "Forget started");
    }

    #[test]
    fn a_new_sound_output_is_noticed_without_a_restart() {
        let mut a = app(cfg(false));
        let d = with_outputs(&mut a, "jack\tSpeakers\nbt:CC\tX50\n", "jack", "auto");
        a.watch_output();
        assert_eq!(a.out_current, "jack");
        std::fs::write(d.join("current"), "bt:CC\n").unwrap();
        a.watch_output();
        assert_eq!(a.out_current, "bt:CC", "followed at once, so interface sounds reopen there");
        a.use_output("jack", "Speakers");
        assert!(!a.ui.get_status().contains("next video"), "{}", a.ui.get_status());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn plugging_in_a_usb_card_says_where_the_sound_went() {
        let mut a = app(cfg(false));
        let d = with_outputs(&mut a, "jack\tSpeakers\nusb:Device\tUSB Audio Device\n", "jack", "auto");
        a.watch_output();
        assert_eq!(a.ui.get_status(), "", "nothing to say at start");
        std::fs::write(d.join("current"), "usb:Device\n").unwrap();
        a.watch_output();
        assert_eq!(a.ui.get_status(), "Sound now plays through USB Audio Device.");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_volume_key_shows_a_bar_with_where_the_sound_goes() {
        let mut a = app(cfg(false));
        let d = with_outputs(&mut a, "jack\tSpeakers\nusb:Device\tUSB Audio Device\n", "usb:Device", "auto");
        a.show_volume(Some(volume::Level { percent: 45, muted: false }));
        assert!(a.ui.get_vol_shown());
        assert_eq!((a.ui.get_vol_level(), a.ui.get_vol_text().as_str()), (45, "45%"));
        assert_eq!(a.ui.get_vol_output(), "USB Audio Device");
        assert_eq!(a.ui.get_vol_icon(), icons::SOUND);
        a.show_volume(Some(volume::Level { percent: 45, muted: true }));
        assert_eq!((a.ui.get_vol_level(), a.ui.get_vol_text().as_str()), (0, "Muted"));
        assert_eq!(a.ui.get_vol_icon(), icons::MUTED);
        a.show_volume(None);
        assert!(a.ui.get_status().contains("Couldn't change the volume"));
        let _ = std::fs::remove_dir_all(d);
    }

    fn with_outputs(a: &mut App, outputs: &str, current: &str, choice: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!(
            "couchfin-test-audio-{}-{}",
            std::process::id(),
            outputs.len() + current.len()
        ));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("outputs"), outputs).unwrap();
        std::fs::write(d.join("current"), current).unwrap();
        std::fs::write(d.join("choice"), choice).unwrap();
        a.audio_dir = d.clone();
        d
    }

    #[test]
    fn idle_speakers_can_be_turned_off_and_it_says_so() {
        let mut a = app(cfg(false));
        let x50 = speaker("Logitech X50", true, true);
        let id = format!("bt:{}", x50.address);
        // a different length from other tests' lists, so a folder of its own
        let d = with_outputs(&mut a, &format!("usb:Device\tUSB Audio Device\n{id}\tLogitech X50\n\n"), &id, "auto");
        with_bt(&mut a, true, vec![x50]);
        let ids = |a: &App| a.settings_rows(CAT_BT).iter().map(|r| r.0).collect::<Vec<_>>();
        assert!(!ids(&a).contains(&SettingId::BtSleep), "only when the helper runs on PipeWire");
        std::fs::write(d.join("backend"), "pipewire\n").unwrap();
        assert!(ids(&a).contains(&SettingId::BtSleep));
        let row = |a: &App| a.settings_rows(CAT_BT).into_iter().find(|r| r.0 == SettingId::BtSleep).unwrap();
        assert_eq!(row(&a).2, "Never");
        // choose After 15 minutes
        let focus = ids(&a).iter().position(|i| *i == SettingId::BtSleep).unwrap();
        a.page = Page::Settings { cat: CAT_BT, focus, pane: 1 };
        a.render_settings();
        a.key("ok");
        a.key("down");
        a.key("down");
        a.key("ok");
        assert_eq!(std::fs::read_to_string(d.join("bt-sleep")).unwrap().trim(), "15");
        assert_eq!(row(&a).2, "After 15 minutes");
        // the helper turns the idle speaker off: sound falls back to the USB card
        a.watch_output();
        std::fs::write(d.join("slept"), format!("{id}\n")).unwrap();
        std::fs::write(d.join("current"), "usb:Device").unwrap();
        a.watch_output();
        assert_eq!(a.ui.get_status(), "Logitech X50 was disconnected to save its battery: nothing played for a while.");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn sound_output_shows_only_with_the_helper_and_switches_outputs() {
        let mut a = app(cfg(false));
        a.page = Page::Settings { cat: CAT_SOUND, focus: 0, pane: 1 };
        a.render_settings();
        assert!(a.settings_rows(CAT_SOUND)[0].0 != SettingId::Output, "no helper: no row");
        let d = with_outputs(&mut a, "jack\tSpeakers (3.5 mm jack)\nhdmi:vc4hdmi0\tTV over HDMI\n", "jack", "auto");
        a.render_settings();
        let rows = a.settings_rows(CAT_SOUND);
        assert!(rows[0].0 == SettingId::Output);
        assert_eq!(rows[0].2, "Automatic · Speakers (3.5 mm jack)");
        a.key("ok");
        assert_eq!(a.setting_options(SettingId::Output).unwrap().1, 0, "Automatic is the current choice");
        a.key("down");
        a.key("down");
        a.key("ok");
        assert_eq!(std::fs::read_to_string(d.join("choice")).unwrap().trim(), "hdmi:vc4hdmi0");
        assert!(matches!(a.page, Page::Settings { pane: 1, .. }));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_speaker_running_low_shows_its_battery_and_says_so_once() {
        let mut a = app(cfg(false));
        let mut x50 = speaker("Logitech X50", true, true);
        let mut pad = speaker("Wireless Controller", true, true);
        pad.kind = bluetooth::Kind::Gamepad;
        pad.address = "A0:AB:51:12:34:56".into();
        pad.battery = Some(90);
        let st = |x50: &bluetooth::Device, pad: &bluetooth::Device| bluetooth::State {
            adapter: Some("/org/bluez/hci0".into()),
            powered: true,
            discovering: false,
            devices: vec![x50.clone(), pad.clone()],
        };
        x50.battery = Some(60);
        a.battery_update(st(&x50, &pad));
        let chips: Vec<_> =
            a.ui.get_batteries().iter().map(|c| (c.icon.to_string(), c.text.to_string(), c.low)).collect();
        assert_eq!(
            chips,
            [
                (icons::SPEAKER.to_string(), "60%".to_string(), false),
                (icons::GAMEPAD.to_string(), "90%".to_string(), false)
            ]
        );
        assert_eq!(a.ui.get_status(), "");
        x50.battery = Some(34);
        a.battery_update(st(&x50, &pad));
        assert_eq!(a.ui.get_status(), "Logitech X50 battery is at 34%. Charge it when you finish.");
        a.ui.set_status("".into());
        a.battery_update(st(&x50, &pad));
        assert_eq!(a.ui.get_status(), "", "once");
        x50.battery = Some(19);
        a.battery_update(st(&x50, &pad));
        assert_eq!(a.ui.get_status(), "Logitech X50 battery is low (19%). Charge it soon.");
        assert!(a.ui.get_batteries().row_data(0).unwrap().low);
        // turned off to charge: its chip goes
        x50.connected = false;
        a.battery_update(st(&x50, &pad));
        assert_eq!(a.ui.get_batteries().row_count(), 1);
    }

    #[test]
    fn a_connected_speaker_can_take_the_sound() {
        let mut a = app(cfg(false));
        let mut jbl = speaker("JBL Go", true, true);
        jbl.battery = Some(80);
        let id = format!("bt:{}", jbl.address);
        let d = with_outputs(&mut a, &format!("jack\tJack\n{id}\tJBL Go\n"), "jack", "jack");
        with_bt(&mut a, true, vec![jbl]);
        a.page = Page::Settings { cat: CAT_BT, focus: 1, pane: 1 };
        a.render_settings();
        assert_eq!(a.settings_rows(CAT_BT)[1].2, "Connected · 80%");
        a.key("ok");
        assert_eq!(a.setting_options(SettingId::BtDevice(0)).unwrap().0[0], "Play the sound here");
        a.key("ok");
        assert_eq!(std::fs::read_to_string(d.join("choice")).unwrap().trim(), id);
        std::fs::write(d.join("current"), &id).unwrap(); // the helper follows
        a.render_settings();
        assert_eq!(a.settings_rows(CAT_BT)[1].2, "Sound plays here · 80%");
        assert_eq!(a.setting_options(SettingId::BtDevice(0)).unwrap().0[0], "Disconnect");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_speaker_that_disappears_under_the_cursor_is_no_crash() {
        let mut a = app(cfg(false));
        with_bt(&mut a, true, vec![speaker("Kitchen", false, false)]);
        a.page = Page::Settings { cat: CAT_BT, focus: 2, pane: 2 };
        with_bt(&mut a, true, vec![]); // the search ended and it wasn't paired
        a.bt_redraw();
        assert!(matches!(a.page, Page::Settings { cat: CAT_BT, focus: 1, pane: 1 }));
        a.page = Page::Settings { cat: CAT_BT, focus: 5, pane: 1 };
        a.key("ok");
        assert!(matches!(a.page, Page::Settings { cat: CAT_BT, focus: 1, pane: 1 }));
    }

    #[test]
    fn forgetting_learned_buttons_sits_apart_and_asks_first() {
        let mut a = app(cfg(false));
        a.remote_map =
            vec![remote::Button { device: "remote".into(), from: "KEY_SELECT".into(), to: "KEY_ENTER".into() }];
        let rows = a.settings_rows(1);
        let last = rows.len() - 1;
        assert!(rows[last].0 == SettingId::RemoteReset, "last, away from the everyday rows");
        a.page = Page::Settings { cat: 1, focus: last, pane: 1 };
        a.render_settings();
        let shown = a.ui.get_settings().row_data(last).unwrap();
        assert_eq!(shown.kind, "danger");
        assert_eq!(shown.heading, "Reset", "under a heading of its own");
        assert!(a.ui.get_settings().row_data(0).unwrap().heading.is_empty());
        a.key("ok");
        assert!(matches!(a.page, Page::Settings { pane: 2, .. }), "OK asks first");
        let (opts, cur) = a.setting_options(SettingId::RemoteReset).unwrap();
        assert_eq!(opts, ["Keep them", "Forget 1 learned button"]);
        assert_eq!(cur, 0, "Keep them is the one already highlighted");
        a.key("ok"); // Keep them
        assert_eq!(a.remote_map.len(), 1, "nothing forgotten");
        assert!(matches!(a.page, Page::Settings { cat: 1, pane: 1, .. }));
    }

    #[test]
    fn with_nothing_learned_there_is_nothing_to_forget() {
        let mut a = app(cfg(false));
        let last = a.settings_rows(1).len() - 1;
        a.page = Page::Settings { cat: 1, focus: last, pane: 1 };
        a.render_settings();
        a.key("ok");
        assert!(matches!(a.page, Page::Settings { pane: 1, .. }), "no question to answer");
    }

    #[test]
    fn a_phone_moves_around_the_menus_like_the_remote() {
        let mut a = app(cfg(false));
        a.page = Page::Settings { cat: 0, focus: 0, pane: 1 };
        a.render_settings();
        a.cast_cmd(cast::Cmd::Key("down"));
        assert!(matches!(a.page, Page::Settings { focus: 1, .. }));
    }

    #[test]
    fn text_typed_on_the_phone_searches_for_it() {
        let mut a = app(cfg(false));
        a.cast_cmd(cast::Cmd::Text("bleach".into()));
        assert!(matches!(&a.page, Page::Search { query, .. } if query == "bleach"));
        a.cast_cmd(cast::Cmd::Text("blue lock".into()));
        assert!(matches!(&a.page, Page::Search { query, .. } if query == "blue lock"), "replaces, doesn't append");
    }

    #[test]
    fn the_phone_cant_drive_the_sign_in_screen() {
        let mut a = app(cfg(false));
        a.ui.set_page("login".into());
        a.cast_cmd(cast::Cmd::Text("x".into()));
        assert!(!matches!(a.page, Page::Search { .. }));
    }

    #[test]
    fn during_a_video_commands_go_to_the_player() {
        let mut a = app(cfg(false));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        a.playing = true;
        a.player_ctl = Some(tx);
        a.cast_cmd(cast::Cmd::Pause);
        a.cast_cmd(cast::Cmd::Key("ok"));
        assert_eq!(rx.try_recv().ok(), Some(cast::Cmd::Pause));
        assert_eq!(rx.try_recv().ok(), Some(cast::Cmd::Key("ok")), "the control bar opens, as with the remote");
        a.cast_cmd(cast::Cmd::Text("ignored".into()));
        assert!(rx.try_recv().is_err(), "no search over a video");
    }

    #[test]
    fn playing_something_else_from_the_phone_stops_this_video_first() {
        let mut a = app(cfg(false));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        a.playing = true;
        a.player_ctl = Some(tx);
        a.cast_cmd(cast::Cmd::Play { ids: vec!["m1".into()], index: 0, start: Some(30.0) });
        assert_eq!(rx.try_recv().ok(), Some(cast::Cmd::Stop));
        assert!(a.cast_next.is_some());
        // the video ends: the asked-for title comes next, not the next episode's card
        a.playing = false;
        a.after_playback(outcome(true, false), Some(Item { id: "ep2".into(), ..Default::default() }));
        assert!(a.cast_next.is_none());
        assert!(a.chooser.is_none(), "no Up next / chooser for the old show");
    }

    #[test]
    fn screensaver_style_is_a_display_setting() {
        let a = app(cfg(false));
        let ids: Vec<_> = a.settings_rows(CAT_DISPLAY).iter().map(|r| r.0).collect();
        assert!(ids.contains(&SettingId::SaverStyle));
    }

    #[test]
    fn the_night_clock_never_leaves_the_screen() {
        for step in 0..500 {
            let (x, y) = clock_spot(step);
            assert!((0.08..=0.92).contains(&x) && (0.08..=0.92).contains(&y), "{step}: {x} {y}");
        }
    }

    #[test]
    fn the_sign_in_page_offers_a_password_and_another_server() {
        let mut c = cfg(false);
        c.token.clear();
        let mut a = app(c);
        quick_connect(&mut a);
        assert_eq!(a.ui.get_page(), "login");
        a.key("ok");
        assert!(a.ui.get_signin_open() && !a.ui.get_signin_server_only());
        // typed on a real keyboard
        for k in ["char:c", "char:k"] {
            a.key(k);
        }
        assert_eq!(a.ui.get_signin_fields().row_data(1).unwrap(), "ck");
        a.key("back");
        assert!(!a.ui.get_signin_open() && a.signin.is_none());
        a.key("right");
        a.key("ok");
        assert!(a.ui.get_signin_server_only());
    }

    #[test]
    fn adding_a_user_cannot_change_the_server() {
        let mut a = app(cfg(false));
        a.login_return = a.api.cfg.accounts.first().cloned();
        quick_connect(&mut a);
        assert!(!a.ui.get_login_can_change_server());
        a.key("right");
        a.key("ok");
        assert!(!a.ui.get_signin_server_only(), "still the password form");
    }

    #[test]
    fn a_click_does_what_ok_does_there() {
        let mut a = app(cfg(false));
        a.page = Page::Settings { cat: 0, focus: 0, pane: 0 };
        a.render_settings();
        a.click("setcat", 2, 0); // Sound
        assert!(matches!(a.page, Page::Settings { cat: 2, pane: 0, .. }));
        let before = a.api.cfg.sounds;
        a.click("setrow", 3, 0); // Interface sounds: a switch (under Video sound, Volume boost, Audio delay)
        assert_eq!(a.api.cfg.sounds, !before);
        assert!(matches!(a.page, Page::Settings { cat: 2, focus: 3, pane: 1 }));
        a.click("nothing-here", 0, 0);
        assert!(matches!(a.page, Page::Settings { cat: 2, .. }), "an unknown target does nothing");
    }

    #[test]
    fn the_wheel_moves_like_the_arrows() {
        let mut a = app(cfg(false));
        a.page = Page::Settings { cat: 0, focus: 0, pane: 0 };
        a.render_settings();
        a.wheel(0.0, -25.0);
        assert!(matches!(a.page, Page::Settings { cat: 0, .. }), "less than a notch: nothing yet");
        a.wheel(0.0, -55.0); // 80 in all: two notches down
        assert!(matches!(a.page, Page::Settings { cat: 2, .. }));
        a.wheel(0.0, 40.0);
        assert!(matches!(a.page, Page::Settings { cat: 1, .. }));
    }

    #[test]
    fn clicking_the_sign_in_keyboard_types() {
        let mut c = cfg(false);
        c.token.clear();
        let mut a = app(c);
        quick_connect(&mut a);
        a.click("login", 0, 0);
        assert!(a.signin.is_some());
        a.click("signinkey", signin::COLS + 2, 0); // "e"
        assert_eq!(a.signin.as_ref().unwrap().fields[signin::USER], "e");
        a.click("signinfield", signin::PASSWORD, 0);
        assert_eq!(a.signin.as_ref().unwrap().focus, signin::PASSWORD);
    }

    #[test]
    fn a_real_mouse_click_reaches_the_click_handler() {
        use slint::platform::{PointerEventButton, WindowEvent};
        let mut a = app(cfg(false));
        a.ui.window().set_size(slint::PhysicalSize::new(1280, 720));
        a.page = Page::Settings { cat: 0, focus: 0, pane: 0 };
        a.render_settings();
        let got: Rc<RefCell<Vec<(String, i32, i32)>>> = Default::default();
        let g = got.clone();
        a.ui.global::<Mouse>().on_click(move |w, x, y| g.borrow_mut().push((w.to_string(), x, y)));
        let backs = Rc::new(std::cell::Cell::new(0));
        let b2 = backs.clone();
        a.ui.global::<Mouse>().on_back(move || b2.set(b2.get() + 1));
        let at = |x: f32, y: f32, button, a: &App| {
            let position = slint::LogicalPosition::new(x, y);
            a.ui.window().dispatch_event(WindowEvent::PointerPressed { position, button });
            a.ui.window().dispatch_event(WindowEvent::PointerReleased { position, button });
        };
        // the categories on the left: Playback, Remote, Sound, Display… 60 px apart from y≈116
        at(200.0, 296.0, PointerEventButton::Left, &a);
        assert_eq!(got.borrow().as_slice(), [("setcat".to_string(), 3, 0)]);
        at(640.0, 700.0, PointerEventButton::Right, &a);
        assert_eq!(backs.get(), 1, "right-click is Back");
    }

    #[test]
    fn f11_switches_between_a_window_and_full_screen() {
        let mut a = app(cfg(false));
        let was = a.fullscreen;
        assert!(a.key("char:\u{f70e}"));
        assert_eq!(a.fullscreen, !was);
    }

    #[test]
    fn up_next_and_autoplay_are_playback_settings() {
        let a = app(cfg(false));
        let ids: Vec<_> = a.settings_rows(0).iter().map(|r| r.0).collect();
        assert!(ids.contains(&SettingId::UpNext) && ids.contains(&SettingId::Autoplay));
    }

    #[test]
    fn the_interface_language_can_be_chosen_in_settings() {
        let mut a = app(cfg(false));
        let (opts, cur) = a.setting_options(SettingId::UiLang).unwrap();
        assert_eq!(cur, 0, "Automatic");
        let zh = opts.iter().position(|o| o == "简体中文").unwrap();
        a.set_option(SettingId::UiLang, zh);
        a.after_setting_change();
        assert_eq!(a.api.cfg.ui_language, "zh-Hans");
        assert_eq!(App::CATS.map(tr)[CAT_LANG], "语言");
        let row = a.settings_rows(CAT_LANG).into_iter().find(|r| r.0 == SettingId::UiLang).unwrap();
        assert_eq!(row.2, "简体中文");
        assert_ne!(row.1, "Interface language");
        assert_eq!(a.ui.get_search_title(), "搜索", "Slint's own strings follow");
        a.set_option(SettingId::UiLang, 0);
        a.after_setting_change();
        assert_eq!(tr("Settings"), "Settings", "back to the system's (English here)");
    }

    #[test]
    fn match_frame_rate_is_an_opt_in_playback_setting() {
        let mut a = app(cfg(false));
        assert!(!a.api.cfg.match_frame_rate, "off unless chosen");
        let focus = a.settings_rows(0).iter().position(|r| r.0 == SettingId::MatchRate).unwrap();
        a.page = Page::Settings { cat: 0, focus, pane: 1 };
        a.render_settings();
        keys(&mut a, "ok");
        assert!(a.api.cfg.match_frame_rate);
    }

    #[test]
    fn ok_on_any_episode_opens_its_menu() {
        let mut a = app(cfg(false));
        let ep = Item { kind: "Episode".into(), ..item("e1", false) };
        a.page = Page::Series {
            series: Item { kind: "Series".into(), ..item("s", false) },
            seasons: vec![],
            season: 0,
            eps: vec![ep],
            ep: 0,
            pane: 1,
        };
        keys(&mut a, "ok");
        assert!(a.chooser.is_some(), "menu, not straight into playback");
        assert!(!a.playing);
    }

    #[test]
    fn menu_on_a_recommendation_acts_on_that_title() {
        let mut a = app(cfg(false));
        let extras = api::Extras { similar: vec![item("other", false)], ..Default::default() };
        a.page =
            Page::Detail { item: item("movie", false), focus: 0, extras: Rc::new(extras), zone: 2, cast: 0, sim: 0 };
        keys(&mut a, "menu");
        assert_eq!(a.chooser.as_ref().map(|c| c.item.id.as_str()), Some("other"), "the menu is for the recommendation");
        a.close_chooser();
        a.page = Page::Detail { item: item("movie", false), focus: 0, extras: Rc::default(), zone: 1, cast: 0, sim: 0 };
        assert!(a.focused_item().is_none(), "no title menu on a person");
    }

    fn pad() -> PinPad {
        PinPad { mode: PinMode::Set, digits: String::new(), cur: 0 }
    }

    fn press_all(p: &mut PinPad, keys: &str) -> PinStep {
        let mut last = PinStep::Typing;
        for k in keys.split_whitespace() {
            last = p.press(k);
        }
        last
    }

    #[test]
    fn pin_digits_chosen_with_the_arrows() {
        let mut p = pad();
        // 1, then 9 (down from 0), then 0, then 2
        let step = press_all(&mut p, "up ok down ok ok up up ok");
        assert_eq!(step, PinStep::Done("1902".into()));
    }

    #[test]
    fn pin_typed_with_number_keys() {
        let mut p = pad();
        assert_eq!(press_all(&mut p, "char:4 char:3 char:2 char:1"), PinStep::Done("4321".into()));
    }

    #[test]
    fn pin_left_deletes_and_back_on_empty_cancels() {
        let mut p = pad();
        assert_eq!(press_all(&mut p, "char:1 char:2 left delete"), PinStep::Typing);
        assert!(p.digits.is_empty());
        assert_eq!(p.press("back"), PinStep::Cancel);
    }

    #[test]
    fn a_title_with_versions_asks_which_and_plays_that_one() {
        let mut a = app(cfg(false));
        let movie = Item { id: "m".into(), title: "Dune".into(), kind: "Movie".into(), ..Default::default() };
        let vs = vec![
            api::Version { id: "uhd".into(), name: "Dune - 4K".into(), detail: "4K · HEVC · 58.1 GB".into() },
            api::Version { id: "hd".into(), name: "Dune - 1080p".into(), detail: "1080p · H264 · 9.0 GB".into() },
        ];
        a.open_versions(movie, true, vs);
        assert_eq!(a.ui.get_chooser_overview(), "Which version?");
        let labels: Vec<String> = a.chooser.as_ref().unwrap().options.iter().map(|o| o.0.clone()).collect();
        assert_eq!(labels, ["Dune - 4K · 4K · HEVC · 58.1 GB", "Dune - 1080p · 1080p · H264 · 9.0 GB"]);
        keys(&mut a, "down ok");
        assert!(a.chooser.is_none());
        assert!(a.playing, "plays straight away");
        assert!(a.play_source.is_none(), "the choice went to that play()");
    }

    fn item(id: &str, fav: bool) -> Item {
        Item { id: id.into(), title: id.into(), favorite: fav, ..Default::default() }
    }

    #[test]
    fn refilter_adds_titles_that_now_match_and_drops_the_rest() {
        // Favourites filter shows a; b was favourited elsewhere, a was unfavourited
        let all = vec![item("a", false), item("b", true), item("c", false)];
        let (items, filter) = refilter(&all, "favorites");
        assert_eq!(filter, "favorites");
        assert_eq!(items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["b"]);
    }

    #[test]
    fn refilter_falls_back_to_everything_when_nothing_matches() {
        let all = vec![item("a", false), item("b", false)];
        let (items, filter) = refilter(&all, "favorites");
        assert_eq!(filter, "all");
        assert_eq!(items.len(), 2);
    }

    #[test]
    fn pin_ignores_other_keys() {
        let mut p = pad();
        assert_eq!(press_all(&mut p, "char:a menu pageup"), PinStep::Typing);
        assert!(p.digits.is_empty());
    }
}
