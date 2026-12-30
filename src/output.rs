//! Settings → Sound → Sound output: the 3.5 mm jack, the TV over HDMI, a USB sound card or
//! headset, another sound card, or a Bluetooth speaker.
//!
//! Choosing where sound goes is the operating system's job, and it differs from box to box,
//! so Couchfin only shows the choice when a small helper on the box offers it. The helper for
//! a Raspberry Pi OS / Debian TV box is contrib/raspberry-pi/bluetooth/tv-audio-follow. With
//! PipeWire it makes the chosen speaker PipeWire's default, and every app's sound moves there
//! at once; with plain ALSA it rewrites /etc/asound.conf, which Couchfin follows by reopening
//! its own sound (other apps when they next open theirs). It keeps three files in one folder
//! (default /var/lib/tv-audio, or $COUCHFIN_AUDIO_DIR):
//!
//!   outputs  what can play now, one "id<TAB>label" per line (written by the helper)
//!   current  the id sound goes to now (written by the helper)
//!   choice   "auto" or an id (written here; the helper follows it within a couple of seconds)
//!
//! Without that folder (a desktop, say) the row isn't shown: there the desktop's own sound
//! settings decide, and a Bluetooth speaker is used as soon as it connects.

use crate::i18n::{tr, trf};
use std::path::{Path, PathBuf};

pub const AUTO: &str = "auto";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outputs {
    /// (id, label), in the helper's order
    pub list: Vec<(String, String)>,
    pub current: String,
    pub choice: String,
}

impl Outputs {
    pub fn label(&self, id: &str) -> Option<&str> {
        self.list.iter().find(|o| o.0 == id).map(|o| o.1.as_str())
    }

    /// The choices offered: Automatic first, then every output that can play now. The chosen
    /// output stays on the list while it can't play (a speaker that's off), so it's clear
    /// what was picked.
    pub fn options(&self) -> Vec<(String, String)> {
        let mut o = vec![(AUTO.to_string(), tr("Automatic: the speaker or headphones connected last").to_string())];
        o.extend(self.list.iter().cloned());
        if self.choice != AUTO && self.label(&self.choice).is_none() && !self.choice.is_empty() {
            o.push((self.choice.clone(), trf("{output} (not connected)", &[("output", &pretty_id(&self.choice))])));
        }
        o
    }

    /// What Settings shows next to "Sound output".
    pub fn value(&self) -> String {
        let now = self.label(&self.current).unwrap_or(tr("Nothing"));
        if self.choice == AUTO || self.choice.is_empty() {
            trf("Automatic · {output}", &[("output", now)])
        } else {
            now.to_string()
        }
    }
}

/// An id the helper no longer lists, readable enough: "bt:AA:BB:…" → "Bluetooth AA:BB:…".
fn pretty_id(id: &str) -> String {
    match id.split_once(':') {
        Some(("bt", mac)) => format!("Bluetooth {mac}"),
        Some(("hdmi", card)) => format!("HDMI {card}"),
        Some(("usb", card)) => format!("USB {card}"),
        Some(("card", card)) => card.to_string(),
        _ => id.to_string(),
    }
}

/// What the audio delay is kept under: the output playing now, or "default" on a box without
/// the helper. Each output has its own (a Bluetooth speaker plays later than the jack).
pub fn delay_key(o: Option<&Outputs>) -> String {
    o.map(|o| o.current.clone()).filter(|c| !c.is_empty()).unwrap_or_else(|| "default".into())
}

pub fn dir() -> PathBuf {
    std::env::var_os("COUCHFIN_AUDIO_DIR").map_or_else(|| "/var/lib/tv-audio".into(), Into::into)
}

/// The names the helper (tv-audio-follow) gives by default, in English.
const JACK: &str = n_!("Speakers (3.5 mm jack)");
const HDMI: &str = n_!("TV over HDMI");
const HDMI_NAMED: &str = n_!("TV over HDMI ({name})");

/// The helper writes its default names in English; show those in the interface's language.
/// (A name set in the helper's config, or a speaker's own name, stays as it is.)
fn translate(id: &str, label: &str) -> String {
    if id == "jack" && label == JACK {
        return tr(JACK).to_string();
    }
    if id.starts_with("hdmi:") {
        if label == HDMI {
            return tr(HDMI).to_string();
        }
        if let Some(name) =
            label.strip_prefix(HDMI).and_then(|r| r.strip_prefix(" (")).and_then(|r| r.strip_suffix(')'))
        {
            return trf(HDMI_NAMED, &[("name", name)]);
        }
    }
    label.to_string()
}

pub fn parse(outputs: &str, current: &str, choice: &str) -> Outputs {
    Outputs {
        list: outputs
            .lines()
            .filter_map(|l| l.split_once('\t'))
            .filter(|(id, label)| !id.trim().is_empty() && !label.trim().is_empty())
            .map(|(id, label)| (id.trim().to_string(), translate(id.trim(), label.trim())))
            .collect(),
        current: current.trim().to_string(),
        choice: match choice.trim() {
            "" => AUTO.to_string(),
            c => c.to_string(),
        },
    }
}

/// What the helper offers now; None when there is no helper (or it offers nothing).
pub fn read(d: &Path) -> Option<Outputs> {
    let outputs = std::fs::read_to_string(d.join("outputs")).ok()?;
    let rd = |f: &str| std::fs::read_to_string(d.join(f)).unwrap_or_default();
    let o = parse(&outputs, &rd("current"), &rd("choice"));
    (!o.list.is_empty()).then_some(o)
}

/// The id sound goes to now, as the helper last wrote it ("" without the helper).
pub fn current(d: &Path) -> String {
    std::fs::read_to_string(d.join("current")).map(|s| s.trim().to_string()).unwrap_or_default()
}

/// Whether the sound server moves playing sound to a new output by itself (the helper runs
/// with PipeWire): then nothing needs reopening when the output changes.
pub fn moves_itself(d: &Path) -> bool {
    std::fs::read_to_string(d.join("backend")).is_ok_and(|s| s.trim() == "pipewire")
}

/// Settings → Bluetooth → Turn off idle speakers: minutes a Bluetooth speaker may play
/// nothing before the helper disconnects it, so it can switch itself off (0 = never).
pub fn bt_sleep(d: &Path) -> u32 {
    std::fs::read_to_string(d.join("bt-sleep")).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

pub fn set_bt_sleep(d: &Path, mins: u32) -> std::io::Result<()> {
    let tmp = d.join(format!(".bt-sleep.{}", std::process::id()));
    std::fs::write(&tmp, format!("{mins}\n"))?;
    std::fs::rename(&tmp, d.join("bt-sleep")).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// The output the helper last disconnected for playing nothing ("bt:<address>").
pub fn slept(d: &Path) -> String {
    std::fs::read_to_string(d.join("slept")).map(|s| s.trim().to_string()).unwrap_or_default()
}

/// Asks the helper for another output. Written whole and renamed into place, so the helper
/// never reads half a line.
pub fn choose(d: &Path, id: &str) -> std::io::Result<()> {
    if id.is_empty() || id.contains(['\n', '/']) {
        return Err(std::io::Error::other("not an output"));
    }
    let tmp = d.join(format!(".choice.{}", std::process::id()));
    std::fs::write(&tmp, format!("{id}\n"))?;
    std::fs::rename(&tmp, d.join("choice")).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "jack\tSpeakers (3.5 mm jack)\nhdmi:vc4hdmi0\tTV over HDMI (24PHA4100S/98)\n";

    #[test]
    fn the_helpers_default_names_are_translated() {
        crate::i18n::set_language("ja");
        let o = parse(LIST, "jack", "jack");
        assert_ne!(o.list[0].1, "Speakers (3.5 mm jack)");
        assert!(o.list[1].1.contains("24PHA4100S/98"), "{:?}", o.list[1]);
        assert!(!o.list[1].1.starts_with("TV over HDMI"), "{:?}", o.list[1]);
        let own = parse("bt:AA\tLogitech X50\n", "bt:AA", "auto");
        assert_eq!(own.list[0].1, "Logitech X50", "a speaker's own name stays");
        crate::i18n::set_language("en");
    }

    #[test]
    fn pipewire_moves_the_sound_itself() {
        let d = std::env::temp_dir().join(format!("cf-backend-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert!(!moves_itself(&d), "an older helper writes no backend");
        std::fs::write(d.join("backend"), "alsa\n").unwrap();
        assert!(!moves_itself(&d));
        std::fs::write(d.join("backend"), "pipewire\n").unwrap();
        assert!(moves_itself(&d));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn reads_the_helpers_files() {
        let o = parse(LIST, "jack\n", "auto\n");
        assert_eq!(o.list.len(), 2);
        assert_eq!(o.value(), "Automatic · Speakers (3.5 mm jack)");
        assert_eq!(o.options()[0].0, AUTO);
        assert_eq!(o.options().len(), 3);
    }

    #[test]
    fn a_chosen_output_shows_its_name_and_stays_listed_while_it_cant_play() {
        let o = parse(LIST, "hdmi:vc4hdmi0", "hdmi:vc4hdmi0");
        assert_eq!(o.value(), "TV over HDMI (24PHA4100S/98)");
        let o = parse(LIST, "jack", "bt:00:11:22:33:44:55");
        assert_eq!(o.value(), "Speakers (3.5 mm jack)");
        assert_eq!(o.options().last().unwrap().1, "Bluetooth 00:11:22:33:44:55 (not connected)");
    }

    #[test]
    fn an_empty_choice_means_automatic_and_junk_lines_are_skipped() {
        let o = parse("jack\tJack\nnonsense\n\t\n", "jack", "");
        assert_eq!(o.choice, AUTO);
        assert_eq!(o.list, vec![("jack".to_string(), "Jack".to_string())]);
    }

    #[test]
    fn choosing_writes_the_choice_file() {
        let d = std::env::temp_dir().join(format!("couchfin-out-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(read(&d), None, "no helper, no setting");
        std::fs::write(d.join("outputs"), LIST).unwrap();
        choose(&d, "hdmi:vc4hdmi0").unwrap();
        assert_eq!(read(&d).unwrap().choice, "hdmi:vc4hdmi0");
        assert!(choose(&d, "../etc").is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
