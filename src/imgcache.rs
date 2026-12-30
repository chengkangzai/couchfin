//! Posters and backdrops kept on disk, so pictures appear at once after Couchfin restarts (it
//! restarts every time a kiosk switches back from another app) and the server is asked only for
//! pictures it has not sent before.
//!
//! Only URLs that carry Jellyfin's image `tag` are kept: the tag changes whenever the picture
//! does, so a cached file never goes stale. Files are the server's JPEGs, named by a hash of
//! the URL, in `$XDG_CACHE_HOME/couchfin/images` (usually `~/.cache/couchfin/images`). When the
//! folder grows past `MAX_BYTES`, the least recently shown pictures are removed.

use std::fs;
use std::path::PathBuf;
use std::time::SystemTime;

const MAX_BYTES: u64 = 400 * 1024 * 1024;
const PRUNE_TO: u64 = 300 * 1024 * 1024;

fn dir() -> Option<PathBuf> {
    let base = match std::env::var_os("XDG_CACHE_HOME") {
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => PathBuf::from(std::env::var_os("HOME")?).join(".cache"),
    };
    Some(base.join("couchfin/images"))
}

/// FNV-1a: a stable hash, so file names survive Rust upgrades.
fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

/// Where `url` is cached, if it can be cached (it names a version of the picture).
fn path(url: &str) -> Option<PathBuf> {
    let tag = url.split("tag=").nth(1)?.split('&').next()?;
    if tag.is_empty() {
        return None;
    }
    Some(dir()?.join(format!("{:016x}.jpg", hash(url))))
}

/// The cached picture, if there is one. Marks it as recently used.
pub fn read(url: &str) -> Option<Vec<u8>> {
    let p = path(url)?;
    let bytes = fs::read(&p).ok()?;
    if let Ok(f) = fs::File::options().write(true).open(&p) {
        let _ = f.set_modified(SystemTime::now());
    }
    Some(bytes)
}

pub fn write(url: &str, bytes: &[u8]) {
    let Some(p) = path(url) else { return };
    if let Some(d) = p.parent() {
        let _ = fs::create_dir_all(d);
    }
    // write then rename, so a crash never leaves half a picture behind
    let tmp = p.with_extension("part");
    if fs::write(&tmp, bytes).is_ok() {
        let _ = fs::rename(&tmp, &p);
    }
}

/// Removes a cached picture that turned out to be unreadable.
pub fn forget(url: &str) {
    if let Some(p) = path(url) {
        let _ = fs::remove_file(p);
    }
}

/// Keeps the folder under `MAX_BYTES` by removing the least recently used pictures.
pub fn prune() {
    let Some(d) = dir() else { return };
    let Ok(rd) = fs::read_dir(&d) else { return };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    if total <= MAX_BYTES {
        return;
    }
    files.sort();
    for (_, len, p) in files {
        if total <= PRUNE_TO {
            break;
        }
        if fs::remove_file(&p).is_ok() {
            total -= len;
        }
    }
}

/// Decoded pictures kept in memory, at most `cap`: when full, the one shown longest ago goes.
/// Looking one up counts as showing it (so `get` takes `&self`, for drawing code).
pub struct Lru<V> {
    map: std::collections::HashMap<String, (V, std::cell::Cell<u64>)>,
    tick: std::cell::Cell<u64>,
    cap: usize,
}

impl<V> Lru<V> {
    pub fn new(cap: usize) -> Self {
        Lru { map: Default::default(), tick: Default::default(), cap: cap.max(1) }
    }

    fn now(&self) -> u64 {
        self.tick.set(self.tick.get() + 1);
        self.tick.get()
    }

    pub fn get(&self, k: &str) -> Option<&V> {
        let (v, used) = self.map.get(k)?;
        used.set(self.now());
        Some(v)
    }

    pub fn insert(&mut self, k: String, v: V) {
        if !self.map.contains_key(&k)
            && self.map.len() >= self.cap
            && let Some(oldest) = self.map.iter().min_by_key(|(_, (_, used))| used.get()).map(|(k, _)| k.clone())
        {
            self.map.remove(&oldest);
        }
        let used = std::cell::Cell::new(self.now());
        self.map.insert(k, (v, used));
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.map.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picture_shown_longest_ago_makes_room() {
        let mut c = Lru::new(3);
        for k in ["a", "b", "c"] {
            c.insert(k.into(), k.to_string());
        }
        assert!(c.get("a").is_some()); // a was just shown again: b is now the oldest
        c.insert("d".into(), "d".into());
        assert_eq!(c.len(), 3);
        assert!(c.get("b").is_none());
        assert!(c.get("a").is_some() && c.get("c").is_some() && c.get("d").is_some());
        c.insert("d".into(), "d2".into()); // replacing one evicts nothing
        assert_eq!((c.len(), c.get("d").map(String::as_str)), (3, Some("d2")));
    }

    #[test]
    fn only_tagged_urls_are_cached() {
        assert!(path("http://s/Items/1/Images/Primary?fillWidth=1&tag=abc").is_some());
        assert!(path("http://s/Items/1/Images/Primary?fillWidth=1&tag=").is_none());
        assert!(path("http://s/Items/1/Images/Primary?fillWidth=1").is_none());
    }

    #[test]
    fn stable_names() {
        assert_eq!(hash("a"), 0xaf63dc4c8601ec8c);
    }
}
