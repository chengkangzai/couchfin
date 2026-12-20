//! Matching the screen's refresh rate to the video's frame rate, so a 25 fps film plays at
//! 50 Hz instead of stuttering at 60. Only under sway for now: it changes the mode with
//! `swaymsg` and puts the old one back when the video ends. The resolution never changes.

use serde_json::Value;
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mode {
    pub width: i64,
    pub height: i64,
    /// in millihertz, as sway gives it: 59940 = 59.94 Hz
    pub refresh: i64,
}

impl Mode {
    fn hz(&self) -> f64 {
        self.refresh as f64 / 1000.0
    }
    /// the mode as `swaymsg output … mode` takes it
    pub fn arg(&self) -> String {
        format!("{}x{}@{:.3}Hz", self.width, self.height, self.hz())
    }
}

/// How well a refresh rate shows `fps`: 0 = every frame shown the same number of times
/// (25 fps at 50 Hz), 1 = the steady 3:2 cadence of film on a TV (23.976 fps at 59.94 Hz),
/// None = an uneven cadence that stutters now and then (23.976 fps at 60 Hz).
fn fit(hz: f64, fps: f64) -> Option<u8> {
    const SLACK: f64 = 0.02; // Hz
    let k = (hz / fps).round();
    if k >= 1.0 && (hz - k * fps).abs() < SLACK {
        return Some(0);
    }
    let k2 = (2.0 * hz / fps).round();
    if k2 >= 2.0 && (hz - k2 * fps / 2.0).abs() < SLACK {
        return Some(1);
    }
    None
}

/// The mode to switch to for a video of `fps`, among `modes` of the current resolution; None
/// when the current mode is already as good as any (or the frame rate is unknown).
pub fn best(fps: f64, current: Mode, modes: &[Mode]) -> Option<Mode> {
    if fps.is_nan() || fps <= 1.0 {
        return None;
    }
    let now = fit(current.hz(), fps);
    let pick = modes
        .iter()
        .filter(|m| m.width == current.width && m.height == current.height)
        .filter_map(|m| fit(m.hz(), fps).map(|f| (f, m)))
        // best cadence, then the lowest rate that has it (closest to the film's own)
        .min_by(|a, b| a.0.cmp(&b.0).then(a.1.refresh.cmp(&b.1.refresh)))?;
    match now {
        Some(f) if f <= pick.0 => None,
        _ if *pick.1 == current => None,
        _ => Some(*pick.1),
    }
}

fn mode(v: &Value) -> Option<Mode> {
    Some(Mode { width: v["width"].as_i64()?, height: v["height"].as_i64()?, refresh: v["refresh"].as_i64()? })
}

/// The output Couchfin shows on, its mode now and the modes it offers, from `swaymsg -t get_outputs`.
fn output(outputs: &Value) -> Option<(String, Mode, Vec<Mode>)> {
    let list = outputs.as_array()?;
    let active: Vec<&Value> = list.iter().filter(|o| o["active"].as_bool() == Some(true)).collect();
    let o = active.iter().find(|o| o["focused"].as_bool() == Some(true)).or(active.first())?;
    let name = o["name"].as_str()?.to_string();
    let current = mode(&o["current_mode"])?;
    let modes = o["modes"].as_array()?.iter().filter_map(mode).collect();
    Some((name, current, modes))
}

/// Puts the screen's mode back when dropped (when the video ends, however it ends).
pub struct Switched {
    output: String,
    back: Mode,
}

impl Drop for Switched {
    fn drop(&mut self) {
        eprintln!("[display] {} back to {}", self.output, self.back.arg());
        let _ = Command::new("swaymsg").args(["output", &self.output, "mode", &self.back.arg()]).output();
    }
}

/// Switches the screen to the refresh rate that suits `fps`, if there is a better one.
pub fn match_rate(fps: f64) -> Option<Switched> {
    std::env::var_os("SWAYSOCK")?;
    let out = Command::new("swaymsg").args(["-t", "get_outputs", "-r"]).output().ok()?;
    let (name, current, modes) = output(&serde_json::from_slice(&out.stdout).ok()?)?;
    let Some(to) = best(fps, current, &modes) else {
        eprintln!("[display] {fps:.3} fps: {name} stays at {}", current.arg());
        return None;
    };
    eprintln!("[display] {fps:.3} fps: {name} {} -> {}", current.arg(), to.arg());
    let ok = Command::new("swaymsg").args(["output", &name, "mode", &to.arg()]).output().ok()?;
    if !ok.status.success() {
        eprintln!("[display] mode change refused: {}", String::from_utf8_lossy(&ok.stdout).trim());
        return None;
    }
    Some(Switched { output: name, back: current })
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn m(w: i64, h: i64, r: i64) -> Mode {
        Mode { width: w, height: h, refresh: r }
    }

    // what the Philips TV on the Pi offers
    const TV: [Mode; 7] = [
        m(1280, 720, 60000),
        m(1920, 1080, 60000),
        m(1920, 1080, 59940),
        m(1920, 1080, 50000),
        m(1360, 768, 60015),
        m(1280, 720, 59940),
        m(1280, 720, 50000),
    ];

    #[test]
    fn picks_a_rate_that_shows_every_frame_evenly() {
        let now = m(1280, 720, 60000);
        assert_eq!(best(25.0, now, &TV), Some(m(1280, 720, 50000)));
        assert_eq!(best(50.0, now, &TV), Some(m(1280, 720, 50000)));
        assert_eq!(best(29.97, now, &TV), Some(m(1280, 720, 59940)));
        assert_eq!(best(59.94, now, &TV), Some(m(1280, 720, 59940)));
        // no 24 Hz here: film goes to 59.94, where 3:2 pulldown is steady
        assert_eq!(best(23.976, now, &TV), Some(m(1280, 720, 59940)));
    }

    #[test]
    fn stays_put_when_the_current_rate_is_as_good() {
        let now = m(1280, 720, 60000);
        assert_eq!(best(30.0, now, &TV), None);
        assert_eq!(best(24.0, now, &TV), None, "3:2 at 60 Hz, and nothing better");
        assert_eq!(best(0.0, now, &TV), None, "unknown frame rate");
        assert_eq!(best(25.0, m(1280, 720, 50000), &TV), None);
    }

    #[test]
    fn prefers_the_films_own_rate_when_the_screen_has_it() {
        let modes = [m(1920, 1080, 60000), m(1920, 1080, 23976), m(1920, 1080, 47952), m(1920, 1080, 59940)];
        assert_eq!(best(23.976, m(1920, 1080, 60000), &modes), Some(m(1920, 1080, 23976)));
        assert_eq!(m(1920, 1080, 23976).arg(), "1920x1080@23.976Hz");
    }

    #[test]
    fn reads_swaymsg_outputs() {
        let v = serde_json::json!([
            { "name": "eDP-1", "active": false, "current_mode": { "width": 1, "height": 1, "refresh": 1 }, "modes": [] },
            { "name": "HDMI-A-1", "active": true, "focused": true,
              "current_mode": { "width": 1280, "height": 720, "refresh": 60000 },
              "modes": [{ "width": 1280, "height": 720, "refresh": 50000 }] }
        ]);
        let (name, now, modes) = output(&v).unwrap();
        assert_eq!(name, "HDMI-A-1");
        assert_eq!(now, m(1280, 720, 60000));
        assert_eq!(modes, vec![m(1280, 720, 50000)]);
    }
}
