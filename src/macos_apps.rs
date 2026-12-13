use crate::config::CapyPaths;
use anyhow::{anyhow, Context, Result};
use std::fs;
use std::path::PathBuf;

pub fn locate_shuttle_app() -> Result<PathBuf> {
    locate_app("CapyShuttle.app")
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
    let cli = std::env::current_exe()?.with_file_name("capy");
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
