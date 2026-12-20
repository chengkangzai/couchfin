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
//!   couchfin-remote and couchfin-update there, keeping the old ones as <name>.prev.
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

fn main() {
    let dir = update::dir();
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
    let bytes = client.get(&file_url).send().await?.error_for_status()?.bytes().await?;
    std::fs::write(&file, &bytes)?;
    let want = client.get(&sum_url).send().await?.error_for_status()?.text().await?;
    let want = want.split_whitespace().next().unwrap_or_default().to_lowercase();
    let got = sha256(&file)?;
    if want.len() != 64 || got != want {
        bail!("the download doesn't match its checksum; nothing was changed");
    }

    progress(dir, &v, &format!("Installing {v}…"));
    let r = match install {
        Install::Deb => install_deb(&file),
        Install::Local(bin) => install_local(&file, &work, &bin),
    };
    let _ = std::fs::remove_dir_all(&work);
    r?;
    Ok(Some(format!("Couchfin {v} is installed")))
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

/// apt runs in a unit of its own: the package's scripts reload systemd, and nothing they do
/// to this service may take apt down with it halfway through.
fn install_deb(file: &Path) -> Result<()> {
    check(
        Command::new("systemd-run")
            .args(["--wait", "--pipe", "--collect", "--quiet", "--unit=couchfin-update-apt"])
            .args(["--setenv=DEBIAN_FRONTEND=noninteractive", "apt-get", "install", "-y", "--no-install-recommends"])
            .arg(file),
        "apt-get install",
    )
}

fn install_local(tarball: &Path, work: &Path, bin: &Path) -> Result<()> {
    check(Command::new("tar").arg("xzf").arg(tarball).arg("-C").arg(work), "unpacking")?;
    let unpacked = std::fs::read_dir(work)?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.is_dir() && p.join("couchfin").exists())
        .context("the tarball has no couchfin in it")?;
    let mut helper_changed = false;
    for b in ["couchfin", "couchfin-remote", "couchfin-update"] {
        let new = unpacked.join(b);
        if !new.exists() {
            continue;
        }
        let dest = bin.join(b);
        if b == "couchfin-remote" {
            helper_changed = std::fs::read(&new).ok() != std::fs::read(&dest).ok();
        }
        if dest.exists() {
            std::fs::copy(&dest, bin.join(format!("{b}.prev")))?;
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
