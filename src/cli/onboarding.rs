//! Commands that must also work before first launch, without creating a database.
use crate::cli::access::{pick_and_apply_mcp_access, AccessSelectionResult};
use crate::cli::daemon::{start_daemon_background, wait_for_daemon_permissions};
use crate::cli::{cmd_start, ensure_initialized, local_midnight, prompt_line};
use anyhow::{Context, Result};
use capy::bridge::{MacOSCaptureProvider, PermissionStatus};
use capy::config::{CaptureMode, CapyConfig, CapyPaths};
use capy::daemon::{
    active_daemon_pid, read_daemon_permissions, read_running_pid,
    request_daemon_accessibility_permission, request_daemon_permission_check,
    request_daemon_screen_permission, request_daemon_stop, StartupPermissionMode,
};
use capy::db::CapyDb;
use capy::init::{client_next_step, discover_mcp_clients};
use capy::mcp::{load_mcp_verification, pause_marker};
use capy::ui::{human_bytes, shorten_home, MenuSession, Report, SelectMenuItem, Theme};
use chrono::Local;
use clap::ValueEnum;
use serde_json::json;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, IsTerminal, Write};
use std::time::{Duration, Instant};

pub(super) const PRIVACY_TITLE: &str = "Privacy";

#[derive(ValueEnum, Debug, Clone, Copy)]
pub enum PrivacyAction {
    /// Count saved records and show the date range without printing any content
    Inventory,
    /// Block new MCP queries without changing screen capture or saved history.
    Pause,
    /// Re-enable MCP reads for configured clients.
    Resume,
}

fn duration(days: u32, zero: &str) -> String {
    match days {
        0 => zero.into(),
        1 => "1 day".into(),
        _ => format!("{days} days"),
    }
}

fn policy(cfg: &CapyConfig) -> Result<serde_json::Value> {
    let home = dirs::home_dir().context("Cannot find home directory")?;
    let clients: Vec<_> = discover_mcp_clients(&home)
        .into_iter()
        .filter(|c| c.mcp_enabled)
        .map(|c| c.agent_name)
        .collect();
    Ok(json!({
        "capture_mode":cfg.capture_mode,"save_images":cfg.save_images(),
        "text_days":cfg.retention.text_days, "image_days":cfg.image_days(),
        "max_storage_gb":cfg.retention.max_storage_gb,
        "allow_apps":cfg.allow_apps, "denied_apps":cfg.deny_apps.len(),
        "denied_titles":cfg.deny_window_titles.len(), "denied_urls":cfg.deny_url_keywords.len(),
        "schedule":cfg.work_schedule, "configured_clients":clients,
        "mcp_images_on_request":cfg.mcp.include_screenshots && cfg.mcp.max_screenshots > 0,
        "scheduled_backup_hours":cfg.backup.interval_hours,
    }))
}

fn show_retention(report: &mut Report, cfg: &CapyConfig) {
    report.kv(
        "Screen text",
        &duration(cfg.retention.text_days, "no automatic expiry"),
    );
    report.kv(
        "New screenshots",
        &duration(
            if cfg.save_images() {
                cfg.image_days()
            } else {
                0
            },
            "not saved",
        ),
    );
    if !cfg.save_images() && cfg.image_days() > 0 {
        report.kv(
            "Older screenshots",
            &duration(cfg.image_days(), "not retained"),
        );
    }
}

fn show_recording_rules(report: &mut Report, cfg: &CapyConfig) {
    report.kv("Capture mode", cfg.capture_mode.label());
    show_retention(report, cfg);
    report.kv(
        "Apps",
        &if cfg.allow_apps.is_empty() {
            "all except exclusions".into()
        } else {
            cfg.allow_apps.join(", ")
        },
    );
    report.kv(
        "Filters",
        &format!(
            "{} app, {} title, {} URL rules",
            cfg.deny_apps.len(),
            cfg.deny_window_titles.len(),
            cfg.deny_url_keywords.len()
        ),
    );
    if cfg.work_schedule.enabled {
        report.kv(
            "Schedule",
            &format!(
                "{}–{} {}",
                cfg.work_schedule.start_time,
                cfg.work_schedule.end_time,
                if cfg.work_schedule.weekdays_only {
                    "weekdays"
                } else {
                    "daily"
                }
            ),
        );
    }
    if cfg.retention.max_storage_gb > 0 {
        report.kv(
            "Storage limit",
            &format!("{} GB", cfg.retention.max_storage_gb),
        );
    }
    if cfg.backup.interval_hours > 0 {
        report.kv(
            "Backups",
            &format!("every {} h if configured", cfg.backup.interval_hours),
        );
    }
    report.line("  Filters can miss private text, window titles and web addresses.");
}

fn show_access(report: &mut Report, info: &serde_json::Value, paused: bool) {
    report.kv(
        super::access::ACCESS_TITLE,
        if paused {
            "Paused for this history"
        } else {
            "Enabled for linked apps"
        },
    );
    let clients = info["configured_clients"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    report.kv(
        "Agents",
        if clients.is_empty() {
            "none configured"
        } else {
            &clients
        },
    );
    report.kv(
        "Share screenshots",
        if info["mcp_images_on_request"] == true {
            "only on explicit request"
        } else {
            "off"
        },
    );
    report.line("  AI providers may receive search results.");
}

fn show_privacy_commands(report: &mut Report, paused: bool, running: bool, inventory: bool) {
    report.section_with_meta("Optional actions", "Run separately. Saved history is kept.");
    let (access_label, access_cmd, access_state) = if paused {
        (
            "Resume AI queries",
            "capy privacy resume",
            "AI queries stay paused",
        )
    } else {
        (
            "Pause AI queries",
            "capy privacy pause",
            "AI queries stay enabled",
        )
    };
    let (capture_label, capture_cmd, capture_state) = if running {
        ("Stop capture", "capy stop", "Capture keeps running")
    } else {
        ("Start capture", "capy start", "Capture stays stopped")
    };
    let sep = report.theme.dot_sep();
    report.kv(
        access_label,
        &format!("{access_cmd:<19}{sep}{capture_state}"),
    );
    report.kv(
        capture_label,
        &format!("{capture_cmd:<19}{sep}{access_state}"),
    );
    report.kv("Manage agents", "Run capy and select Agent access");

    report.section_with_meta("Read-only commands", "No settings or data will change.");
    if !inventory {
        report.kv("Saved data stats", "capy privacy inventory");
    }
    report.kv("Review settings", "capy config show");
    report.kv("Preview cleanup", "capy clean --last 15m --dry-run");
}

fn apply_privacy_action(paths: &CapyPaths, action: Option<PrivacyAction>) -> Result<()> {
    let marker = pause_marker(&paths.db_file);
    match action {
        Some(PrivacyAction::Pause) => {
            fs::create_dir_all(&paths.data_dir)?;
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&marker)
            {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e.into()),
                _ => {}
            }
        }
        Some(PrivacyAction::Resume) => match fs::remove_file(&marker) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        },
        None | Some(PrivacyAction::Inventory) => {}
    }
    Ok(())
}

pub fn privacy(paths: &CapyPaths, action: Option<PrivacyAction>, as_json: bool) -> Result<()> {
    apply_privacy_action(paths, action)?;
    let paused = capy::mcp::access_paused(&paths.db_file);
    let cfg = paths.effective_config()?;
    let mut info = policy(&cfg)?;
    info["mcp_paused"] = json!(paused);
    let running = active_daemon_pid(&paths.pid_file).is_some();
    info["daemon_running"] = json!(running);
    info["database_exists"] = json!(paths.db_file.try_exists()?);
    info["data_dir"] = json!(paths.data_dir);
    let inventory = matches!(action, Some(PrivacyAction::Inventory));
    if inventory {
        let db = CapyDb::open_preview(&paths.db_file)?;
        let stats = db.get_stats(
            local_midnight(Local::now().date_naive())?,
            &paths.chunks_dir,
        )?;
        info["inventory"] = json!({
            "sessions":stats.total_sessions, "frame_records":stats.active_frames,
            "range":db.session_range()?,
            "media_bytes":stats.media_cache_bytes,
        });
    }
    if as_json {
        println!("{}", serde_json::to_string_pretty(&info)?);
    } else {
        let mut report = Report::new(PRIVACY_TITLE, "This Mac");
        show_access(&mut report, &info, paused);
        report.section("On this Mac");
        show_capture_status(&mut report, running);
        report.kv("Data folder", &shorten_home(&paths.data_dir));
        if let Some(inv) = info.get("inventory") {
            report.kv(
                "Saved records",
                &format!(
                    "{} sessions · {} frames",
                    inv["sessions"], inv["frame_records"]
                ),
            );
            report.kv(
                "Media on disk",
                &human_bytes(inv["media_bytes"].as_u64().unwrap_or(0)),
            );
            if let Some(range) = inv["range"].as_array() {
                report.kv(
                    "History",
                    &format!(
                        "{} – {}",
                        range[0].as_str().unwrap_or_default(),
                        range[1].as_str().unwrap_or_default()
                    ),
                );
            }
        }
        report.section("Recording and retention settings");
        show_recording_rules(&mut report, &cfg);
        if !MenuSession::active() {
            show_privacy_commands(&mut report, paused, running, inventory);
        }
        report.display(&format!("{PRIVACY_TITLE}  /  Saved data"))?;
    }
    Ok(())
}

fn host_terminal_label() -> String {
    match std::env::var("TERM_PROGRAM").ok().as_deref() {
        Some("iTerm.app") => "iTerm2".into(),
        Some("Apple_Terminal") => "Terminal".into(),
        Some("vscode") => "VS Code".into(),
        Some("WarpTerminal") => "Warp".into(),
        Some("WezTerm") => "WezTerm".into(),
        Some("ghostty") => "Ghostty".into(),
        Some(other) if !other.is_empty() => other.trim_end_matches(".app").into(),
        _ => "your terminal".into(),
    }
}

fn has_native_daemon_app() -> bool {
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("CAPY_NO_APP_LAUNCH").as_deref() != Some(std::ffi::OsStr::new("1"))
            && capy::macos_apps::locate_daemon_app().is_ok()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// Non-blocking check for Enter on stdin using `poll(2)`.
/// Returns `Ok(Some(Some(line)))` on Enter, `Ok(Some(None))` on EOF, `Ok(None)` on timeout.
fn poll_stdin_line(timeout_ms: i32) -> io::Result<Option<Option<String>>> {
    let mut pfd = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    let ret = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
    if ret < 0 {
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            return Ok(None);
        }
        return Err(err);
    }
    if ret == 0 {
        return Ok(None);
    }
    let mut line = String::new();
    let n = io::stdin().lock().read_line(&mut line)?;
    if n == 0 {
        Ok(Some(None))
    } else {
        Ok(Some(Some(line.trim().to_string())))
    }
}

fn stop_and_restart_daemon(paths: &CapyPaths) -> Result<()> {
    if read_running_pid(&paths.pid_file).is_some() {
        let _ = request_daemon_stop(&paths.pid_file);
        let deadline = Instant::now() + Duration::from_secs(4);
        while read_running_pid(&paths.pid_file).is_some() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(80));
        }
    }
    start_daemon_background(
        paths,
        Some(&paths.config_file),
        Some(&paths.data_dir),
        StartupPermissionMode::CheckOnly,
    )?;
    Ok(())
}

fn reset_stale_tcc(service: &str) -> bool {
    std::process::Command::new("/usr/bin/tccutil")
        .args(["reset", service, "com.capy.daemon"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn setup_native_app_permissions(paths: &CapyPaths) -> Result<()> {
    ensure_initialized(paths)?;
    if active_daemon_pid(&paths.pid_file).is_none() {
        start_daemon_background(
            paths,
            Some(&paths.config_file),
            Some(&paths.data_dir),
            StartupPermissionMode::CheckOnly,
        )?;
    }
    let _ = request_daemon_permission_check(&paths.pid_file);
    let mut perms = wait_for_daemon_permissions(paths, Duration::from_secs(3)).unwrap_or(
        capy::bridge::PermissionStatus {
            screen_capture: false,
            accessibility: false,
        },
    );

    if !perms.accessibility {
        let _ = request_daemon_accessibility_permission(&paths.pid_file);
        println!("\n  Step 1/2 · Accessibility");
        println!("  Enable Capy in System Settings → Privacy & Security → Accessibility.");
        println!(
            "  Already enabled after an upgrade? Type `r` + Enter to reset stale macOS cache."
        );
        print!("  Waiting for Accessibility (takes effect immediately, Ctrl-C to cancel)…");
        io::stdout().flush()?;
        loop {
            if let Some(p) = read_daemon_permissions(&paths.data_dir, &paths.pid_file) {
                perms = p;
                if perms.accessibility {
                    break;
                }
            }
            match poll_stdin_line(300)? {
                Some(Some(cmd)) if cmd.eq_ignore_ascii_case("r") => {
                    println!(
                        "\r  Resetting stale Accessibility entry for Capy and re-prompting…            "
                    );
                    let _ = reset_stale_tcc("Accessibility");
                    stop_and_restart_daemon(paths)?;
                    let _ = request_daemon_accessibility_permission(&paths.pid_file);
                    print!(
                        "  Waiting for Accessibility (re-enable Capy in System Settings, Ctrl-C to cancel)…"
                    );
                    io::stdout().flush()?;
                }
                Some(Some(_)) => {
                    let _ = request_daemon_permission_check(&paths.pid_file);
                }
                Some(None) => {
                    println!();
                    anyhow::bail!(
                        "Setup cancelled before Accessibility was enabled. Run `capy setup` to continue."
                    );
                }
                None => {}
            }
        }
        println!(
            "\r  ✓ Accessibility enabled for Capy.                                              "
        );
    }

    if !perms.screen_capture {
        let _ = request_daemon_screen_permission(&paths.pid_file);
        println!("\n  Step 2/2 · Screen Recording");
        println!("  Enable Capy in System Settings → Privacy & Security → Screen Recording.");
        println!(
            "  Click \"Quit & Reopen\" in System Settings (only Capy restarts, not your terminal),"
        );
        println!("  or press Enter here after enabling to restart Capy automatically.");
        println!("  (If already enabled after an upgrade, type `r` + Enter to reset stale cache.)");
        loop {
            if let Some(p) = read_daemon_permissions(&paths.data_dir, &paths.pid_file) {
                if p.screen_capture {
                    println!("  ✓ Screen Recording enabled for Capy.");
                    break;
                }
            }
            match poll_stdin_line(300)? {
                Some(Some(cmd)) if cmd.eq_ignore_ascii_case("r") => {
                    println!("  Resetting stale Screen Recording entry and restarting Capy…");
                    let _ = reset_stale_tcc("ScreenCapture");
                    stop_and_restart_daemon(paths)?;
                    let _ = request_daemon_screen_permission(&paths.pid_file);
                    println!(
                        "  Now enable Capy in System Settings → Screen Recording, then press Enter."
                    );
                }
                Some(Some(_)) => {
                    println!("  Restarting Capy to apply Screen Recording permission…");
                    stop_and_restart_daemon(paths)?;
                    let updated = wait_for_daemon_permissions(paths, Duration::from_secs(3));
                    if updated.is_some_and(|p| p.screen_capture) {
                        println!("  ✓ Screen Recording enabled for Capy.");
                        break;
                    }
                    println!(
                        "  Screen Recording is still off for Capy. Enable it in System Settings and press Enter (or type `r` + Enter to reset stale cache)."
                    );
                }
                Some(None) => {
                    anyhow::bail!(
                        "Setup cancelled before Screen Recording was enabled. Run `capy setup` to continue."
                    );
                }
                None => {}
            }
        }
    }
    Ok(())
}

fn setup_terminal_fallback_permissions(paths: &CapyPaths) -> Result<()> {
    let host = host_terminal_label();
    let mut permissions = MacOSCaptureProvider::check_permissions_static()?;
    if !permissions.accessibility {
        let _ = MacOSCaptureProvider::request_accessibility_permission();
        println!("\n  Step 1/2 · Accessibility");
        println!("  Enable {host} in System Settings → Privacy & Security → Accessibility.");
        print!("  Waiting for Accessibility (takes effect immediately, Ctrl-C to cancel)…");
        io::stdout().flush()?;
        loop {
            std::thread::sleep(Duration::from_millis(350));
            permissions = MacOSCaptureProvider::check_permissions_static()?;
            if permissions.accessibility {
                break;
            }
        }
        println!(
            "\r  ✓ Accessibility enabled.                                                       "
        );
    }
    let has_screen =
        permissions.screen_capture || MacOSCaptureProvider::request_screen_permission();
    if !has_screen {
        anyhow::bail!(
            "Enable Screen Recording for {host} in System Settings → Privacy & Security, reopen {host} and run `capy setup` again."
        );
    }
    ensure_initialized(paths)?;
    cmd_start(
        paths,
        Some(&paths.config_file),
        Some(&paths.data_dir),
        false,
        false,
    )?;
    Ok(())
}

pub fn setup(paths: &CapyPaths, preview: bool) -> Result<()> {
    let title = if preview {
        PRIVACY_TITLE
    } else {
        "Set up Capy"
    };
    let mut report = Report::new(title, "Review before recording");

    let fresh = !paths.config_file.try_exists()? && !paths.db_file.try_exists()?;
    let cfg = paths.effective_config()?;
    report.section(if fresh {
        "Default settings · text and snapshots"
    } else {
        "Your settings · unchanged"
    });
    show_recording_rules(&mut report, &cfg);
    report.section("Who can read saved history");
    show_access(
        &mut report,
        &policy(&cfg)?,
        capy::mcp::access_paused(&paths.db_file),
    );
    if MenuSession::active() && !preview {
        let ui = Theme::detect();
        if ui
            .read_page(
                "Set up",
                &report.lines.join("\n"),
                "",
                "Enter Continue   Esc Home   ↑↓ Scroll",
                &[],
            )?
            .is_none()
        {
            return Ok(());
        }
        ui.open_page("Set up  /  Recording")?;
    } else {
        report.display(title)?;
        if MenuSession::active() {
            return Ok(());
        }
    }
    if preview || !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        println!("\n  Preview only. Run capy setup in Terminal to continue.");
        return Ok(());
    }
    let daemon_running = active_daemon_pid(&paths.pid_file).is_some();
    let daemon_missing_perms = daemon_running
        && read_daemon_permissions(&paths.data_dir, &paths.pid_file)
            .is_some_and(|p| !p.all_granted());
    if !daemon_running || daemon_missing_perms {
        let native_app = has_native_daemon_app();
        if !daemon_running {
            println!(
                "  Screen Recording and Accessibility permissions are both required for local capture."
            );
            if native_app {
                println!(
                    "  Permissions will be requested for Capy (your terminal will not need to restart)."
                );
            } else {
                let host = host_terminal_label();
                println!("  Capy.app was not found; macOS will attribute permissions to {host}.");
            }
            if cfg.capture_mode == CaptureMode::Lite {
                println!("  Lite captures only visible TextEdit text without saving screenshots.");
            } else {
                println!("  Windows without a verified capture area are skipped.");
            }
            let answer = prompt_line("  Start local capture? [y/N] ")?.unwrap_or_default();
            if !matches!(answer.to_lowercase().as_str(), "y" | "yes") {
                println!("  Cancelled. No settings changed.");
                return Ok(());
            }
        }
        if native_app {
            setup_native_app_permissions(paths)?;
        } else {
            setup_terminal_fallback_permissions(paths)?;
        }
    }
    // Pin the exact paths this user reviewed, even when a GUI client has a different environment.
    let setup_started_at = Local::now().timestamp();
    let config = std::path::absolute(&paths.config_file)?;
    let data = std::path::absolute(&paths.data_dir)?;
    let access_result = pick_and_apply_mcp_access(paths, Some(&config), Some(&data), true)?;

    let was_in_menu = MenuSession::active();
    let ui = Theme::detect();
    let target_clients = resolve_setup_clients(&access_result);
    let mut final_lines = Vec::new();
    ui.watch_page("Set up  /  Verification", |_width| {
        let snapshot = collect_setup_readiness(paths, &target_clients, setup_started_at);
        let (lines, hint) = render_setup_readiness(&ui, &snapshot);
        final_lines = lines.clone();
        (lines, hint)
    })?;
    if !was_in_menu {
        ui.print_header("Capy Setup", "Verification summary");
        for line in &final_lines {
            println!("{line}");
        }
        println!();
        println!("  capy status                   Check permissions, capture and client status.");
        println!("  capy privacy                  Review settings or pause agent access.");
    }
    Ok(())
}

#[derive(Debug, Clone)]
struct SetupReadiness {
    permissions: PermissionStatus,
    daemon_running: bool,
    session_count: i64,
    configured_clients: Vec<(String, String)>,
    connected_client: Option<String>,
    verified_client: Option<(String, String)>,
}

fn resolve_setup_clients(result: &AccessSelectionResult) -> Vec<(String, String)> {
    if !result.configured.is_empty() {
        return result
            .configured
            .iter()
            .map(|c| (c.id.clone(), c.agent_name.clone()))
            .collect();
    }
    dirs::home_dir()
        .map(|home| {
            discover_mcp_clients(&home)
                .into_iter()
                .filter(|c| c.mcp_enabled)
                .map(|c| (c.id, c.agent_name))
                .collect()
        })
        .unwrap_or_default()
}

fn collect_setup_readiness(
    paths: &CapyPaths,
    configured_clients: &[(String, String)],
    setup_started_at: i64,
) -> SetupReadiness {
    let permissions = read_daemon_permissions(&paths.data_dir, &paths.pid_file)
        .or_else(|| MacOSCaptureProvider::check_permissions_static().ok())
        .unwrap_or(PermissionStatus {
            screen_capture: false,
            accessibility: false,
        });
    let daemon_running = active_daemon_pid(&paths.pid_file).is_some();
    let session_count = CapyDb::open_preview(&paths.db_file)
        .ok()
        .and_then(|db| {
            let today = local_midnight(Local::now().date_naive()).ok()?;
            db.get_stats(today, &paths.chunks_dir)
                .ok()
                .map(|s| s.total_sessions)
        })
        .unwrap_or(0);
    let verification = load_mcp_verification(&paths.db_file);

    let verified_client = verification
        .verified_since(setup_started_at)
        .map(|(client, tool, _)| (client.to_string(), tool.to_string()))
        .or_else(|| {
            configured_clients.iter().find_map(|(id, name)| {
                let act = verification.match_client(id, name)?;
                act.last_tool_call_at.map(|_| {
                    (
                        act.client_name.clone(),
                        act.last_tool.clone().unwrap_or_else(|| "query".into()),
                    )
                })
            })
        });

    let connected_client = verification
        .connected_since(setup_started_at)
        .map(|(client, _)| client.to_string())
        .or_else(|| {
            configured_clients.iter().find_map(|(id, name)| {
                let act = verification.match_client(id, name)?;
                act.initialized_at.map(|_| act.client_name.clone())
            })
        });

    SetupReadiness {
        permissions,
        daemon_running,
        session_count,
        configured_clients: configured_clients.to_vec(),
        connected_client,
        verified_client,
    }
}

fn render_setup_readiness(ui: &Theme, state: &SetupReadiness) -> (Vec<String>, String) {
    let mut lines = Vec::new();
    let fully_verified = state.permissions.all_granted()
        && state.daemon_running
        && state.session_count > 0
        && state.verified_client.is_some();

    if fully_verified {
        lines.push(format!(
            "  {} {}",
            ui.green_bold("✓"),
            ui.green_bold("Setup complete — Capy is recording and connected.")
        ));
    } else if !state.configured_clients.is_empty() && state.verified_client.is_none() {
        lines.push(format!(
            "  {} {}",
            ui.amber("◷"),
            ui.bold("Almost done — complete 1 test query to verify connection")
        ));
    } else if state.permissions.all_granted() && state.daemon_running {
        lines.push(format!(
            "  {} {}",
            ui.green_bold("✓"),
            ui.bold("Local capture is running")
        ));
    } else {
        lines.push(format!(
            "  {} {}",
            ui.amber("!"),
            ui.bold("Setup needs attention")
        ));
    }
    lines.push(String::new());

    // 1. Permissions
    let perm_row = if state.permissions.all_granted() {
        format!(
            "  {} {:<16} {}",
            ui.green("✓"),
            ui.bold("Permissions"),
            "Screen Recording & Accessibility ready"
        )
    } else {
        let missing = match (
            state.permissions.screen_capture,
            state.permissions.accessibility,
        ) {
            (false, false) => "Screen Recording & Accessibility missing",
            (false, true) => "Screen Recording missing",
            (true, false) => "Accessibility missing",
            (true, true) => unreachable!(),
        };
        format!(
            "  {} {:<16} {}",
            ui.red("✗"),
            ui.bold("Permissions"),
            ui.amber(missing)
        )
    };
    lines.push(perm_row);

    // 2. Local capture
    let capture_row = if state.daemon_running && state.session_count > 0 {
        format!(
            "  {} {:<16} Running · {} {} saved",
            ui.green("✓"),
            ui.bold("Local capture"),
            state.session_count,
            if state.session_count == 1 {
                "session"
            } else {
                "sessions"
            }
        )
    } else if state.daemon_running {
        format!(
            "  {} {:<16} {}",
            ui.amber("◷"),
            ui.bold("Local capture"),
            "Running · waiting for first window switch"
        )
    } else {
        format!(
            "  {} {:<16} {}",
            ui.red("✗"),
            ui.bold("Local capture"),
            ui.amber("Not running (run `capy start`)")
        )
    };
    lines.push(capture_row);

    // 3. Client config
    let config_row = if !state.configured_clients.is_empty() {
        let names: Vec<&str> = state
            .configured_clients
            .iter()
            .map(|(_, name)| name.as_str())
            .collect();
        format!(
            "  {} {:<16} Written for {}",
            ui.green("✓"),
            ui.bold("Client config"),
            names.join(", ")
        )
    } else {
        format!(
            "  {} {:<16} {}",
            ui.dim("○"),
            ui.bold("Client config"),
            ui.dim("None selected (add anytime in Agent access)")
        )
    };
    lines.push(config_row);

    // 4. Client query verification
    let verify_row = if let Some((client, tool)) = &state.verified_client {
        format!(
            "  {} {:<16} Verified · {} called {}",
            ui.green("✓"),
            ui.bold("Client query"),
            client,
            tool
        )
    } else if let Some(client) = &state.connected_client {
        format!(
            "  {} {:<16} Connected ({}) · waiting for first query",
            ui.amber("◷"),
            ui.bold("Client query"),
            client
        )
    } else if !state.configured_clients.is_empty() {
        format!(
            "  {} {:<16} {}",
            ui.amber("◷"),
            ui.bold("Client query"),
            ui.amber("Not verified yet (restart client and run 1 query)")
        )
    } else {
        format!(
            "  {} {:<16} {}",
            ui.dim("○"),
            ui.bold("Client query"),
            ui.dim("Skipped (no client selected)")
        )
    };
    lines.push(verify_row);

    lines.push(String::new());
    if fully_verified {
        lines.push(format!(
            "  {}",
            ui.dim("Quick test (10s): switch to Chrome/WeChat for a few seconds, then run `capy resume` or ask your AI: \"What was I just looking at?\"")
        ));
    } else if !state.configured_clients.is_empty() && state.verified_client.is_none() {
        let step = if state.configured_clients.len() == 1 {
            let (id, name) = &state.configured_clients[0];
            client_next_step(id, name)
        } else {
            let (_, first) = &state.configured_clients[0];
            format!(
                "Restart one updated client (e.g. {first}), open a new chat, and ask: \"What was I just working on?\""
            )
        };
        lines.push(format!("  {} {}", ui.accent_bold("Next step:"), step));
        lines.push(format!(
            "  {}",
            ui.dim("10s smoke test: switch to another window for 5s, then ask your AI or run `capy resume`.")
        ));
    } else if state.configured_clients.is_empty() {
        lines.push(format!(
            "  {} {}",
            ui.accent_bold("Next step:"),
            "Open Agent access anytime to connect an AI client, or run `capy agents --snippet`."
        ));
    }

    let hint = if !state.configured_clients.is_empty() && state.verified_client.is_none() {
        "Listening for first query…   Enter / Esc  Finish later".to_string()
    } else {
        "Enter / Esc  Done".to_string()
    };
    (lines, hint)
}

fn show_capture_status(report: &mut Report, running: bool) {
    report.kv(
        "Screen capture",
        if running { "Running" } else { "Stopped" },
    );
}

fn privacy_options(preview: bool, paused: bool) -> &'static [(u8, &'static str)] {
    if preview {
        return &[(b'A', "View agent access"), (b'I', "View recording rules")];
    }
    if paused {
        &[(b'R', "Resume agent access"), (b'I', "View saved data")]
    } else {
        &[(b'P', "Pause agent access"), (b'I', "View saved data")]
    }
}

pub(super) fn privacy_menu(paths: &CapyPaths, preview: bool) -> Result<()> {
    let ui = Theme::detect();
    let mut cursor = 0;
    loop {
        let paused = capy::mcp::access_paused(&paths.db_file);
        let options = privacy_options(preview, paused);
        let (keys, items): (Vec<_>, Vec<_>) = options
            .iter()
            .map(|&(key, label)| {
                (
                    key,
                    SelectMenuItem {
                        id: label,
                        label: label.into(),
                        value: char::from(key).to_string(),
                    },
                )
            })
            .unzip();
        ui.open_page(PRIVACY_TITLE)?;
        let Some(index) = ui.prompt_select_menu_with_shortcuts(
            &items,
            cursor,
            "↑↓ Move   Enter Select   Esc Back",
            &keys,
        )?
        else {
            return Ok(());
        };
        cursor = index;
        let (key, label) = options[index];
        if preview {
            let cfg = paths.effective_config()?;
            let mut report = Report::new(PRIVACY_TITLE, "");
            if key == b'A' {
                show_access(&mut report, &policy(&cfg)?, paused);
            } else {
                show_recording_rules(&mut report, &cfg);
            }
            report.display(label)?;
            continue;
        }
        match key {
            b'I' => privacy(paths, Some(PrivacyAction::Inventory), false)?,
            b'P' | b'R' => {
                let (action, question) = if paused {
                    (
                        PrivacyAction::Resume,
                        "Allow connected agents to read saved history again?",
                    )
                } else {
                    (
                        PrivacyAction::Pause,
                        "Block new agent requests for this history through this version of Capy?",
                    )
                };
                let body =
                    format!("{question}\n\nScreen capture and saved history stay unchanged.");
                if ui
                    .read_page(label, &body, "", "Enter Confirm   Esc Cancel", &[])?
                    .is_some()
                {
                    apply_privacy_action(paths, Some(action))?;
                }
            }
            _ => unreachable!("unknown privacy action"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn privacy_commands_describe_independent_controls() {
        for paused in [false, true] {
            for running in [false, true] {
                let mut report = Report {
                    theme: Theme::plain(),
                    lines: Vec::new(),
                };
                show_privacy_commands(&mut report, paused, running, false);
                let has = |cmd: &str, effect: &str| {
                    report
                        .lines
                        .iter()
                        .any(|line| line.contains(cmd) && line.ends_with(effect))
                };
                let capture = if running {
                    "Capture keeps running"
                } else {
                    "Capture stays stopped"
                };
                let access = if paused {
                    "AI queries stay paused"
                } else {
                    "AI queries stay enabled"
                };
                assert_eq!(has("capy privacy pause", capture), !paused);
                assert_eq!(has("capy privacy resume", capture), paused);
                assert_eq!(has("capy stop", access), running);
                assert_eq!(has("capy start", access), !running);
            }
        }
    }

    #[test]
    fn privacy_starts_with_actions_and_only_offers_the_current_toggle() {
        let keys = |preview, paused| {
            privacy_options(preview, paused)
                .iter()
                .map(|(key, _)| *key)
                .collect::<Vec<_>>()
        };
        assert_eq!(keys(false, false), b"PI");
        assert_eq!(keys(false, true), b"RI");
        assert_eq!(keys(true, false), b"AI");
        assert_eq!(keys(true, true), b"AI");
    }

    #[test]
    fn setup_readiness_distinguishes_unverified_from_verified() {
        let ui = Theme::plain();
        let pending = SetupReadiness {
            permissions: PermissionStatus {
                screen_capture: true,
                accessibility: true,
            },
            daemon_running: true,
            session_count: 0,
            configured_clients: vec![("codex".into(), "Codex".into())],
            connected_client: None,
            verified_client: None,
        };
        let (lines, hint) = render_setup_readiness(&ui, &pending);
        let text = lines.join("\n");
        assert!(text.contains("Almost done"));
        assert!(text.contains("waiting for first window switch"));
        assert!(text.contains("Not verified yet"));
        assert!(text.contains("Restart Codex"));
        assert!(hint.contains("Listening for first query"));

        let verified = SetupReadiness {
            session_count: 3,
            connected_client: Some("codex".into()),
            verified_client: Some(("codex".into(), "get_timeline_overview".into())),
            ..pending
        };
        let (lines, hint) = render_setup_readiness(&ui, &verified);
        let text = lines.join("\n");
        assert!(text.contains("Setup complete"));
        assert!(text.contains("3 sessions saved"));
        assert!(text.contains("Verified · codex called get_timeline_overview"));
        assert_eq!(hint, "Enter / Esc  Done");
    }
}
