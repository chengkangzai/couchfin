//! The interface in other languages. Translations are gettext `.po` files in
//! `lang/<locale>/LC_MESSAGES/couchfin.po`: Slint reads them for its own `@tr()` strings (bundled
//! at build time), and `tr()` reads the same files for strings made in Rust, so each sentence is
//! translated once. Strings without a translation stay in English.

/// Marks English kept in a table (a const) that is translated later with `tr()`, so the string
/// extractor (contrib/i18n-extract.py) finds it. Does nothing at run time.
macro_rules! n_ {
    ($s:literal) => {
        $s
    };
}

use std::collections::HashMap;
use std::sync::OnceLock;

/// The interface languages: (config value, locale folder, name in that language).
pub const LANGUAGES: [(&str, &str, &str); 6] = [
    ("en", "en", "English"),
    ("fr", "fr", "Français"),
    ("zh-Hans", "zh_CN", "简体中文"),
    ("zh-Hant", "zh_TW", "繁體中文"),
    ("ms", "ms", "Bahasa Melayu"),
    ("ja", "ja", "日本語"),
];

const CATALOGS: [(&str, &str); 5] = [
    ("fr", include_str!("../lang/fr/LC_MESSAGES/couchfin.po")),
    ("zh_CN", include_str!("../lang/zh_CN/LC_MESSAGES/couchfin.po")),
    ("zh_TW", include_str!("../lang/zh_TW/LC_MESSAGES/couchfin.po")),
    ("ms", include_str!("../lang/ms/LC_MESSAGES/couchfin.po")),
    ("ja", include_str!("../lang/ja/LC_MESSAGES/couchfin.po")),
];

type Catalog = HashMap<&'static str, &'static str>;

// The whole program shares one language; each test thread has its own, so a test that switches
// language can't change what another test reads.
#[cfg(not(test))]
static CURRENT: std::sync::RwLock<Option<&'static Catalog>> = std::sync::RwLock::new(None);
#[cfg(test)]
thread_local! {
    static CURRENT_T: std::cell::Cell<Option<&'static Catalog>> = const { std::cell::Cell::new(None) };
}

fn current() -> Option<&'static Catalog> {
    #[cfg(not(test))]
    return *CURRENT.read().unwrap();
    #[cfg(test)]
    return CURRENT_T.with(|c| c.get());
}
static LOADED: OnceLock<HashMap<&'static str, &'static Catalog>> = OnceLock::new();

/// Reads a `.po` file's translated entries (msgid → msgstr); untranslated and fuzzy ones are left
/// out, so their English shows.
pub fn parse_po(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let (mut id, mut s, mut fuzzy) = (String::new(), None::<String>, false);
    let mut in_id = false; // a "…" line continues the msgid (else the msgstr)
    let mut flush = |id: &mut String, s: &mut Option<String>, fuzzy: &mut bool| {
        if let Some(t) = s.take()
            && !id.is_empty()
            && !t.is_empty()
            && !*fuzzy
        {
            out.insert(std::mem::take(id), t);
        }
        id.clear();
        *fuzzy = false;
    };
    for line in text.lines().map(str::trim) {
        if line.starts_with('#') || line.is_empty() {
            // an entry ends at its comments' successor or a blank line
            if s.is_some() {
                flush(&mut id, &mut s, &mut fuzzy);
            }
            if line.starts_with("#,") && line.contains("fuzzy") {
                fuzzy = true;
            }
        } else if let Some(rest) = line.strip_prefix("msgid ") {
            if s.is_some() {
                flush(&mut id, &mut s, &mut fuzzy);
            }
            id = unquote(rest);
            in_id = true;
        } else if let Some(rest) = line.strip_prefix("msgstr ") {
            s = Some(unquote(rest));
            in_id = false;
        } else if line.starts_with('"') {
            let more = unquote(line);
            match (&mut s, in_id) {
                (_, true) => id.push_str(&more),
                (Some(s), false) => s.push_str(&more),
                _ => {}
            }
        }
    }
    flush(&mut id, &mut s, &mut fuzzy);
    out
}

/// `"a \"b\"\n"` → `a "b"` + newline
fn unquote(q: &str) -> String {
    let q = q.trim();
    let q = q.strip_prefix('"').and_then(|q| q.strip_suffix('"')).unwrap_or(q);
    let mut out = String::with_capacity(q.len());
    let mut chars = q.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(o) => out.push(o),
            None => {}
        }
    }
    out
}

fn loaded() -> &'static HashMap<&'static str, &'static Catalog> {
    LOADED.get_or_init(|| {
        CATALOGS
            .iter()
            .map(|(locale, text)| {
                // kept for the whole run, so tr() can hand out &'static str
                let cat: Catalog = parse_po(text)
                    .into_iter()
                    .map(|(k, v)| (&*Box::leak(k.into_boxed_str()), &*Box::leak(v.into_boxed_str())))
                    .collect();
                (*locale, &*Box::leak(Box::new(cat)))
            })
            .collect()
    })
}

/// The interface language from a config value ("zh-Hant") or, when that is empty, the system's
/// locale (LANG=zh_TW.UTF-8); English if neither is one of LANGUAGES.
pub fn resolve(setting: &str, env_lang: &str) -> &'static str {
    let pick = |v: &str| -> Option<&'static str> {
        let v = v.split(['.', '@']).next().unwrap_or("").replace('_', "-").to_lowercase();
        if v.is_empty() {
            return None;
        }
        if let Some(l) = LANGUAGES.iter().find(|l| l.0.to_lowercase() == v) {
            return Some(l.0);
        }
        Some(match v.as_str() {
            "zh-cn" | "zh-sg" | "zh-hans-cn" | "zh" => "zh-Hans",
            "zh-tw" | "zh-hk" | "zh-mo" | "zh-hant-tw" => "zh-Hant",
            _ if v.starts_with("fr") => "fr",
            _ if v.starts_with("ms") => "ms",
            _ if v.starts_with("ja") => "ja",
            _ if v.starts_with("en") => "en",
            _ => return None,
        })
    };
    pick(setting).or_else(|| pick(env_lang)).unwrap_or("en")
}

/// The locale folder for a language ("zh-Hant" → "zh_TW").
pub fn locale(lang: &str) -> &'static str {
    LANGUAGES.iter().find(|l| l.0 == lang).map_or("en", |l| l.1)
}

/// Switches Rust strings (and, with the UI, Slint's) to `lang`, one of LANGUAGES' values.
pub fn set_language(lang: &str) {
    let cat = loaded().get(locale(lang)).copied();
    #[cfg(not(test))]
    {
        *CURRENT.write().unwrap() = cat;
    }
    #[cfg(test)]
    CURRENT_T.with(|c| c.set(cat));
}

/// The font family for an interface language. Chinese and Japanese share most characters but
/// draw many of them differently, and a font chosen glyph by glyph doesn't know which language
/// it is drawing; "" keeps the system's default.
pub fn font(lang: &str) -> &'static str {
    match lang {
        "zh-Hans" => "Noto Sans CJK SC",
        "zh-Hant" => "Noto Sans CJK TC",
        "ja" => "Noto Sans CJK JP",
        _ => "",
    }
}

static FONT: std::sync::RwLock<&'static str> = std::sync::RwLock::new("");

/// The interface's font family (see `font`), for the player's control bar.
pub fn current_font() -> &'static str {
    *FONT.read().unwrap()
}

pub fn set_font(lang: &str) {
    *FONT.write().unwrap() = font(lang);
}

/// Switches Slint's own `@tr()` strings to `lang`.
pub fn select_slint(lang: &str) {
    let loc = locale(lang);
    if let Err(e) = slint::select_bundled_translation(if loc == "en" { "" } else { loc }) {
        eprintln!("[i18n] {loc}: {e}");
    }
}

/// The sentence in the interface language (English if it has no translation).
pub fn tr(s: &'static str) -> &'static str {
    match current() {
        Some(cat) => cat.get(s).copied().unwrap_or(s),
        None => s,
    }
}

/// `tr()` with `{name}` placeholders filled in: `trf("{n} downloads", &[("n", "12")])`.
pub fn trf(s: &'static str, args: &[(&str, &str)]) -> String {
    let mut out = tr(s).to_string();
    for (k, v) in args {
        out = out.replace(&format!("{{{k}}}"), v);
    }
    out
}

/// Every translation of the current language (English → it), as JSON for the player's control
/// bar; empty in English.
pub fn all() -> serde_json::Value {
    let map: serde_json::Map<String, serde_json::Value> = match current() {
        Some(cat) => cat.iter().map(|(k, v)| (k.to_string(), serde_json::Value::from(*v))).collect(),
        None => Default::default(),
    };
    serde_json::Value::Object(map)
}

#[cfg(test)]
mod audit;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_cjk_language_has_its_own_font() {
        assert_eq!(font("zh-Hans"), "Noto Sans CJK SC");
        assert_eq!(font("zh-Hant"), "Noto Sans CJK TC");
        assert_eq!(font("ja"), "Noto Sans CJK JP");
        assert_eq!(font("ms"), "", "the system's default");
        assert_eq!(font("fr"), "", "latin letters, the system's default");
        assert_eq!(font("en"), "");
    }

    #[test]
    fn reads_po_files() {
        let po = r#"
msgid ""
msgstr ""
"Content-Type: text/plain; charset=UTF-8\n"

#: src/main.rs
msgid "Settings"
msgstr "设置"

msgid ""
"Two lines, "
"one sentence"
msgstr "两行，"
"一句"

#, fuzzy
msgid "Search"
msgstr "搜索?"

msgid "Untranslated"
msgstr ""

msgid "Say \"hi\"\n"
msgstr "说“嗨”\n"
"#;
        let m = parse_po(po);
        assert_eq!(m.get("Settings").map(String::as_str), Some("设置"));
        assert_eq!(m.get("Two lines, one sentence").map(String::as_str), Some("两行，一句"));
        assert!(!m.contains_key("Search"), "fuzzy is not trusted");
        assert!(!m.contains_key("Untranslated"));
        assert!(!m.contains_key(""), "the header");
        assert_eq!(m.get("Say \"hi\"\n").map(String::as_str), Some("说“嗨”\n"));
    }

    #[test]
    fn picks_the_language_from_the_setting_then_the_system() {
        assert_eq!(resolve("zh-Hant", "en_US.UTF-8"), "zh-Hant");
        assert_eq!(resolve("", "zh_TW.UTF-8"), "zh-Hant");
        assert_eq!(resolve("", "zh_CN.UTF-8"), "zh-Hans");
        assert_eq!(resolve("", "ms_MY.UTF-8"), "ms");
        assert_eq!(resolve("", "ja_JP.UTF-8"), "ja");
        assert_eq!(resolve("", "fr_FR.UTF-8"), "fr");
        assert_eq!(resolve("", "de_DE.UTF-8"), "en");
        assert_eq!(resolve("", "C.UTF-8"), "en");
        assert_eq!(resolve("en", "ja_JP.UTF-8"), "en");
        assert_eq!(locale("zh-Hans"), "zh_CN");
    }

    #[test]
    fn every_catalog_parses_and_keeps_placeholders() {
        for (loc, text) in CATALOGS {
            for (id, t) in parse_po(text) {
                for p in id.match_indices('{').map(|(i, _)| &id[i..=id[i..].find('}').unwrap() + i]) {
                    assert!(t.contains(p), "{loc}: {id:?} lost {p} in {t:?}");
                }
            }
        }
    }
}
