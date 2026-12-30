//! Updates from the GitHub releases.
//!
//! Shared by Couchfin, which checks once a day and offers the update in Settings → About, and
//! by the `couchfin-update` service, which installs it as root. Couchfin can only start that
//! service (a polkit rule allows exactly that); it can't choose what gets installed: the
//! service always fetches the newest release of this repository itself and checks its SHA-256.

// shared by two binaries, each using part of it
#![allow(dead_code)]

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const REPO: &str = "chengkangzai/couchfin";
pub const UNIT: &str = "couchfin-update.service";

#[derive(Deserialize, Clone, Debug)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub assets: Vec<Asset>,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
}

/// What the service is doing, in `<dir>/status`, for Couchfin to show.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// "working", "done", "current" (nothing newer) or "failed"
    pub state: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub message: String,
}

/// The installed version; COUCHFIN_UPDATE_CURRENT pretends another one (for testing updates).
pub fn current() -> String {
    std::env::var("COUCHFIN_UPDATE_CURRENT")
        .ok()
        .filter(|v| version(v).is_some())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").into())
}

/// Where the service writes its status: COUCHFIN_UPDATE_DIR or /var/lib/couchfin-update.
pub fn dir() -> PathBuf {
    std::env::var_os("COUCHFIN_UPDATE_DIR").map_or_else(|| "/var/lib/couchfin-update".into(), PathBuf::from)
}

pub fn read_status(dir: &Path) -> Option<Status> {
    serde_json::from_str(&std::fs::read_to_string(dir.join("status")).ok()?).ok()
}

/// The status, if the service wrote it at or after `since` (not left over from an earlier run).
pub fn read_status_since(dir: &Path, since: std::time::SystemTime) -> Option<Status> {
    let written = std::fs::metadata(dir.join("status")).ok()?.modified().ok()?;
    // file times can be coarser than SystemTime::now(): allow a second
    (written + std::time::Duration::from_secs(1) >= since).then(|| read_status(dir)).flatten()
}

/// Whether this box has the update service, i.e. whether Update can install by itself.
pub fn installer_present() -> bool {
    ["/etc/systemd/system", "/usr/lib/systemd/system", "/lib/systemd/system"]
        .iter()
        .any(|d| Path::new(d).join(UNIT).exists())
}

/// "v1.2.3" or "1.2.3-beta.1" → (1, 2, 3, pre-release part)
pub fn version(s: &str) -> Option<(u64, u64, u64, String)> {
    let s = s.trim().trim_start_matches('v');
    let (core, pre) = s.split_once('-').unwrap_or((s, ""));
    let mut n = core.split('.').map(|p| p.parse::<u64>().ok());
    let v = (n.next()??, n.next()??, n.next()??, pre.to_string());
    n.next().is_none().then_some(v)
}

/// Whether version `a` is newer than `b`. 1.0.0 is newer than 1.0.0-beta.2.
pub fn newer(a: &str, b: &str) -> bool {
    match (version(a), version(b)) {
        (Some(a), Some(b)) => {
            let core = (a.0, a.1, a.2).cmp(&(b.0, b.1, b.2));
            match core {
                std::cmp::Ordering::Equal => match (a.3.is_empty(), b.3.is_empty()) {
                    (true, false) => true,
                    (false, false) => pre_cmp(&a.3, &b.3).is_gt(),
                    _ => false,
                },
                o => o.is_gt(),
            }
        }
        _ => false,
    }
}

/// Compares pre-release parts the semver way: dot-separated, numbers as numbers
/// (beta.10 after beta.9), a number before a word, and more parts after fewer.
fn pre_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (mut x, mut y) = (a.split('.'), b.split('.'));
    loop {
        let o = match (x.next(), y.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => Ordering::Less,
            (Some(_), None) => Ordering::Greater,
            (Some(p), Some(q)) => match (p.parse::<u64>(), q.parse::<u64>()) {
                (Ok(m), Ok(n)) => m.cmp(&n),
                (Ok(_), Err(_)) => Ordering::Less,
                (Err(_), Ok(_)) => Ordering::Greater,
                (Err(_), Err(_)) => p.cmp(q),
            },
        };
        if o.is_ne() {
            return o;
        }
    }
}

/// Whether a version has a pre-release part ("1.1.0-beta.1").
fn is_pre(v: &str) -> bool {
    version(v).is_some_and(|v| !v.3.is_empty())
}

/// The newest published release that's newer than `current`. Someone on a pre-release (a beta)
/// is offered the next beta too; once on a stable version, only stable versions.
pub fn newest<'a>(releases: &'a [Release], current: &str) -> Option<&'a Release> {
    let stable_only = !is_pre(current);
    releases
        .iter()
        .filter(|r| !r.draft && version(&r.tag_name).is_some() && newer(&r.tag_name, current))
        .filter(|r| !(stable_only && is_pre(&r.tag_name)))
        .reduce(|best, r| if newer(&r.tag_name, &best.tag_name) { r } else { best })
}

/// The release file for this machine: the .deb, or the tarball for hand installs.
pub fn asset_name(version: &str, arch: &str, deb: bool) -> String {
    let v = version.trim_start_matches('v');
    if deb {
        let arch = match arch {
            "aarch64" => "arm64",
            "x86_64" => "amd64",
            a => a,
        };
        format!("couchfin_{v}-1_{arch}.deb")
    } else {
        format!("couchfin-v{v}-linux-{arch}.tar.gz")
    }
}

pub fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(concat!("couchfin/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(600))
        .build()?)
}

pub async fn releases(client: &reqwest::Client) -> Result<Vec<Release>> {
    client
        .get(format!("https://api.github.com/repos/{REPO}/releases?per_page=10"))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .context("couldn't reach GitHub")?
        .error_for_status()?
        .json()
        .await
        .context("GitHub answered something odd")
}

/// The newest version, if it's newer than this one.
pub async fn check() -> Result<Option<String>> {
    let all = releases(&client()?).await?;
    Ok(newest(&all, &current()).map(|r| r.tag_name.trim_start_matches('v').to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(tag: &str, draft: bool) -> Release {
        Release { tag_name: tag.into(), draft, assets: vec![] }
    }

    #[test]
    fn versions_compare_like_semver() {
        assert!(newer("v0.9.0", "0.8.0"));
        assert!(newer("0.10.0", "0.9.9"));
        assert!(newer("1.0.0", "1.0.0-beta.2"));
        assert!(newer("1.0.0-beta.2", "1.0.0-beta.1"));
        assert!(!newer("0.8.0", "0.8.0"));
        assert!(!newer("0.7.0", "0.8.0"));
        assert!(!newer("1.0.0-beta.1", "1.0.0"));
        assert!(!newer("nightly", "0.1.0"));
        assert_eq!(version("v1.2"), None);
    }

    #[test]
    fn pre_release_numbers_compare_as_numbers() {
        assert!(newer("1.0.0-beta.10", "1.0.0-beta.9"));
        assert!(!newer("1.0.0-beta.9", "1.0.0-beta.10"));
        assert!(newer("1.0.0-rc.1", "1.0.0-beta.10"));
        assert!(newer("1.0.0-beta.1", "1.0.0-beta"));
        assert!(newer("1.0.0-beta", "1.0.0-7"));
    }

    #[test]
    fn a_stable_version_is_never_offered_a_pre_release() {
        let all = [rel("v1.1.0-beta.1", false), rel("v1.0.1", false)];
        assert_eq!(newest(&all, "1.0.0").map(|r| r.tag_name.as_str()), Some("v1.0.1"));
        assert!(newest(&[rel("v1.1.0-beta.1", false)], "1.0.1").is_none());
        // a beta tester gets the next beta, or the release
        assert_eq!(newest(&all, "1.1.0-beta.0").map(|r| r.tag_name.as_str()), Some("v1.1.0-beta.1"));
        let all = [rel("v1.1.0-beta.10", false), rel("v1.1.0-beta.9", false)];
        assert_eq!(newest(&all, "1.1.0-beta.2").map(|r| r.tag_name.as_str()), Some("v1.1.0-beta.10"));
    }

    #[test]
    fn the_newest_newer_release_wins_and_drafts_dont_count() {
        let all = [rel("v0.8.0", false), rel("v1.0.0", true), rel("v0.9.0", false), rel("v0.8.5", false)];
        assert_eq!(newest(&all, "0.8.0").map(|r| r.tag_name.as_str()), Some("v0.9.0"));
        assert!(newest(&all, "0.9.0").is_none());
        assert!(newest(&[], "0.1.0").is_none());
    }

    #[test]
    fn asset_names_match_the_release_workflow() {
        assert_eq!(asset_name("v0.9.0", "aarch64", false), "couchfin-v0.9.0-linux-aarch64.tar.gz");
        assert_eq!(asset_name("0.9.0", "aarch64", true), "couchfin_0.9.0-1_arm64.deb");
        assert_eq!(asset_name("0.9.0", "x86_64", true), "couchfin_0.9.0-1_amd64.deb");
    }

    #[test]
    fn status_round_trips() {
        let d = std::env::temp_dir().join(format!("cf-update-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(read_status(&d), None);
        let s = Status { state: "done".into(), version: "0.9.0".into(), message: "ok".into() };
        std::fs::write(d.join("status"), serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(read_status(&d), Some(s));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
