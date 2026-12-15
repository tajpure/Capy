use crate::config::CapyPaths;
use anyhow::{anyhow, Context, Result};
use std::fs;
use std::path::PathBuf;

pub fn locate_shuttle_app() -> Result<PathBuf> {
    locate_app("CapyShuttle.app")
}

pub fn locate_daemon_app() -> Result<PathBuf> {
    locate_app("Capy.app")
}

/// Register `CapyShuttle.app` with macOS LaunchServices so `capy://` deep links resolve
/// even when the bundle lives outside `/Applications` (e.g. `~/.local/bin` or Homebrew `libexec`).
pub fn register_shuttle_app(app: &std::path::Path) {
    #[cfg(target_os = "macos")]
    {
        if std::env::var_os("CAPY_SKIP_LSREGISTER").as_deref() == Some(std::ffi::OsStr::new("1")) {
            return;
        }
        if !app.is_dir() {
            return;
        }
        const LSREGISTER: &str = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";
        // Refresh sibling daemon/menu bundles too so older LaunchServices entries that
        // mistakenly claimed `capy://` drop the scheme once updated without CFBundleURLTypes.
        if let Some(parent) = app.parent() {
            for sibling in ["Capy.app", "CapydMenu.app"] {
                let path = parent.join(sibling);
                if path.is_dir() {
                    let _ = std::process::Command::new(LSREGISTER)
                        .args(["-f"])
                        .arg(&path)
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .status();
                }
            }
        }
        let _ = std::process::Command::new(LSREGISTER)
            .args(["-f"])
            .arg(app)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}

/// Best-effort registration of the sibling `CapyShuttle.app` bundle for `capy://` URLs.
pub fn register_shuttle_url_scheme() {
    if let Ok(app) = locate_shuttle_app() {
        register_shuttle_app(&app);
    }
}

/// Launch `Capy.app` (`capyd`) via LaunchServices so macOS TCC attributes Screen Recording,
/// Accessibility, and Automation permissions to Capy rather than the caller's terminal.
#[cfg(target_os = "macos")]
pub fn launch_daemon_app(
    app: &std::path::Path,
    paths: &CapyPaths,
    custom_cfg: Option<&std::path::Path>,
    custom_data: Option<&std::path::Path>,
    permission_mode: crate::daemon::StartupPermissionMode,
) -> Result<()> {
    use std::process::Command;
    let mut open = Command::new("/usr/bin/open");
    open.args(["-n", "-g", "-j"]);
    for key in [
        "CAPY_DB_KEY",
        "CAPY_NO_MENU_BAR",
        "CAPY_BACKUP_PASSWORD",
        "CAPY_CONFIG_PATH",
        "CAPY_DATA_DIR",
    ] {
        if let Ok(val) = std::env::var(key) {
            open.arg("--env").arg(format!("{key}={val}"));
        }
    }
    open.arg("-a").arg(app).arg("--args");
    if let Some(c) = custom_cfg {
        open.arg("--config").arg(std::path::absolute(c)?);
    }
    if let Some(d) = custom_data {
        open.arg("--data-dir").arg(std::path::absolute(d)?);
    }
    open.arg("--log-file")
        .arg(std::path::absolute(&paths.log_file)?);
    match permission_mode {
        crate::daemon::StartupPermissionMode::PromptAll => {
            open.arg("--request-permissions");
        }
        crate::daemon::StartupPermissionMode::CheckOnly => {
            open.arg("--check-permissions");
        }
        crate::daemon::StartupPermissionMode::None => {}
    }
    let status = open.status().context("Failed to run /usr/bin/open")?;
    anyhow::ensure!(status.success(), "open exited with {status}");
    Ok(())
}

fn locate_app(name: &str) -> Result<PathBuf> {
    let current_exe = std::env::current_exe().context("Failed to locate current `capy` binary")?;
    let resolved_exe = fs::canonicalize(&current_exe).unwrap_or_else(|_| current_exe.clone());

    let mut candidates = Vec::new();
    for exe in [&current_exe, &resolved_exe] {
        if let Some(exe_dir) = exe.parent() {
            candidates.push(exe_dir.join(name));
            // Homebrew Cellar layout: <prefix>/bin/capy -> <prefix>/libexec/<app>
            if let Some(prefix) = exe_dir.parent() {
                candidates.push(prefix.join("libexec").join(name));
            }
            // When called from inside Capy.app/Contents/MacOS/capyd, check sibling bundles next to Capy.app.
            if exe_dir.file_name().and_then(|s| s.to_str()) == Some("MacOS") {
                if let Some(bundle_parent) = exe_dir
                    .parent()
                    .and_then(|p| p.parent())
                    .and_then(|p| p.parent())
                {
                    candidates.push(bundle_parent.join(name));
                }
            }
        }
    }
    if let Some(home) = dirs::home_dir() {
        candidates.push(home.join("Applications").join(name));
    }
    candidates.push(PathBuf::from("/Applications").join(name));

    for candidate in &candidates {
        if candidate.is_dir() {
            return Ok(candidate.clone());
        }
    }

    Err(anyhow!(
        "{name} not found (checked {}). Build it via `bash macos-shuttle/build_shuttle.sh` or reinstall Capy.",
        candidates
            .first()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "executable directory".to_string())
    ))
}

/// LaunchServices keeps the status item available when capture stops.
pub fn ensure_menu_bar(_paths: &CapyPaths) {
    #[cfg(target_os = "macos")]
    {
        extern "C" {
            fn capy_daemon_menu_running() -> bool;
        }
        if std::env::var_os("CAPY_NO_MENU_BAR").as_deref() == Some(std::ffi::OsStr::new("1")) {
            return;
        }
        let Ok(app) = locate_app("CapydMenu.app") else {
            return;
        };
        // SAFETY: synchronous bundle lookup with no parameters or retained pointers.
        if unsafe { capy_daemon_menu_running() } {
            return;
        }
        if let Err(e) = launch_menu(app, _paths) {
            eprintln!("[capyd] could not open menu bar: {e}");
        }
    }
}

#[cfg(target_os = "macos")]
fn launch_menu(app: PathBuf, paths: &CapyPaths) -> Result<()> {
    use std::process::Command;
    let current_exe = std::env::current_exe()?;
    let cli = if current_exe.file_name().and_then(|s| s.to_str()) == Some("capyd")
        && current_exe
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            == Some("MacOS")
    {
        // Capy.app/Contents/MacOS/capyd -> look for sibling `capy` next to Capy.app or in ../bin/capy
        let bundle_dir = current_exe
            .parent()
            .and_then(|p| p.parent())
            .and_then(|p| p.parent())
            .unwrap_or_else(|| std::path::Path::new("."));
        let sibling = bundle_dir.join("capy");
        if sibling.exists() {
            sibling
        } else if let Some(prefix) = bundle_dir.parent() {
            let brew_bin = prefix.join("bin").join("capy");
            if brew_bin.exists() {
                brew_bin
            } else {
                current_exe.with_file_name("capy")
            }
        } else {
            current_exe.with_file_name("capy")
        }
    } else {
        current_exe.with_file_name("capy")
    };
    let mut open = Command::new("/usr/bin/open");
    open.args(["-g", "-j"]);
    for (name, path) in [
        ("CAPY_DATA_DIR", &paths.data_dir),
        ("CAPY_CONFIG_PATH", &paths.config_file),
        ("CAPY_BIN", &cli),
    ] {
        open.arg("--env")
            .arg(format!("{name}={}", std::path::absolute(path)?.display()));
    }
    let status = open.arg("-a").arg(app).status()?;
    anyhow::ensure!(status.success(), "open exited with {status}");
    Ok(())
}
