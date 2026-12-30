//! couchfin-update: installs the newest Couchfin release, for Settings → About → Update.
//!
//! Runs as root from contrib/couchfin-update.service; contrib/couchfin-update.rules lets the
//! user at the TV start that service and nothing else. It takes no input: it always installs
//! the newest release of the Couchfin repository on GitHub, and only if it's newer than this
//! one, after checking the file against the release's .sha256.
//!
//! - Installed from the .deb (/usr/bin/couchfin belongs to a package): installs the new .deb
//!   with apt, which also restarts couchfin-remote.
//! - Installed by hand in /usr/local/bin: unpacks the release tarball and replaces couchfin,
//!   couchfin-remote and couchfin-update there.
//!
//! Either way the version that was installed before is kept in
//! /var/lib/couchfin-update/previous (its .deb, or its three programs), and
//! `couchfin-update --rollback` puts it back: for an update that won't start, over SSH.
//!
//! Progress goes to /var/lib/couchfin-update/status (see `update::Status`); Couchfin restarts
//! itself once it reads "done".

#[path = "../update.rs"]
mod update;

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;
use update::Status;

enum Install {
    Deb,
    Local(PathBuf),
}

const PROGRAMS: [&str; 3] = ["couchfin", "couchfin-remote", "couchfin-update"];

fn main() {
    let dir = update::dir();
    match std::env::args().nth(1).as_deref() {
        None => {}
        Some("--rollback") => match rollback(&dir) {
            Ok(msg) => {
                println!("couchfin-update: {msg}");
                return;
            }
            Err(e) => {
                eprintln!("couchfin-update: {e:#}");
                std::process::exit(1);
            }
        },
        Some(_) => {
            eprintln!(
                "usage: couchfin-update             install the newest release\n       \
                 couchfin-update --rollback  go back to the version installed before"
            );
            std::process::exit(2);
        }
    }
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
    let mut version = String::new();
    let r = rt.block_on(run(&dir, &mut version));
    let status = match r {
        Ok(Some(msg)) => Status { state: "done".into(), version, message: msg },
        Ok(None) => Status { state: "current".into(), version, message: "Couchfin is up to date".into() },
        Err(e) => Status { state: "failed".into(), version, message: format!("{e:#}") },
    };
    println!("couchfin-update: {}: {}", status.state, status.message);
    write_status(&dir, &status);
    if status.state == "failed" {
        std::process::exit(1);
    }
}

fn write_status(dir: &Path, s: &Status) {
    let _ = std::fs::create_dir_all(dir);
    let tmp = dir.join("status.tmp");
    if std::fs::write(&tmp, serde_json::to_string(s).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(&tmp, dir.join("status"));
    }
}

fn progress(dir: &Path, version: &str, msg: &str) {
    println!("couchfin-update: {msg}");
    write_status(dir, &Status { state: "working".into(), version: version.into(), message: msg.into() });
}

fn how_installed() -> Result<Install> {
    if Path::new("/usr/bin/couchfin").exists()
        && Command::new("dpkg-query").args(["-S", "/usr/bin/couchfin"]).output().is_ok_and(|o| o.status.success())
    {
        return Ok(Install::Deb);
    }
    let local = PathBuf::from("/usr/local/bin");
    if local.join("couchfin").exists() {
        return Ok(Install::Local(local));
    }
    bail!("Couchfin wasn't installed from a release here; update it the way you installed it")
}

/// Ok(Some(message)) when something was installed, Ok(None) when already up to date.
async fn run(dir: &Path, version: &mut String) -> Result<Option<String>> {
    progress(dir, "", "Looking for a new version…");
    let install = how_installed()?;
    let client = update::client()?;
    let all = update::releases(&client).await?;
    let Some(rel) = update::newest(&all, &update::current()) else { return Ok(None) };
    *version = rel.tag_name.trim_start_matches('v').to_string();
    let v = version.clone();

    let name = update::asset_name(&v, std::env::consts::ARCH, matches!(install, Install::Deb));
    let url = |n: &str| {
        rel.assets
            .iter()
            .find(|a| a.name == n)
            .map(|a| a.browser_download_url.clone())
            .with_context(|| format!("{} has no {n}", rel.tag_name))
    };
    let (file_url, sum_url) = (url(&name)?, url(&format!("{name}.sha256"))?);

    progress(dir, &v, &format!("Downloading {v}…"));
    let work = std::env::temp_dir().join(format!("couchfin-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work)?;
    let file = work.join(&name);
    download(&client, &file_url, &sum_url, &file).await?;

    progress(dir, &v, &format!("Installing {v}…"));
    let r = match install {
        Install::Deb => install_deb(&file, dir, &client, &all).await,
        Install::Local(bin) => install_local(&file, &work, &bin, dir),
    };
    let _ = std::fs::remove_dir_all(&work);
    r?;
    Ok(Some(format!("Couchfin {v} is installed")))
}

/// Downloads `url` to `file` and checks it against the .sha256 at `sum_url`.
async fn download(client: &reqwest::Client, url: &str, sum_url: &str, file: &Path) -> Result<()> {
    let bytes = client.get(url).send().await?.error_for_status()?.bytes().await?;
    std::fs::write(file, &bytes)?;
    let want = client.get(sum_url).send().await?.error_for_status()?.text().await?;
    let want = want.split_whitespace().next().unwrap_or_default().to_lowercase();
    let got = sha256(file)?;
    if want.len() != 64 || got != want {
        bail!("the download doesn't match its checksum; nothing was changed");
    }
    Ok(())
}

/// The version to go back to: `<dir>/previous`, filled from `<dir>/previous.new` in one rename
/// once it's complete, so a half-written copy never replaces a good one.
fn keep_previous(dir: &Path, fill: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    let (prev, staged) = (dir.join("previous"), dir.join("previous.new"));
    let _ = std::fs::remove_dir_all(&staged);
    std::fs::create_dir_all(&staged)?;
    fill(&staged)?;
    std::fs::write(staged.join("version"), format!("{}\n", update::current()))?;
    let _ = std::fs::remove_dir_all(&prev);
    std::fs::rename(&staged, &prev)?;
    Ok(())
}

/// Keeps the .deb of the version installed now: the copy kept by the last update, else the one
/// from its GitHub release. Without it the update still goes ahead, with no way back.
async fn keep_previous_deb(dir: &Path, client: &reqwest::Client, all: &[update::Release]) -> Result<()> {
    let cur = update::current();
    let name = update::asset_name(&cur, std::env::consts::ARCH, true);
    if dir.join("previous").join(&name).exists() {
        return Ok(());
    }
    let kept = dir.join("installed").join(&name);
    if kept.exists() {
        return keep_previous(dir, |to| Ok(std::fs::copy(&kept, to.join(&name)).map(drop)?));
    }
    let rel = all
        .iter()
        .find(|r| update::version(&r.tag_name).is_some() && update::version(&r.tag_name) == update::version(&cur))
        .with_context(|| format!("no release {cur} on GitHub"))?;
    let url = |n: &str| {
        rel.assets
            .iter()
            .find(|a| a.name == n)
            .map(|a| a.browser_download_url.clone())
            .with_context(|| format!("{} has no {n}", rel.tag_name))
    };
    let (file_url, sum_url) = (url(&name)?, url(&format!("{name}.sha256"))?);
    let file = std::env::temp_dir().join(format!("couchfin-previous-{}.deb", std::process::id()));
    let r = download(client, &file_url, &sum_url, &file).await;
    let r = r.and_then(|()| keep_previous(dir, |to| Ok(std::fs::copy(&file, to.join(&name)).map(drop)?)));
    let _ = std::fs::remove_file(&file);
    r
}

/// `couchfin-update --rollback`: installs the version kept in `<dir>/previous`.
fn rollback(dir: &Path) -> Result<String> {
    let prev = dir.join("previous");
    let version = std::fs::read_to_string(prev.join("version"))
        .map(|v| v.trim().to_string())
        .map_err(|_| anyhow::anyhow!("there is no earlier version kept here to go back to"))?;
    match how_installed()? {
        Install::Deb => {
            let deb = std::fs::read_dir(&prev)?
                .flatten()
                .map(|e| e.path())
                .find(|p| p.extension().is_some_and(|x| x == "deb"))
                .context("the earlier version kept here isn't a .deb")?;
            println!("couchfin-update: installing {}…", deb.display());
            apt_install(&deb, true)?;
        }
        Install::Local(bin) => {
            if !prev.join("couchfin").exists() {
                bail!("the earlier version kept here isn't a hand install's programs");
            }
            replace_programs(&prev, &bin)?;
        }
    }
    Ok(format!("Couchfin {version} is back; restart Couchfin (or the box) to use it"))
}

fn sha256(file: &Path) -> Result<String> {
    let out = Command::new("sha256sum").arg(file).output().context("sha256sum")?;
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text.split_whitespace().next().unwrap_or_default().to_lowercase())
}

fn check(cmd: &mut Command, what: &str) -> Result<()> {
    let out = cmd.output().with_context(|| what.to_string())?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("{what} failed: {}", err.lines().last().unwrap_or("").trim());
    }
    Ok(())
}

async fn install_deb(file: &Path, dir: &Path, client: &reqwest::Client, all: &[update::Release]) -> Result<()> {
    if let Err(e) = keep_previous_deb(dir, client, all).await {
        println!("couchfin-update: can't keep this version to go back to: {e:#}");
    }
    apt_install(file, false)?;
    // kept, so the next update has this version to go back to without downloading it
    let installed = dir.join("installed");
    let _ = std::fs::remove_dir_all(&installed);
    if let Some(name) = file.file_name() {
        let _ = std::fs::create_dir_all(&installed).and_then(|()| std::fs::copy(file, installed.join(name)));
    }
    Ok(())
}

/// apt runs in a unit of its own: the package's scripts reload systemd, and nothing they do
/// to this service may take apt down with it halfway through. It waits up to two minutes for
/// another apt (unattended-upgrades) to finish.
fn apt_install(file: &Path, downgrade: bool) -> Result<()> {
    let mut cmd = Command::new("systemd-run");
    cmd.args(["--wait", "--pipe", "--collect", "--quiet", "--unit=couchfin-update-apt"])
        .args(["--setenv=DEBIAN_FRONTEND=noninteractive", "apt-get", "-o", "DPkg::Lock::Timeout=120"])
        .args(["install", "-y", "--no-install-recommends"]);
    if downgrade {
        cmd.arg("--allow-downgrades");
    }
    check(cmd.arg(file), "apt-get install")
}

fn install_local(tarball: &Path, work: &Path, bin: &Path, dir: &Path) -> Result<()> {
    check(Command::new("tar").arg("xzf").arg(tarball).arg("-C").arg(work), "unpacking")?;
    let unpacked = std::fs::read_dir(work)?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.is_dir() && p.join("couchfin").exists())
        .context("the tarball has no couchfin in it")?;
    keep_previous(dir, |to| {
        for b in PROGRAMS {
            if bin.join(b).exists() {
                std::fs::copy(bin.join(b), to.join(b))?;
            }
        }
        Ok(())
    })?;
    replace_programs(&unpacked, bin)
}

/// Copies the programs found in `from` into `bin`, and restarts couchfin-remote if it changed.
fn replace_programs(from: &Path, bin: &Path) -> Result<()> {
    let mut helper_changed = false;
    for b in PROGRAMS {
        let new = from.join(b);
        if !new.exists() {
            continue;
        }
        let dest = bin.join(b);
        if b == "couchfin-remote" {
            helper_changed = std::fs::read(&new).ok() != std::fs::read(&dest).ok();
        }
        // copy next to it, then rename: a running binary can't be overwritten in place
        let tmp = bin.join(format!("{b}.new"));
        std::fs::copy(&new, &tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
        }
        std::fs::rename(&tmp, &dest)?;
    }
    if helper_changed
        && Command::new("systemctl")
            .args(["is-active", "--quiet", "couchfin-remote"])
            .status()
            .is_ok_and(|s| s.success())
    {
        let _ = Command::new("systemctl").args(["restart", "couchfin-remote"]).status();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_previous_replaces_the_old_copy_whole() {
        let dir = std::env::temp_dir().join(format!("cf-update-prev-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        keep_previous(&dir, |to| Ok(std::fs::write(to.join("couchfin"), "old")?)).unwrap();
        keep_previous(&dir, |to| Ok(std::fs::write(to.join("couchfin_1.0.0-1_arm64.deb"), "deb")?)).unwrap();
        let prev = dir.join("previous");
        assert!(!prev.join("couchfin").exists());
        assert!(prev.join("couchfin_1.0.0-1_arm64.deb").exists());
        assert_eq!(std::fs::read_to_string(prev.join("version")).unwrap().trim(), update::current());
        // a copy that fails halfway leaves the kept one alone
        assert!(keep_previous(&dir, |_| anyhow::bail!("disk full")).is_err());
        assert!(prev.join("couchfin_1.0.0-1_arm64.deb").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
