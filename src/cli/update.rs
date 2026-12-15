use crate::cli::daemon::{start_daemon_background, wait_for_daemon_permissions};
use anyhow::{anyhow, Context, Result};
use capy::bridge::MacOSCaptureProvider;
use capy::config::CapyPaths;
use capy::daemon::{read_running_pid, request_daemon_stop, StartupPermissionMode};
use capy::ui::Theme;
use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;

const REPO: &str = "tajpure/Capy";
const TARGET: &str = "aarch64-apple-darwin";
const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const CACHE_TTL_SECS: i64 = 24 * 3600;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct VersionCache {
    checked_at: i64,
    latest: String,
}

fn cache_path(data_dir: &Path) -> PathBuf {
    data_dir.join(".latest-version.json")
}

/// Compare two semver strings (`"0.2.0"` or `"v0.2.0"`). Returns `true` if `candidate > current`.
pub(crate) fn is_newer_version(current: &str, candidate: &str) -> bool {
    let parse = |s: &str| -> Option<(u64, u64, u64)> {
        let clean = s.trim().trim_start_matches('v').split('-').next()?;
        let mut parts = clean.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts.next().unwrap_or("0").parse().ok()?;
        Some((major, minor, patch))
    };
    match (parse(current), parse(candidate)) {
        (Some(c), Some(n)) => n > c,
        _ => false,
    }
}

/// Non-blocking cached update hint for `capy status`. Never blocks on network I/O.
pub(crate) fn cached_update_hint(data_dir: &Path) -> Option<String> {
    let path = cache_path(data_dir);
    let raw = fs::read_to_string(&path).ok()?;
    let cache: VersionCache = serde_json::from_str(&raw).ok()?;
    if Local::now().timestamp().saturating_sub(cache.checked_at) > CACHE_TTL_SECS * 7 {
        return None;
    }
    if is_newer_version(CURRENT_VERSION, &cache.latest) {
        Some(cache.latest)
    } else {
        None
    }
}

fn write_version_cache(data_dir: &Path, latest: &str) {
    if !data_dir.is_dir() {
        return;
    }
    let payload = VersionCache {
        checked_at: Local::now().timestamp(),
        latest: latest.trim_start_matches('v').to_string(),
    };
    if let Ok(text) = serde_json::to_string(&payload) {
        let _ = fs::write(cache_path(data_dir), text);
    }
}

fn detect_homebrew_install(exe: &Path) -> bool {
    let s = exe.to_string_lossy();
    s.contains("/opt/homebrew/") || s.contains("/usr/local/Cellar/") || s.contains("/Homebrew/")
}

fn fetch_latest_tag() -> Result<String> {
    let out = Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            "8",
            "-o",
            "/dev/null",
            "-w",
            "%{url_effective}",
            &format!("https://github.com/{REPO}/releases/latest"),
        ])
        .output()
        .context("Failed to execute `curl` to check latest Capy release")?;
    if !out.status.success() {
        return Err(anyhow!(
            "Could not reach GitHub releases (curl exited with {})",
            out.status
        ));
    }
    let effective = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let tag = effective
        .rsplit("/releases/tag/")
        .next()
        .filter(|t| *t != effective && !t.is_empty())
        .map(|t| t.split(['?', '#']).next().unwrap_or(t).to_string())
        .ok_or_else(|| anyhow!("Could not parse latest release tag from '{effective}'"))?;
    Ok(tag)
}

fn verify_sha256(archive: &Path, sha_file: &Path) -> Result<()> {
    let expected = fs::read_to_string(sha_file)
        .with_context(|| format!("Failed to read {}", sha_file.display()))?
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    anyhow::ensure!(!expected.is_empty(), "Empty SHA256 checksum file");

    let out = Command::new("shasum")
        .args(["-a", "256"])
        .arg(archive)
        .output()
        .context("Failed to run `shasum -a 256`")?;
    anyhow::ensure!(out.status.success(), "`shasum -a 256` failed");
    let actual = String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    anyhow::ensure!(
        expected == actual,
        "SHA256 checksum mismatch (expected {expected}, got {actual})"
    );
    Ok(())
}

fn atomic_replace_binary(src: &Path, dst: &Path) -> Result<()> {
    let staged = dst.with_extension("update.tmp");
    fs::copy(src, &staged).with_context(|| format!("Failed to stage {}", dst.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&staged, fs::Permissions::from_mode(0o755))?;
    }
    fs::rename(&staged, dst)
        .with_context(|| format!("Failed to atomically replace {}", dst.display()))?;
    Ok(())
}

pub(super) fn cmd_update(
    paths: &CapyPaths,
    custom_cfg: Option<&Path>,
    custom_data: Option<&Path>,
    check_only: bool,
    as_json: bool,
) -> Result<()> {
    let ui = Theme::detect();
    let current_exe = std::env::current_exe().context("Cannot resolve current `capy` binary")?;
    let install_dir = current_exe
        .parent()
        .ok_or_else(|| anyhow!("Cannot determine install directory"))?;

    let latest_tag = fetch_latest_tag()?;
    let latest_ver = latest_tag.trim_start_matches('v').to_string();
    write_version_cache(&paths.data_dir, &latest_ver);
    let has_update = is_newer_version(CURRENT_VERSION, &latest_ver);
    let homebrew = detect_homebrew_install(&current_exe);

    if check_only || !has_update {
        if as_json {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "current_version": CURRENT_VERSION,
                    "latest_version": latest_ver,
                    "update_available": has_update,
                    "homebrew_managed": homebrew,
                    "updated": false,
                }))?
            );
            return Ok(());
        }
        if has_update {
            println!(
                "{}  New Capy release available: {} → {}",
                ui.amber("!"),
                ui.dim(CURRENT_VERSION),
                ui.bold(&latest_ver)
            );
            if homebrew {
                println!("   Run: {}", ui.bold("brew upgrade capy"));
            } else {
                println!("   Run: {}", ui.bold("capy update"));
            }
        } else {
            println!(
                "{}  Capy is up to date ({})",
                ui.green("✓"),
                ui.bold(CURRENT_VERSION)
            );
        }
        return Ok(());
    }

    if homebrew {
        if as_json {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "current_version": CURRENT_VERSION,
                    "latest_version": latest_ver,
                    "update_available": true,
                    "homebrew_managed": true,
                    "updated": false,
                    "hint": "Run `brew upgrade capy` to upgrade a Homebrew-managed installation.",
                }))?
            );
            return Ok(());
        }
        println!(
            "{}  Capy {} is available, and this binary is managed by Homebrew.",
            ui.amber("!"),
            ui.bold(&latest_ver)
        );
        println!("   Run: {}", ui.bold("brew upgrade capy"));
        return Ok(());
    }

    if !as_json {
        println!(
            "Updating Capy {} → {} ...",
            ui.dim(CURRENT_VERSION),
            ui.bold(&latest_ver)
        );
    }

    let tmp_dir = std::env::temp_dir().join(format!(
        "capy-update-{}-{}",
        std::process::id(),
        Local::now().timestamp()
    ));
    fs::create_dir_all(&tmp_dir)?;
    struct TempGuard(PathBuf);
    impl Drop for TempGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _guard = TempGuard(tmp_dir.clone());

    let archive_name = format!("capy-{latest_tag}-{TARGET}.tar.gz");
    let base_url = format!("https://github.com/{REPO}/releases/download/{latest_tag}");
    let archive_path = tmp_dir.join(&archive_name);
    let sha_path = tmp_dir.join(format!("{archive_name}.sha256"));

    for (url, dest) in [
        (format!("{base_url}/{archive_name}"), &archive_path),
        (format!("{base_url}/{archive_name}.sha256"), &sha_path),
    ] {
        let status = Command::new("curl")
            .args(["-fsSL", "--max-time", "60", &url, "-o"])
            .arg(dest)
            .status()
            .with_context(|| format!("Failed to download {url}"))?;
        anyhow::ensure!(status.success(), "Download failed for {url}");
    }

    verify_sha256(&archive_path, &sha_path)?;

    let tar_status = Command::new("tar")
        .args(["-xzf"])
        .arg(&archive_path)
        .arg("-C")
        .arg(&tmp_dir)
        .status()
        .context("Failed to extract release archive")?;
    anyhow::ensure!(tar_status.success(), "tar extraction failed");

    // 1. Gracefully stop old capyd (flushes active session) & stale menu bar helper
    let was_running = read_running_pid(&paths.pid_file).is_some();
    if was_running {
        let _ = request_daemon_stop(&paths.pid_file);
        for _ in 0..40 {
            if read_running_pid(&paths.pid_file).is_none() {
                break;
            }
            thread::sleep(Duration::from_millis(125));
        }
    }
    let _ = Command::new("pkill").args(["-x", "CapydMenu"]).status();

    // 2. Atomically replace binaries & sibling app bundles
    for bin in ["capy", "capyd"] {
        let src = tmp_dir.join(bin);
        if src.is_file() {
            atomic_replace_binary(&src, &install_dir.join(bin))?;
        }
    }
    for app in ["Capy.app", "CapydMenu.app", "CapyShuttle.app"] {
        let src = tmp_dir.join(app);
        if src.is_dir() {
            let dst = install_dir.join(app);
            if dst.exists() {
                let _ = fs::remove_dir_all(&dst);
            }
            let cp = Command::new("cp").arg("-R").arg(&src).arg(&dst).status()?;
            anyhow::ensure!(cp.success(), "Failed to update {app}");
        }
    }
    capy::macos_apps::register_shuttle_app(&install_dir.join("CapyShuttle.app"));

    // 3. Restart capyd if it was running & verify macOS TCC permissions didn't silently drop
    let mut restarted = false;
    let mut permissions_ok = true;
    if was_running
        && start_daemon_background(
            paths,
            custom_cfg,
            custom_data,
            StartupPermissionMode::CheckOnly,
        )
        .is_ok()
    {
        restarted = true;
        let perms = wait_for_daemon_permissions(paths, Duration::from_millis(900))
            .or_else(|| MacOSCaptureProvider::check_permissions_static().ok());
        if let Some(p) = perms {
            permissions_ok = p.all_granted();
        }
    }

    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "ok": true,
                "previous_version": CURRENT_VERSION,
                "version": latest_ver,
                "updated": true,
                "daemon_restarted": restarted,
                "permissions_ok": permissions_ok,
            }))?
        );
        return Ok(());
    }

    println!(
        "{}  Updated Capy to {}",
        ui.green("✓"),
        ui.bold(&latest_ver)
    );
    if restarted {
        println!("   {}", ui.green("Restarted capyd cleanly"));
    }
    if !permissions_ok {
        println!(
            "   {} {}",
            ui.amber("!"),
            ui.amber("macOS Screen Recording or Accessibility permission needs re-authorization after upgrade. Run `capy start --request-permissions`.")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_v_prefix_and_prerelease() {
        assert!(is_newer_version("0.2.0", "0.2.1"));
        assert!(is_newer_version("0.2.0", "v0.3.0"));
        assert!(is_newer_version("0.2.0", "1.0.0"));
        assert!(!is_newer_version("0.2.0", "0.2.0"));
        assert!(!is_newer_version("0.2.0", "0.1.9"));
    }
}
