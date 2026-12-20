//! Architecture tests for the translations: every sentence the extractor knows is translated in
//! every language, and no English sentence reaches the screen without going through the
//! extractor (`tr`/`trf`/`n_!` in Rust, `@tr` in Slint, `T`/`TF`/`N_` in Lua).

use super::{CATALOGS, parse_po};
use regex::Regex;
use std::path::{Path, PathBuf};

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

/// The msgids of `lang/couchfin.pot` (the header's empty msgid left out).
fn pot_ids() -> Vec<String> {
    let pot = std::fs::read_to_string(Path::new(ROOT).join("lang/couchfin.pot")).unwrap();
    // give every entry a dummy translation, so parse_po keeps it
    let filled = pot.replace("msgstr \"\"", "msgstr \"x\"");
    let mut ids: Vec<String> = parse_po(&filled).into_keys().collect();
    ids.sort();
    ids
}

#[test]
fn every_sentence_is_translated_in_every_language() {
    let ids = pot_ids();
    assert!(ids.len() > 400, "the template has the interface's sentences ({})", ids.len());
    for (locale, po) in CATALOGS {
        let cat = parse_po(po);
        let missing: Vec<&String> = ids.iter().filter(|id| !cat.contains_key(id.as_str())).collect();
        assert!(
            missing.is_empty(),
            "{locale}: {} sentence(s) without a translation (or still fuzzy) in \
             lang/{locale}/LC_MESSAGES/couchfin.po:\n{missing:#?}",
            missing.len()
        );
    }
}

/// English that is shown as it is, on purpose. (file, text, why)
const ALLOWED: &[(&str, &str, &str)] = &[
    ("src/i18n.rs", "Bahasa Melayu", "a language's own name"),
    ("src/main.rs", "Bahasa Melayu", "a language's own name"),
    ("src/main.rs", "Bahasa Indonesia", "a language's own name"),
    ("src/main.rs", "Tiếng Việt", "a language's own name"),
    ("src/player.rs", "Bahasa Melayu", "a language's own name"),
    ("src/player.rs", "Bahasa Indonesia", "a language's own name"),
    ("src/player.rs", "Raspberry Pi", "a product name"),
    ("src/api.rs", "MediaBrowser Client=", "Jellyfin's authorization header"),
    ("src/api.rs", "Who is JellyfinServer?", "Jellyfin's discovery message"),
    ("src/api.rs", "Continue Watching", "a shelf key, translated by shelf_title()"),
    ("src/api.rs", "Latest in {vname}", "a shelf key, translated by shelf_title()"),
    ("src/main.rs", "Latest in ", "a shelf key, translated by shelf_title()"),
    ("src/bluetooth.rs", "No Bluetooth adapter", "BlueZ error text that is matched, not shown"),
    ("src/bluetooth.rs", "Protocol not available", "BlueZ error text that is matched, not shown"),
    ("src/bluetooth.rs", "Page Timeout", "BlueZ error text that is matched, not shown"),
    ("src/bluetooth.rs", "No such file or directory", "BlueZ error text that is matched, not shown"),
    ("src/bluetooth.rs", "Connection refused", "BlueZ error text that is matched, not shown"),
    ("src/main.rs", "Looking for a new version…", "matched against couchfin-update's message"),
    ("src/main.rs", "Downloading {v}…", "matched against couchfin-update's message"),
    ("src/main.rs", "Installing {v}…", "matched against couchfin-update's message"),
    ("src/output.rs", "Bluetooth {mac}", "a brand name and an address"),
    (
        "assets/couchfin.lua",
        r"{\\an5\\pos(%d,%d)\\fs%d\\bord0\\shad0\\1c&H%s&\\b1}Aa",
        "the Aa icon, drawn with ASS tags",
    ),
    ("src/i18n.rs", "Noto Sans CJK SC", "a font's name"),
    ("src/i18n.rs", "Noto Sans CJK TC", "a font's name"),
    ("src/i18n.rs", "Noto Sans CJK JP", "a font's name"),
    ("assets/couchfin.lua", "Noto Sans CJK ", "a font's name"),
    ("src/remote.rs", "Start over", "counted only; the labels are @tr in app.slint"),
];

/// Lines that never reach the screen: logs, panics, assertions, error context.
const NOT_SHOWN: &str =
    r"eprintln!|eprint!|println!|panic!|unreachable!|assert|\.expect\(|context\(|anyhow!|bail!|mp\.msg|\bprint\(";

/// Files whose text is never shown by Couchfin itself.
const SKIP_FILES: &[&str] = &[
    "src/bin/", // couchfin-update (root service; Couchfin translates its status) and couchfin-remote
    "src/i18n/audit.rs",
];

fn files(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            files(&p, ext, out);
        } else if p.extension().is_some_and(|x| x == ext) {
            out.push(p);
        }
    }
}

/// Looks like text a person would read: starts with a capitalised word, and has a second word
/// or a placeholder ("Subtitles {}").
fn sentence(s: &str) -> bool {
    let placeholder = s.contains('{');
    let s = Regex::new(r"\{[^}]*\}").unwrap().replace_all(s, "");
    let mut c = s.trim_start().chars();
    matches!((c.next(), c.next()), (Some(a), Some(b)) if a.is_ascii_uppercase() && b.is_ascii_lowercase())
        && (placeholder || Regex::new(r"[A-Za-z]+\s+[A-Za-z]+").unwrap().is_match(&s))
}

#[test]
fn every_shown_sentence_goes_through_the_translations() {
    let literal = Regex::new(r#""((?:[^"\\]|\\.)*)""#).unwrap();
    let char_quote = Regex::new(r#"'\\?"'"#).unwrap(); // Rust's '"' and '\"'
    let not_shown = Regex::new(NOT_SHOWN).unwrap();
    let tests_mod = Regex::new(r"#\[cfg\(test\)\]\s*mod tests").unwrap();
    let mut kinds: Vec<(PathBuf, Regex, Regex)> = vec![];
    let mut push = |dir: &str, ext: &str, wrap: &str, comment: &str| {
        let mut v = vec![];
        files(&Path::new(ROOT).join(dir), ext, &mut v);
        for p in v {
            kinds.push((p, Regex::new(&format!(r"(?:{wrap})\(\s*$")).unwrap(), Regex::new(comment).unwrap()));
        }
    };
    push("src", "rs", r"\btr|\btrf|\bn_!", r"//[^\n]*");
    push("ui", "slint", r"@tr", r"//[^\n]*");
    push("assets", "lua", r"(?:^|[^A-Za-z0-9_.:])(?:T|TF|N_)", r"--[^\n]*");

    let mut found = vec![];
    for (path, wrapped, comment) in &kinds {
        let rel = path.strip_prefix(ROOT).unwrap().to_string_lossy().replace('\\', "/");
        if SKIP_FILES.iter().any(|s| rel.starts_with(s)) {
            continue;
        }
        let mut text = std::fs::read_to_string(path).unwrap();
        if rel.ends_with(".rs")
            && let Some(m) = tests_mod.find(&text)
        {
            text.truncate(m.start()); // tests' strings are never shown
        }
        // blank out comments and quote characters, keeping offsets (line numbers) intact
        let blank = |re: &Regex, t: &str| re.replace_all(t, |c: &regex::Captures| " ".repeat(c[0].len())).into_owned();
        let text = blank(&char_quote, &blank(comment, &text));
        for m in literal.find_iter(&text) {
            let s = &m.as_str()[1..m.as_str().len() - 1];
            let start = m.start();
            let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
            let line_end = text[m.end()..].find('\n').map_or(text.len(), |i| m.end() + i);
            if !sentence(s)
                || wrapped.is_match(&text[start.saturating_sub(200)..start])
                || not_shown.is_match(&text[line_start..line_end])
                || ALLOWED.iter().any(|(f, t, _)| *f == rel && *t == s)
            {
                continue;
            }
            let line = text[..start].matches('\n').count() + 1;
            found.push(format!("{rel}:{line}: {s:?}"));
        }
    }
    assert!(
        found.is_empty(),
        "English shown without a translation. Wrap it in tr()/trf() (n_!() in a const), @tr() in \
         Slint or T()/TF()/N_() in Lua, run contrib/i18n-extract.py and translate it; or, if it is \
         never shown or must stay English, add it to ALLOWED with the reason:\n{}",
        found.join("\n")
    );
}
