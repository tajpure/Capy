use crate::cli::daemon::{start_daemon_background, wait_for_daemon_permissions};
use crate::cli::onboarding::{
    has_native_daemon_app, reset_stale_tcc, setup_native_app_permissions,
    setup_terminal_fallback_permissions, stop_and_restart_daemon,
};
use crate::cli::prompt_line;
use anyhow::{anyhow, Context, Result};
use capy::bridge::{MacOSCaptureProvider, PermissionStatus};
use capy::config::CapyPaths;
use capy::daemon::{read_running_pid, request_daemon_stop, StartupPermissionMode};
use capy::ui::{human_bytes, Theme};
use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::thread;
use std::time::Duration;

const REPO: &str = "tajpure/Capy";
const TARGET: &str = "aarch64-apple-darwin";
const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const CACHE_TTL_SECS: i64 = 24 * 3600;
const SPINNER_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

struct Spinner {
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
    active: bool,
}

impl Spinner {
    fn start(enabled: bool, label: impl Into<String>) -> Self {
        if !enabled {
            return Self {
                stop: Arc::new(AtomicBool::new(true)),
                handle: None,
                active: false,
            };
        }
        let label = label.into();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            let mut idx = 0usize;
            while !stop_flag.load(Ordering::Relaxed) {
                let frame = SPINNER_FRAMES[idx % SPINNER_FRAMES.len()];
                let _ = write!(io::stderr(), "\r\x1b[2K  {frame} {label}");
                let _ = io::stderr().flush();
                idx = idx.wrapping_add(1);
                thread::sleep(Duration::from_millis(80));
            }
            let _ = write!(io::stderr(), "\r\x1b[2K");
            let _ = io::stderr().flush();
        });
        Self {
            stop,
            handle: Some(handle),
            active: true,
        }
    }

    fn finish(mut self) {
        self.stop_now();
    }

    fn stop_now(&mut self) {
        if self.active {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
            self.active = false;
        }
    }
}

impl Drop for Spinner {
    fn drop(&mut self) {
        self.stop_now();
    }
}

fn with_spinner<T>(enabled: bool, label: &str, f: impl FnOnce() -> Result<T>) -> Result<T> {
    let spinner = Spinner::start(enabled, label);
    let res = f();
    spinner.finish();
    res
}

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
    let interactive = !as_json && io::stdout().is_terminal() && io::stderr().is_terminal();
    let current_exe = std::env::current_exe().context("Cannot resolve current `capy` binary")?;
    let install_dir = current_exe
        .parent()
        .ok_or_else(|| anyhow!("Cannot determine install directory"))?;

    let latest_tag = with_spinner(interactive, "Checking for updates...", fetch_latest_tag)?;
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
                println!("   Run: {}", ui.bold("capy upgrade"));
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
            "Upgrading Capy {} → {}",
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

    let archive_url = format!("{base_url}/{archive_name}");
    if interactive {
        println!("  Downloading {} ...", ui.dim(&archive_name));
    }
    let archive_status = if interactive {
        Command::new("curl")
            .args([
                "-fL",
                "--progress-bar",
                "--max-time",
                "60",
                &archive_url,
                "-o",
            ])
            .arg(&archive_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .status()
            .with_context(|| format!("Failed to download {archive_url}"))?
    } else {
        Command::new("curl")
            .args(["-fsSL", "--max-time", "60", &archive_url, "-o"])
            .arg(&archive_path)
            .status()
            .with_context(|| format!("Failed to download {archive_url}"))?
    };
    anyhow::ensure!(
        archive_status.success(),
        "Download failed for {archive_url}"
    );
    if interactive {
        let size = fs::metadata(&archive_path)
            .map(|m| format!(" ({})", human_bytes(m.len())))
            .unwrap_or_default();
        println!(
            "  {} Downloaded {}{}",
            ui.green("✓"),
            ui.dim(&archive_name),
            ui.dim(&size)
        );
    }

    let sha_url = format!("{base_url}/{archive_name}.sha256");
    with_spinner(interactive, "Verifying SHA256 checksum...", || {
        let sha_status = Command::new("curl")
            .args(["-fsSL", "--max-time", "30", &sha_url, "-o"])
            .arg(&sha_path)
            .status()
            .with_context(|| format!("Failed to download {sha_url}"))?;
        anyhow::ensure!(sha_status.success(), "Download failed for {sha_url}");
        verify_sha256(&archive_path, &sha_path)
    })?;
    if interactive {
        println!("  {} Verified SHA256 checksum", ui.green("✓"));
    }

    let was_running = read_running_pid(&paths.pid_file).is_some();
    with_spinner(interactive, "Extracting and installing...", || {
        let tar_status = Command::new("tar")
            .args(["-xzf"])
            .arg(&archive_path)
            .arg("-C")
            .arg(&tmp_dir)
            .status()
            .context("Failed to extract release archive")?;
        anyhow::ensure!(tar_status.success(), "tar extraction failed");

        // 1. Gracefully stop old capyd (flushes active session) & stale menu bar helper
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
        Ok(())
    })?;
    if interactive {
        println!("  {} Installed binaries and apps", ui.green("✓"));
    }

    // 3. Restart capyd if it was running & verify macOS TCC permissions didn't silently drop
    let mut restarted = false;
    let mut perms_status: Option<PermissionStatus> = None;
    let mut permissions_ok = true;
    if was_running {
        let spinner = Spinner::start(interactive, "Restarting capyd...");
        if start_daemon_background(
            paths,
            custom_cfg,
            custom_data,
            StartupPermissionMode::CheckOnly,
        )
        .is_ok()
        {
            restarted = true;
            let perms = wait_for_daemon_permissions(paths, Duration::from_millis(1500))
                .or_else(|| MacOSCaptureProvider::check_permissions_static().ok());
            if let Some(p) = perms {
                permissions_ok = p.all_granted();
                perms_status = Some(p);
            }
        }
        spinner.finish();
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
        "{}  Upgraded Capy to {}",
        ui.green("✓"),
        ui.bold(&latest_ver)
    );
    if restarted {
        println!("   {}", ui.green("Restarted capyd cleanly"));
    }
    if !permissions_ok {
        guide_reauthorize_after_upgrade(&ui, paths, perms_status, interactive)?;
    }
    Ok(())
}

fn missing_permissions_label(perms: Option<PermissionStatus>) -> &'static str {
    match perms {
        Some(p) if !p.screen_capture && !p.accessibility => "Screen Recording & Accessibility",
        Some(p) if !p.screen_capture => "Screen Recording",
        Some(p) if !p.accessibility => "Accessibility",
        _ => "Screen Recording or Accessibility",
    }
}

fn guide_reauthorize_after_upgrade(
    ui: &Theme,
    paths: &CapyPaths,
    perms: Option<PermissionStatus>,
    interactive: bool,
) -> Result<()> {
    let missing = missing_permissions_label(perms);
    println!();
    println!(
        "  {} {}",
        ui.amber("!"),
        ui.amber(&format!(
            "macOS {missing} permission was invalidated by the upgrade."
        ))
    );
    println!(
        "  {}",
        ui.dim("macOS binds permissions to the previous app signature, so the stale entry must be removed before re-adding Capy.")
    );

    if interactive && io::stdin().is_terminal() {
        let answer = prompt_line("  Clear stale Capy permission(s) and re-authorize now? [Y/n] ")?;
        if answer
            .as_deref()
            .is_some_and(|a| matches!(a.trim().to_lowercase().as_str(), "" | "y" | "yes"))
        {
            let native_app = has_native_daemon_app();
            if native_app {
                let mut reset_any = false;
                if perms.is_none_or(|p| !p.accessibility) && reset_stale_tcc("Accessibility") {
                    reset_any = true;
                }
                if perms.is_none_or(|p| !p.screen_capture) && reset_stale_tcc("ScreenCapture") {
                    reset_any = true;
                }
                if reset_any {
                    println!(
                        "  {} Cleared stale macOS permission entry for Capy.",
                        ui.green("✓")
                    );
                } else {
                    println!(
                        "  {} In System Settings → Privacy & Security, select the old Capy entry and click `−` to remove it first.",
                        ui.amber("•")
                    );
                }
                let _ = stop_and_restart_daemon(paths);
                setup_native_app_permissions(paths)?;
            } else {
                println!(
                    "  {} In System Settings → Privacy & Security, select the old entry, click `−` to remove it, then re-add and enable it.",
                    ui.amber("•")
                );
                setup_terminal_fallback_permissions(paths)?;
            }
            println!(
                "  {} Permissions restored — Capy capture is active.",
                ui.green("✓")
            );
            return Ok(());
        }
    }

    println!("  To restore permissions manually:");
    println!("    1. Open System Settings → Privacy & Security → {missing}.");
    println!("    2. Select the old Capy entry and click `−` to remove it (toggling alone may not work).");
    println!("    3. Click `+` to re-add Capy, or run `capy setup` to re-authorize automatically.");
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
