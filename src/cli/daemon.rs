use anyhow::{bail, Context, Result};
use capy::bridge::MacOSCaptureProvider;
use capy::config::CapyPaths;
use capy::daemon::{
    active_daemon_pid, process_resource_usage, process_rss_bytes, read_daemon_permissions,
    read_running_pid, request_daemon_accessibility_permission, request_daemon_screen_permission,
    rotate_log_if_oversized, run_capture, DaemonStatusSnapshot, StartupPermissionMode,
    MAX_DAEMON_LOG_BYTES,
};
use capy::db::{dir_size_bytes, CapyDb};
use capy::ui::{fmt_int, human_bytes, human_duration_secs, shorten_home, MenuSession, Theme};
use chrono::{Local, TimeZone};
use serde_json::json;
use std::fs::{self, OpenOptions};
use std::io::{self, IsTerminal, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

pub(super) fn resolve_sibling_capyd() -> Result<PathBuf> {
    let current_exe = std::env::current_exe().context("Failed to locate current `capy` binary")?;
    let resolved_exe = fs::canonicalize(&current_exe).unwrap_or_else(|_| current_exe.clone());

    // Prefer the bundled `Capy.app/Contents/MacOS/capyd` next to this `capy` binary
    // (or in Homebrew's sibling `../libexec/Capy.app`) so `capy start` and `capy mcp`
    // always execute the exact same signed binary and share one macOS Keychain ACL.
    for exe in [&current_exe, &resolved_exe] {
        if let Some(dir) = exe.parent() {
            let bundled = dir.join("Capy.app/Contents/MacOS/capyd");
            if bundled.is_file() {
                return Ok(bundled);
            }
            if let Some(prefix) = dir.parent() {
                let brew_bundled = prefix.join("libexec/Capy.app/Contents/MacOS/capyd");
                if brew_bundled.is_file() {
                    return Ok(brew_bundled);
                }
            }
        }
    }

    if let Some(dir) = current_exe.parent() {
        let candidate = dir.join("capyd");
        if candidate.exists() {
            return Ok(candidate);
        }
    }
    Ok(current_exe)
}

// Keychain access and database migrations precede the locked PID file.
// A live child alone doesn't mean the control FIFO is ready.
fn wait_for_start(
    mut child: Option<&mut Child>,
    paths: &CapyPaths,
    timeout: Duration,
    launched_at_ts: i64,
) -> Result<i32> {
    let started = Instant::now();
    let interactive = io::stdout().is_terminal();
    let mut displayed = None;
    loop {
        let exited = match child.as_deref_mut() {
            Some(c) => c.try_wait().context("Failed to check daemon startup")?,
            None => None,
        };
        // Another concurrent start may have won the lock while our child exited.
        if let Some(pid) = read_running_pid(&paths.pid_file) {
            return Ok(pid);
        }
        if let Some(status) = exited {
            let pid = child.as_deref().map_or(0, Child::id);
            bail!(
                "Daemon exited before startup (PID {}, {status}). Check {}",
                pid,
                paths.log_file.display()
            );
        }
        if child.is_none() {
            if let Some(snap) = DaemonStatusSnapshot::read(&paths.data_dir) {
                if snap.state == "startup_failed" && snap.updated_at >= launched_at_ts {
                    bail!(
                        "Capy failed to start (PID {}). Check {}",
                        snap.pid,
                        paths.log_file.display()
                    );
                }
            }
        }
        let elapsed = started.elapsed();
        if elapsed >= timeout {
            let pid_info = child
                .as_deref()
                .map(|c| format!(" (PID {})", c.id()))
                .unwrap_or_default();
            bail!(
                "Daemon is still starting after {}s{}. Check capy status and {}",
                elapsed.as_secs(),
                pid_info,
                paths.log_file.display()
            );
        }
        if interactive && displayed != Some(elapsed.as_secs()) {
            displayed = Some(elapsed.as_secs());
            print!("\r  Starting Capy… {}s", elapsed.as_secs());
            io::stdout().flush()?;
        }
        thread::sleep(Duration::from_millis(80).min(timeout - elapsed));
    }
}

/// Start the background capture daemon (preferring `Capy.app` via LaunchServices on macOS
/// so TCC attributes permissions to Capy rather than the calling terminal).
pub(super) fn start_daemon_background(
    paths: &CapyPaths,
    custom_cfg: Option<&Path>,
    custom_data: Option<&Path>,
    permission_mode: StartupPermissionMode,
) -> Result<i32> {
    paths.ensure_dirs()?;
    let launched_at_ts = Local::now().timestamp();

    #[cfg(target_os = "macos")]
    if std::env::var_os("CAPY_NO_APP_LAUNCH").as_deref() != Some(std::ffi::OsStr::new("1")) {
        capy::macos_apps::register_shuttle_url_scheme();
        if let Ok(app) = capy::macos_apps::locate_daemon_app() {
            capy::macos_apps::launch_daemon_app(
                &app,
                paths,
                custom_cfg,
                custom_data,
                permission_mode,
            )?;
            let ready = wait_for_start(None, paths, Duration::from_secs(30), launched_at_ts);
            if io::stdout().is_terminal() {
                print!("\r\x1b[2K");
                io::stdout().flush()?;
            }
            return ready;
        }
    }

    let capyd_bin = resolve_sibling_capyd()?;
    rotate_log_if_oversized(&paths.log_file, MAX_DAEMON_LOG_BYTES);
    let log_file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&paths.log_file)
        .with_context(|| format!("Failed to open daemon log {}", paths.log_file.display()))?;
    let log_err = log_file.try_clone()?;

    let mut cmd = Command::new(&capyd_bin);
    if let Some(c) = custom_cfg {
        cmd.arg("--config").arg(c);
    }
    if let Some(d) = custom_data {
        cmd.arg("--data-dir").arg(d);
    }
    if capyd_bin.file_name().and_then(|s| s.to_str()) != Some("capyd") {
        cmd.arg("start").arg("--foreground");
    } else {
        match permission_mode {
            StartupPermissionMode::PromptAll => {
                // Ask from the process that will actually capture the screen and windows.
                cmd.arg("--request-permissions");
            }
            StartupPermissionMode::CheckOnly => {
                cmd.arg("--check-permissions");
            }
            StartupPermissionMode::None => {}
        }
    }

    cmd.stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(log_err));

    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }

    let mut child = cmd
        .spawn()
        .with_context(|| format!("Failed to launch daemon {}", capyd_bin.display()))?;

    let ready = wait_for_start(
        Some(&mut child),
        paths,
        Duration::from_secs(30),
        launched_at_ts,
    );
    if io::stdout().is_terminal() {
        print!("\r\x1b[2K");
        io::stdout().flush()?;
    }
    ready
}

pub(super) fn wait_for_daemon_permissions(
    paths: &CapyPaths,
    timeout: Duration,
) -> Option<capy::bridge::PermissionStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(perms) = read_daemon_permissions(&paths.data_dir, &paths.pid_file) {
            return Some(perms);
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(80));
    }
}

pub(super) fn cmd_start(
    paths: &CapyPaths,
    custom_cfg: Option<&Path>,
    custom_data: Option<&Path>,
    foreground: bool,
    request_permissions: bool,
) -> Result<()> {
    let ui = Theme::detect();
    if let Some(pid) = active_daemon_pid(&paths.pid_file) {
        // A normal repeated start stays a no-op. Keep the explicit retry for
        // callers that already have a daemon running.
        if request_permissions {
            let sent = request_daemon_accessibility_permission(&paths.pid_file).is_ok()
                && request_daemon_screen_permission(&paths.pid_file).is_ok();
            if !sent {
                let _ = MacOSCaptureProvider::request_required_permissions();
            }
        }
        capy::macos_apps::ensure_menu_bar(paths);
        println!(
            "  {} {}",
            ui.bold("Capy is already running"),
            ui.dim(&format!("(PID {pid})."))
        );
        return Ok(());
    }

    paths.ensure_dirs()?;
    if foreground {
        return run_capture(paths.clone(), true);
    }
    let config = paths.initialize_config()?;
    let active_pid = start_daemon_background(
        paths,
        custom_cfg,
        custom_data,
        StartupPermissionMode::PromptAll,
    )?;
    let perms = wait_for_daemon_permissions(paths, Duration::from_millis(800))
        .or_else(|| MacOSCaptureProvider::check_permissions_static().ok())
        .unwrap_or(capy::bridge::PermissionStatus {
            screen_capture: false,
            accessibility: false,
        });

    let needs_permission = !perms.all_granted();
    if MenuSession::active() && !needs_permission {
        return Ok(());
    }
    let rss_str = process_rss_bytes(active_pid)
        .map(human_bytes)
        .unwrap_or_else(|| "0 B".to_string());
    let loop_label = if !config.save_images() {
        "pure-text mode".to_string()
    } else {
        format!("{}d loop", config.image_days())
    };
    ui.print_header("Capy", "Daemon started");
    ui.print_kv(
        "Status",
        &format!(
            "{}{}PID {active_pid}{}{rss_str} RSS{}{}",
            ui.badge_running(),
            ui.dot_sep(),
            ui.dot_sep(),
            ui.dot_sep(),
            ui.dim(&loop_label),
        ),
    );
    ui.print_kv("Config", &ui.dim(&shorten_home(&paths.config_file)));
    ui.print_kv("Database", &ui.dim(&shorten_home(&paths.db_file)));
    ui.print_kv("Log", &ui.dim(&shorten_home(&paths.log_file)));
    if !needs_permission {
        return Ok(());
    }
    let missing = match (perms.screen_capture, perms.accessibility) {
        (false, false) => "Screen Recording and Accessibility permissions not yet granted.",
        (false, true) => "Screen Recording permission not yet granted.",
        (true, false) => "Accessibility permission not yet granted.",
        (true, true) => unreachable!(),
    };
    println!();
    println!("  {} {}", ui.amber("!"), ui.amber(missing));
    println!(
        "    {}",
        ui.dim("Enable both in System Settings → Privacy & Security (Screen Recording & Accessibility), or run `capy start --request-permissions`.")
    );
    if MenuSession::active() {
        ui.wait_for_back("Home")?;
    }
    Ok(())
}

pub(super) fn cmd_stop(paths: &CapyPaths) -> Result<()> {
    let ui = Theme::detect();
    let Some(pid) = read_running_pid(&paths.pid_file) else {
        if paths.pid_file.try_exists()? {
            if let Ok(writer) = fs::File::open(paths.data_dir.join("capture.lock")) {
                anyhow::ensure!(
                    !matches!(writer.try_lock_shared(), Err(fs::TryLockError::WouldBlock)),
                    "Capture directory is busy. If an older capyd is running, stop it with the previous CLI or its service manager."
                );
            }
        }
        println!("{}  {}", ui.badge_stopped(), ui.dim("capyd is not running"));
        return Ok(());
    };

    capy::daemon::request_daemon_stop(&paths.pid_file)?;

    for _ in 0..30 {
        thread::sleep(Duration::from_millis(100));
        match read_running_pid(&paths.pid_file) {
            None => {
                println!(
                    "{}  {} {}",
                    ui.green("✓"),
                    ui.bold("Stopped capyd"),
                    ui.dim(&format!("(PID {pid})"))
                );
                return Ok(());
            }
            Some(new_pid) if new_pid != pid => {
                println!(
                    "{}  {} {}",
                    ui.amber("!"),
                    ui.amber(&format!(
                        "Stopped PID {}, but capyd respawned as PID {}",
                        pid, new_pid
                    )),
                    ui.dim("(managed by launchd / Homebrew Services)")
                );
                println!(
                    "    {}",
                    ui.dim("Stop the service instead: `brew services stop capy` or `launchctl unload ~/Library/LaunchAgents/com.capy.daemon.plist`.")
                );
                return Ok(());
            }
            Some(_) => {}
        }
    }

    println!(
        "{}  {} {}",
        ui.amber("!"),
        ui.amber(&format!("Requested stop for PID {}", pid)),
        ui.dim(&format!(
            "still shutting down · check {}",
            shorten_home(&paths.log_file)
        ))
    );
    Ok(())
}

pub(super) fn cmd_status(paths: &CapyPaths, as_json: bool) -> Result<()> {
    let config = paths.effective_config()?;
    // Preserve the legacy status migration for an existing database or media.
    let db = if paths.db_file.try_exists()? || dir_size_bytes(&paths.chunks_dir) > 0 {
        CapyDb::open(&paths.db_file)?
    } else {
        CapyDb::in_memory(&paths.db_file)?
    };

    let today_naive = Local::now()
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .expect("valid midnight");
    let today_start_ts = Local
        .from_local_datetime(&today_naive)
        .earliest()
        .map(|dt| dt.timestamp())
        .unwrap_or(0);

    let stats = db.get_stats(today_start_ts, &paths.chunks_dir)?;
    let running_pid = active_daemon_pid(&paths.pid_file);
    let proc_usage = running_pid.and_then(process_resource_usage);
    let rss_bytes = proc_usage.as_ref().map(|u| u.rss_bytes);
    let log_bytes = fs::metadata(&paths.log_file).map(|m| m.len()).unwrap_or(0);
    let db_total_bytes = stats.db_size_bytes.saturating_add(stats.db_wal_bytes);
    let total_storage_bytes = dir_size_bytes(&paths.data_dir).max(
        db_total_bytes
            .saturating_add(stats.media_cache_bytes)
            .saturating_add(log_bytes),
    );
    let accounted_bytes = db_total_bytes
        .saturating_add(stats.media_cache_bytes)
        .saturating_add(log_bytes);
    let other_storage_bytes = total_storage_bytes.saturating_sub(accounted_bytes);

    let perms = read_daemon_permissions(&paths.data_dir, &paths.pid_file)
        .or_else(|| MacOSCaptureProvider::check_permissions_static().ok())
        .unwrap_or(capy::bridge::PermissionStatus {
            screen_capture: false,
            accessibility: false,
        });
    let mcp_verification = capy::mcp::load_mcp_verification(&paths.db_file);
    let configured_clients = dirs::home_dir()
        .map(|home| {
            capy::init::discover_mcp_clients(&home)
                .into_iter()
                .filter(|c| c.mcp_enabled)
                .count()
        })
        .unwrap_or(0);

    if as_json {
        let metrics = running_pid
            .filter(|_| config.capture_diagnostics)
            .and_then(|pid| {
                let raw = fs::read(paths.data_dir.join("capture-metrics.json")).ok()?;
                let value: serde_json::Value = serde_json::from_slice(&raw).ok()?;
                (value["pid"] == pid).then_some(value)
            });
        let payload = json!({
            "capture_metrics": metrics,
            "capture_mode": config.capture_mode,
            "save_images": config.save_images(),
            "checkpoint_secs": config.checkpoint_secs,
            "event_capture": config.event_capture,
            "running": running_pid.is_some(),
            "pid": running_pid,
            "rss_bytes": rss_bytes,
            "rss_mb": rss_bytes.map(|b| (b as f64 / (1024.0 * 1024.0) * 100.0).round() / 100.0),
            "retention_days": config.retention_days,
            "work_schedule": config.work_schedule,
            "capture_interval_ms": config.capture_interval_ms,
            "permissions": perms,
            "mcp_verification": mcp_verification,
            "stats": stats,
            "resources": {
                "process": proc_usage,
                "storage": {
                    "total_bytes": total_storage_bytes,
                    "db_bytes": stats.db_size_bytes,
                    "db_wal_bytes": stats.db_wal_bytes,
                    "db_total_bytes": db_total_bytes,
                    "visual_cache_bytes": stats.visual_cache_bytes,
                    "today_visual_cache_bytes": stats.today_visual_cache_bytes,
                    "log_bytes": log_bytes,
                    "other_bytes": other_storage_bytes,
                }
            },
            "paths": {
                "config": paths.config_file,
                "db": paths.db_file,
                "chunks_dir": paths.chunks_dir,
                "log": paths.log_file,
            }
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(());
    }

    drop(db);
    let mut report = capy::ui::Report::new("Capy", capy::ui::SLOGAN);
    let ui = report.theme;

    match running_pid {
        Some(pid) => {
            let mut detail_parts = vec![format!("PID {}", pid)];
            if let Some(up) = proc_usage.as_ref().and_then(|u| u.uptime_secs) {
                detail_parts.push(format!("up {}", human_duration_secs(up)));
            }
            report.kv(
                "Daemon",
                &format!(
                    "{}{}{}",
                    ui.badge_running(),
                    ui.dot_sep(),
                    ui.dim(&detail_parts.join(" · "))
                ),
            );
        }
        None => {
            report.kv(
                "Daemon",
                &format!(
                    "{}{}{}",
                    ui.badge_stopped(),
                    ui.dot_sep(),
                    ui.dim("run `capy start` to begin")
                ),
            );
        }
    }

    report.kv("Capture mode", config.capture_mode.label());
    let screen_perm = if perms.screen_capture {
        ui.check_ok("Screen Recording")
    } else {
        ui.check_warn("Screen Recording (required)")
    };
    let ax_perm = if perms.accessibility {
        ui.check_ok("Accessibility")
    } else {
        ui.check_warn("Accessibility (required)")
    };
    report.kv(
        "Permissions",
        &format!("{}{}{}", screen_perm, ui.dot_sep(), ax_perm),
    );

    let mcp_summary = if let Some(client) = mcp_verification.last_verified_client.as_deref() {
        let tool_note = mcp_verification
            .last_verified_tool
            .as_deref()
            .map(|t| format!(" · {t}"))
            .unwrap_or_default();
        format!(
            "{} {}{}",
            ui.check_ok(&format!("Verified ({client}{tool_note})")),
            ui.dot_sep(),
            ui.dim(&format!("{configured_clients} configured"))
        )
    } else if mcp_verification.last_connected_at.is_some() {
        format!(
            "{}{}{}",
            ui.amber("◷ Connected · waiting for first query"),
            ui.dot_sep(),
            ui.dim(&format!("{configured_clients} configured"))
        )
    } else if configured_clients > 0 {
        format!(
            "{}{}{}",
            ui.amber(&format!("{configured_clients} configured")),
            ui.dot_sep(),
            ui.dim("not verified yet")
        )
    } else {
        format!(
            "{} {}",
            ui.dim("○"),
            ui.dim("None configured (open Agent access)")
        )
    };
    report.kv("AI clients", &mcp_summary);

    report.kv(
        "Today",
        &format!(
            "{} sessions{}{}{} tokens",
            ui.bold(&fmt_int(stats.today_sessions)),
            ui.dot_sep(),
            ui.bold(&fmt_int(stats.today_tokens)),
            ""
        ),
    );

    let sched_summary = if config.work_schedule.enabled {
        format!(
            "{} {} {}",
            ui.green("●"),
            ui.green_bold("Active"),
            ui.dim(&format!(
                "({} {} – {})",
                if config.work_schedule.weekdays_only {
                    "Mon–Fri"
                } else {
                    "Daily"
                },
                config.work_schedule.start_time,
                config.work_schedule.end_time
            ))
        )
    } else {
        format!("{} {}", ui.dim("○"), ui.dim("24/7 (schedule disabled)"))
    };
    report.kv("Schedule", &sched_summary);

    report.section("Resources");
    if let Some(ref u) = proc_usage {
        let thread_label = if u.threads == 1 { "thread" } else { "threads" };
        let mem_line = match u.phys_footprint_bytes {
            Some(fp) => format!(
                "{} footprint{}{} RSS{}{}",
                ui.bold(&human_bytes(fp)),
                ui.dot_sep(),
                human_bytes(u.rss_bytes),
                ui.dot_sep(),
                ui.dim(&format!("{} {}", u.threads, thread_label)),
            ),
            None => format!(
                "{} RSS{}{}",
                ui.bold(&human_bytes(u.rss_bytes)),
                ui.dot_sep(),
                ui.dim(&format!("{} {}", u.threads, thread_label)),
            ),
        };
        report.kv("Memory (RAM)", &mem_line);

        let mut cpu_parts = Vec::new();
        if let Some(cur) = u.cpu_percent_current {
            cpu_parts.push(format!("{} now", ui.bold(&format!("{:.1}%", cur))));
        }
        if let Some(avg) = u.cpu_percent_avg {
            cpu_parts.push(format!("{} avg", ui.bold(&format!("{:.2}%", avg))));
        }
        cpu_parts.push(ui.dim(&format!(
            "{} total ({} user / {} sys)",
            human_duration_secs(u.cpu_time_secs),
            human_duration_secs(u.cpu_user_secs),
            human_duration_secs(u.cpu_system_secs),
        )));
        report.kv("CPU", &cpu_parts.join(&ui.dot_sep()));

        if u.disk_read_bytes.is_some() || u.disk_write_bytes.is_some() || u.idle_wakeups.is_some() {
            let mut io_parts = Vec::new();
            if let Some(r) = u.disk_read_bytes {
                io_parts.push(format!("{} read", ui.bold(&human_bytes(r))));
            }
            if let Some(w) = u.disk_write_bytes {
                io_parts.push(format!("{} write", ui.bold(&human_bytes(w))));
            }
            if let Some(wk) = u.idle_wakeups {
                io_parts.push(ui.dim(&format!("{} idle wakeups", fmt_int(wk as i64))));
            }
            report.kv("Disk I/O", &io_parts.join(&ui.dot_sep()));
        }
    } else if running_pid.is_some() {
        report.kv("Runtime", &ui.dim("Metrics unavailable"));
    } else {
        report.kv(
            "Runtime",
            &format!("{} {}", ui.dim("○"), ui.dim("Idle (0% CPU · 0 B RAM)")),
        );
    }

    report.section_with_meta(
        "Storage",
        &format!("{} total", human_bytes(total_storage_bytes)),
    );
    let bar = ui.render_storage_bar(
        total_storage_bytes,
        stats.visual_cache_bytes,
        db_total_bytes,
        log_bytes.saturating_add(other_storage_bytes),
        34,
    );
    if total_storage_bytes > 0 {
        let fmt_pct = |b: u64| {
            let p = (b as f64 / total_storage_bytes as f64) * 100.0;
            if p > 0.0 && p < 1.0 {
                "<1%".to_string()
            } else {
                format!("{:.0}%", p)
            }
        };
        let mut legend = Vec::new();
        if stats.visual_cache_bytes > 0 {
            legend.push(format!("Visual {}", fmt_pct(stats.visual_cache_bytes)));
        }
        if db_total_bytes > 0 {
            legend.push(format!("Index {}", fmt_pct(db_total_bytes)));
        }
        if log_bytes + other_storage_bytes > 0 {
            legend.push(format!(
                "Log/Other {}",
                fmt_pct(log_bytes + other_storage_bytes)
            ));
        }
        report.line(format!("  {}  {}", bar, ui.dim(&legend.join(" · "))));
    } else {
        report.line(format!("  {}", bar));
    }

    let wal_detail = if stats.db_wal_bytes > 0 {
        format!(" · {} WAL/SHM", human_bytes(stats.db_wal_bytes))
    } else {
        String::new()
    };
    report.sub_kv(
        &ui.green("●"),
        "SQLite Index",
        &human_bytes(db_total_bytes),
        &format!(
            "{} DB{} · {} sessions",
            human_bytes(stats.db_size_bytes),
            wal_detail,
            fmt_int(stats.total_sessions)
        ),
    );
    let visual_loop_label = if !config.save_images() {
        "pure-text mode".to_string()
    } else {
        format!("{}d loop", config.image_days())
    };
    report.sub_kv(
        &ui.accent("●"),
        "Visual Cache",
        &human_bytes(stats.visual_cache_bytes),
        &format!(
            "{} frames · {} · +{} today",
            fmt_int(stats.active_frames),
            visual_loop_label,
            human_bytes(stats.today_visual_cache_bytes)
        ),
    );
    report.sub_kv(&ui.dim("●"), "Daemon Log", &human_bytes(log_bytes), "");
    if other_storage_bytes > 0 {
        report.sub_kv(
            &ui.dim("○"),
            "Other Files",
            &human_bytes(other_storage_bytes),
            "",
        );
    }

    let trust_summary = format!(
        "Local-only AES-256 DB · {} app / {} title / {} URL filters · secret redaction on · {}d cold tier",
        config.deny_apps.len(),
        config.deny_window_titles.len(),
        config.deny_url_keywords.len(),
        config.retention.cold_after_days
    );
    report.kv("Privacy & Trust", &ui.dim(&trust_summary));
    report.section("Paths");
    report.kv("Config", &ui.dim(&shorten_home(&paths.config_file)));
    report.kv("Database", &ui.dim(&shorten_home(&paths.db_file)));
    if let Some(latest) = crate::cli::update::cached_update_hint(&paths.data_dir) {
        report.kv(
            "Update",
            &format!(
                "{} {} available {}",
                ui.amber("!"),
                ui.bold(&format!("v{latest}")),
                ui.dim("(run `capy upgrade`)")
            ),
        );
    }
    report.display("Status")
}
