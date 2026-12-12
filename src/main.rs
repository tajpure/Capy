use anyhow::{anyhow, Context, Result};
use capy::bridge::MacOSCaptureProvider;
use capy::config::{normalize_hhmm, parse_duration_secs, CapyConfig, CapyPaths};
use capy::daemon::{
    process_rss_bytes, read_running_pid, request_daemon_flush, request_daemon_reload, DaemonEngine,
};
use capy::db::{CapyDb, NewSession};
use capy::init::auto_configure_mcp_clients;
use capy::mcp::{format_resume_bundle_markdown, run_mcp_stdio};
use capy::pipeline::estimate_tokens;
use chrono::{Local, TimeZone};
use clap::{Parser, Subcommand};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::fs::{self, OpenOptions};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

#[derive(Parser, Debug)]
#[command(
    name = "capy",
    version,
    about = "Capy — The dashcam for your Mac. Loop-recorded locally, 7-day auto-wipe, ready for any AI."
)]
struct Cli {
    /// Custom path to config.toml (defaults to ~/.config/capy/config.toml)
    #[arg(long, global = true)]
    config: Option<PathBuf>,

    /// Custom path to Capy local storage directory (defaults to ~/.local/share/capy)
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Start the background `capyd` dashcam daemon
    Start {
        /// Run in foreground instead of detaching
        #[arg(long)]
        foreground: bool,
        /// Trigger macOS Screen Recording permission prompt if not yet granted
        #[arg(long)]
        request_permissions: bool,
    },
    /// Stop the running background `capyd` daemon cleanly (flushes active session)
    Stop,
    /// Show daemon status, resident memory (RSS), today's cleaned tokens, and 7-day visual cache size
    Status {
        /// Output status as JSON
        #[arg(long)]
        json: bool,
    },
    /// Scan installed AI clients (Claude Code, Claude Desktop, Codex, Antigravity, Cursor) and register Capy MCP Server
    Init {
        /// Preview detected AI clients without modifying their config files
        #[arg(long)]
        dry_run: bool,
    },
    /// Millisecond local full-text search across screen OCR & meeting memory
    Search {
        /// Search keyword or phrase (supports 1-2 char Chinese terms & FTS5 substrings)
        query: String,
        /// Time window such as `15m`, `1h`, `24h`, `7d`, `30d`, or `all`
        #[arg(long, default_value = "7d")]
        last: String,
        /// Filter by application name or bundle ID (e.g. `WeChat`, `Chrome`, `Cursor`)
        #[arg(long)]
        app: Option<String>,
        /// Maximum results to return
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// View chronological daily activity timeline overview
    Timeline {
        /// Date in YYYY-MM-DD (defaults to today)
        #[arg(long)]
        date: Option<String>,
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Read full verbatim cleaned text of a specific session ID
    Read {
        /// Session ID to inspect
        session_id: i64,
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Burn-after-reading: immediately physically delete text records & visual/audio chunks in time window
    Burn {
        /// Duration to wipe from now backward (e.g. `15m`, `1h`, `24h`)
        #[arg(long)]
        last: String,
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Context Resume: pack tail sessions + lateral cross-app companion context for a paused task/topic
    Resume {
        /// Project, task, repo, domain, or discussion topic
        topic: String,
        /// Lateral cross-app companion time window around tail session (e.g. `10m`, `20m`)
        #[arg(long, default_value = "10m")]
        window: String,
        /// Lookback days (default: 14)
        #[arg(long, default_value_t = 14)]
        lookback_days: u32,
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Opt-in manual meeting / voice session marker & offline transcript stitching ([我]/[对方])
    Rec {
        #[command(subcommand)]
        action: RecAction,
    },
    /// Launch the native macOS SwiftUI Time Shuttle (`CapyShuttle.app`) floating visual rewind window
    Shuttle,
    /// View or update Capy settings (visual retention days, monitoring schedule) with live daemon hot-reload
    Config {
        #[command(subcommand)]
        action: Option<ConfigAction>,
    },
    /// Launch standard stdio Model Context Protocol (MCP) Server
    Mcp,
}

#[derive(Subcommand, Debug)]
enum ConfigAction {
    /// Display current Capy configuration
    Show {
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Update visual retention days and/or monitoring schedule (hot-reloads running `capyd`)
    Set {
        /// Visual snapshot retention days (e.g. `7`, `3`, `14`; `0` = pure-text mode, no images stored)
        #[arg(long)]
        retention_days: Option<u32>,
        /// Enable or disable monitoring schedule (`on`/`off` or `true`/`false`)
        #[arg(long)]
        schedule: Option<String>,
        /// Monitoring start time in 24-hour HH:MM (e.g. `09:00`)
        #[arg(long)]
        start: Option<String>,
        /// Monitoring end time in 24-hour HH:MM (e.g. `18:30`; supports overnight e.g. `22:00`..`06:00`)
        #[arg(long)]
        end: Option<String>,
        /// Restrict monitoring schedule to Monday–Friday (`true`/`false`)
        #[arg(long)]
        weekdays_only: Option<bool>,
        /// Format output as JSON
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
enum RecAction {
    /// Begin an opt-in recording marker (displays active recording indicator)
    Start {
        /// Meeting or voice note subject (e.g. "项目评审")
        #[arg(default_value = "未命名会议")]
        title: String,
    },
    /// Finish opt-in recording and stitch transcript ([我]/[对方]) onto the unified timeline
    Stop {
        /// Optional transcript lines or meeting notes to commit (or pipe via file)
        #[arg(long)]
        note: Option<String>,
        /// Optional path to a local transcript text file
        #[arg(long)]
        transcript_file: Option<PathBuf>,
    },
    /// Check current opt-in recording indicator state
    Status,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ActiveRecState {
    title: String,
    started_at: i64,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let paths = CapyPaths::resolve(cli.config.as_deref(), cli.data_dir.as_deref())?;

    match cli.command {
        Commands::Mcp => {
            paths.ensure_dirs()?;
            run_mcp_stdio(&paths.db_file)
        }
        Commands::Start {
            foreground,
            request_permissions,
        } => cmd_start(&paths, cli.config.as_deref(), cli.data_dir.as_deref(), foreground, request_permissions),
        Commands::Stop => cmd_stop(&paths),
        Commands::Status { json } => cmd_status(&paths, json),
        Commands::Init { dry_run } => {
            cmd_init(&paths, cli.config.as_deref(), cli.data_dir.as_deref(), dry_run)
        }
        Commands::Search {
            query,
            last,
            app,
            limit,
            json,
        } => cmd_search(&paths, &query, &last, app.as_deref(), limit, json),
        Commands::Timeline { date, json } => cmd_timeline(&paths, date.as_deref(), json),
        Commands::Read { session_id, json } => cmd_read(&paths, session_id, json),
        Commands::Burn { last, json } => cmd_burn(&paths, &last, json),
        Commands::Resume {
            topic,
            window,
            lookback_days,
            json,
        } => cmd_resume(&paths, &topic, &window, lookback_days, json),
        Commands::Rec { action } => cmd_rec(&paths, action),
        Commands::Shuttle => cmd_shuttle(&paths),
        Commands::Config { action } => cmd_config(&paths, action),
    }
}

fn resolve_sibling_capyd() -> Result<PathBuf> {
    let current_exe = std::env::current_exe().context("Failed to locate current `capy` binary")?;
    if let Some(dir) = current_exe.parent() {
        let candidate = dir.join("capyd");
        if candidate.exists() {
            return Ok(candidate);
        }
    }
    Ok(current_exe)
}

fn cmd_start(
    paths: &CapyPaths,
    custom_cfg: Option<&Path>,
    custom_data: Option<&Path>,
    foreground: bool,
    request_permissions: bool,
) -> Result<()> {
    paths.ensure_dirs()?;
    let config = CapyConfig::load_or_create(&paths.config_file)?;

    if request_permissions {
        let _ = MacOSCaptureProvider::request_screen_permission();
    }

    if let Some(pid) = read_running_pid(&paths.pid_file) {
        let rss_mb = process_rss_bytes(pid)
            .map(|b| b as f64 / (1024.0 * 1024.0))
            .unwrap_or(0.0);
        println!(
            "🦫 Capy daemon (`capyd`) is already running (PID: {}, RSS: {:.1} MB).",
            pid, rss_mb
        );
        return Ok(());
    }

    if foreground {
        let db = CapyDb::open(&paths.db_file)?;
        let provider = MacOSCaptureProvider::new();
        let mut engine = DaemonEngine::new(config, paths.clone(), db, provider);
        return engine.run_forever();
    }

    let capyd_bin = resolve_sibling_capyd()?;
    let log_file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&paths.log_file)
        .with_context(|| format!("Failed to open daemon log {}", paths.log_file.display()))?;
    let log_err = log_file.try_clone()?;

    let mut cmd = Command::new(&capyd_bin);
    if capyd_bin.file_name().and_then(|s| s.to_str()) != Some("capyd") {
        // Fallback if invoked via merged binary name
        if let Some(c) = custom_cfg {
            cmd.arg("--config").arg(c);
        }
        if let Some(d) = custom_data {
            cmd.arg("--data-dir").arg(d);
        }
        cmd.arg("start").arg("--foreground");
    } else {
        if let Some(c) = custom_cfg {
            cmd.arg("--config").arg(c);
        }
        if let Some(d) = custom_data {
            cmd.arg("--data-dir").arg(d);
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

    let child = cmd
        .spawn()
        .with_context(|| format!("Failed to launch daemon {}", capyd_bin.display()))?;

    // Wait briefly for PID file confirmation
    for _ in 0..10 {
        thread::sleep(Duration::from_millis(80));
        if read_running_pid(&paths.pid_file).is_some() {
            break;
        }
    }

    let active_pid = read_running_pid(&paths.pid_file).unwrap_or(child.id() as i32);
    let rss_mb = process_rss_bytes(active_pid)
        .map(|b| b as f64 / (1024.0 * 1024.0))
        .unwrap_or(0.0);
    let perms = MacOSCaptureProvider::check_permissions_static().unwrap_or(
        capy::bridge::PermissionStatus {
            screen_capture: false,
            accessibility: false,
        },
    );

    println!(
        "🦫 Capy dashcam started in background (PID: {}, RSS: {:.1} MB, Loop Retention: {}d)",
        active_pid, rss_mb, config.retention_days
    );
    println!("   Config : {}", paths.config_file.display());
    println!("   Memory : {}", paths.db_file.display());
    println!("   Log    : {}", paths.log_file.display());
    if !perms.screen_capture {
        println!(
            "   ⚠️  macOS Screen Recording permission not yet granted. Grant it in System Settings -> Privacy & Security -> Screen Recording (or run `capy start --request-permissions`)."
        );
    }
    Ok(())
}

fn cmd_stop(paths: &CapyPaths) -> Result<()> {
    let Some(pid) = read_running_pid(&paths.pid_file) else {
        println!("🦫 Capy daemon (`capyd`) is not running.");
        return Ok(());
    };

    unsafe {
        libc::kill(pid, libc::SIGTERM);
    }

    for _ in 0..30 {
        thread::sleep(Duration::from_millis(100));
        if read_running_pid(&paths.pid_file).is_none() {
            println!("🦫 Capy daemon (PID: {}) stopped cleanly and flushed buffered memory.", pid);
            return Ok(());
        }
    }

    println!(
        "⚠️  Sent SIGTERM to PID {}, still shutting down (check {}).",
        pid,
        paths.log_file.display()
    );
    Ok(())
}

fn cmd_status(paths: &CapyPaths, as_json: bool) -> Result<()> {
    paths.ensure_dirs()?;
    let config = CapyConfig::load_or_create(&paths.config_file)?;
    let db = CapyDb::open(&paths.db_file)?;

    let today_naive = Local::now()
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .expect("valid midnight");
    let today_start_ts = Local
        .from_local_datetime(&today_naive)
        .earliest()
        .map(|dt| dt.timestamp())
        .unwrap_or(0);

    let stats = db.get_stats(today_start_ts, &paths.chunks_dir, &paths.audio_dir)?;
    let running_pid = read_running_pid(&paths.pid_file);
    let rss_bytes = running_pid.and_then(process_rss_bytes);
    let perms = MacOSCaptureProvider::check_permissions_static().unwrap_or(
        capy::bridge::PermissionStatus {
            screen_capture: false,
            accessibility: false,
        },
    );
    let active_rec: Option<ActiveRecState> = fs::read_to_string(&paths.rec_state_file)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok());

    if as_json {
        let payload = json!({
            "running": running_pid.is_some(),
            "pid": running_pid,
            "rss_bytes": rss_bytes,
            "rss_mb": rss_bytes.map(|b| (b as f64 / (1024.0 * 1024.0) * 100.0).round() / 100.0),
            "retention_days": config.retention_days,
            "work_schedule": config.work_schedule,
            "capture_interval_ms": config.capture_interval_ms,
            "permissions": perms,
            "recording_active": active_rec,
            "stats": stats,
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

    println!("🦫 Capy — The Dashcam for Your Mac (Zero-Cloud Local Memory)");
    match running_pid {
        Some(pid) => {
            let rss_str = rss_bytes
                .map(|b| format!("{:.2} MB", b as f64 / (1024.0 * 1024.0)))
                .unwrap_or_else(|| "unknown".to_string());
            println!("  Daemon Status       : 🟢 Running (PID: {}, Resident RAM: {})", pid, rss_str);
        }
        None => {
            println!("  Daemon Status       : ⚪ Stopped (run `capy start` to begin loop recording)");
        }
    }
    if let Some(rec) = active_rec {
        println!(
            "  Opt-in Audio Indicator: 🔴 RECORDING \"{}\" (since {})",
            rec.title,
            fmt_local_ts(rec.started_at)
        );
    }
    println!(
        "  macOS Permissions   : Screen Recording = {} | Accessibility = {}",
        if perms.screen_capture { "✅ Granted" } else { "⚠️ Not Granted" },
        if perms.accessibility { "✅ Granted" } else { "ℹ️ Optional (Fallback Active)" }
    );
    println!(
        "  Today Cleaned Memory: {} sessions | {} tokens",
        stats.today_sessions, stats.today_tokens
    );
    println!(
        "  Permanent Text Index: {} total sessions ({})",
        stats.total_sessions,
        human_bytes(stats.db_size_bytes)
    );
    println!(
        "  {}-Day Loop Cache    : {} visual frames | {} audio chunks ({})",
        config.retention_days,
        stats.active_frames,
        stats.active_audio_chunks,
        human_bytes(stats.media_cache_bytes)
    );
    let sched_summary = if config.work_schedule.enabled {
        format!(
            "🟢 Active ({} {} - {})",
            if config.work_schedule.weekdays_only {
                "Mon–Fri"
            } else {
                "Daily"
            },
            config.work_schedule.start_time,
            config.work_schedule.end_time
        )
    } else {
        "⚪ 24/7 (Schedule disabled)".to_string()
    };
    println!("  Monitor Schedule    : {}", sched_summary);
    println!("  Config File         : {}", paths.config_file.display());
    println!("  SQLite Database     : {}", paths.db_file.display());
    Ok(())
}

fn cmd_init(
    paths: &CapyPaths,
    custom_cfg: Option<&Path>,
    custom_data: Option<&Path>,
    dry_run: bool,
) -> Result<()> {
    paths.ensure_dirs()?;
    let _ = CapyConfig::load_or_create(&paths.config_file)?;
    let _ = CapyDb::open(&paths.db_file)?;

    let home = dirs::home_dir().ok_or_else(|| anyhow!("Cannot resolve user home directory"))?;
    let current_exe = std::env::current_exe().context("Failed to locate current `capy` binary")?;

    let outcomes =
        auto_configure_mcp_clients(&home, &current_exe, custom_cfg, custom_data, dry_run)?;

    println!(
        "🦫 Capy Init {} (Binary: {})",
        if dry_run { "[DRY-RUN]" } else { "Complete" },
        current_exe.display()
    );
    println!("  Local Config : {}", paths.config_file.display());
    println!("  Local Memory : {}\n", paths.db_file.display());
    println!("  AI Client MCP Auto-Discovery:");

    let mut configured_count = 0;
    for o in &outcomes {
        match o.action.as_str() {
            "configured" => {
                configured_count += 1;
                println!("    ✅ {:<15} -> configured ({})", o.agent_name, o.config_path.display());
            }
            "would_configure" => {
                configured_count += 1;
                println!(
                    "    🔎 {:<15} -> detected, would configure ({})",
                    o.agent_name,
                    o.config_path.display()
                );
            }
            _ => {
                println!("    ➖ {:<15} -> not detected on this Mac", o.agent_name);
            }
        }
    }

    if configured_count == 0 {
        println!("\n  ℹ️  No local AI client config directories found yet. You can always run `capy mcp` over stdio.");
    } else if !dry_run {
        println!(
            "\n  ✨ Ready! Restart your AI client(s) and run `capy start` to begin local loop recording."
        );
    }
    Ok(())
}

fn cmd_search(
    paths: &CapyPaths,
    query: &str,
    last: &str,
    app: Option<&str>,
    limit: usize,
    as_json: bool,
) -> Result<()> {
    request_daemon_flush(&paths.pid_file);
    let db = CapyDb::open(&paths.db_file)?;
    let since_ts = if last.eq_ignore_ascii_case("all") {
        None
    } else {
        let secs = parse_duration_secs(last)?;
        Some(Local::now().timestamp() - secs)
    };

    let hits = db.search_sessions(query, since_ts, app, limit, 160)?;

    if as_json {
        println!("{}", serde_json::to_string_pretty(&hits)?);
        return Ok(());
    }

    if hits.is_empty() {
        println!(
            "🦫 No matches for \"{}\" (window: {}{}).",
            query,
            last,
            app.map(|a| format!(", app: {}", a)).unwrap_or_default()
        );
        return Ok(());
    }

    println!(
        "🦫 Found {} matching session(s) for \"{}\":\n",
        hits.len(),
        query
    );
    for h in &hits {
        println!(
            "  [#{}] {} | {} ({}) | tokens: {}",
            h.session_id,
            fmt_local_ts(h.started_at),
            h.app_name,
            h.source_type,
            h.token_estimate
        );
        if let Some(title) = h.window_title.as_deref().filter(|t| !t.is_empty()) {
            println!("       Title : {}", title);
        }
        if let Some(url) = h.url.as_deref().filter(|u| !u.is_empty()) {
            println!("       URL   : {}", url);
        }
        println!("       Match : {}\n", h.snippet);
    }
    Ok(())
}

fn cmd_timeline(paths: &CapyPaths, date: Option<&str>, as_json: bool) -> Result<()> {
    request_daemon_flush(&paths.pid_file);
    let db = CapyDb::open(&paths.db_file)?;
    let today = Local::now().format("%Y-%m-%d").to_string();
    let target_date = date.unwrap_or(&today);

    let overview = db.get_timeline_overview(target_date)?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&overview)?);
        return Ok(());
    }

    println!(
        "🦫 Timeline Overview for {} ({} sessions, {}m active, {} tokens):\n",
        overview.date,
        overview.total_sessions,
        overview.total_active_secs / 60,
        overview.total_tokens
    );
    if overview.items.is_empty() {
        println!("  (No activity recorded on this date)");
        return Ok(());
    }
    for item in &overview.items {
        println!(
            "  {} - {} ({:>4}s) | [{}] {:<16} | {}",
            item.start_local,
            item.end_local,
            item.duration_secs,
            item.source_type,
            item.app_name,
            item.window_title.as_deref().unwrap_or("-")
        );
    }
    Ok(())
}

fn cmd_read(paths: &CapyPaths, session_id: i64, as_json: bool) -> Result<()> {
    let db = CapyDb::open(&paths.db_file)?;
    let Some(detail) = db.read_session_detail(session_id)? else {
        return Err(anyhow!("Session #{} not found", session_id));
    };

    if as_json {
        println!("{}", serde_json::to_string_pretty(&detail)?);
        return Ok(());
    }

    let s = detail.session;
    println!(
        "🦫 Session #{} | {} .. {} | {} ({})",
        s.id,
        fmt_local_ts(s.started_at),
        fmt_local_ts(s.ended_at),
        s.app_name,
        s.source_type
    );
    println!("  Bundle : {}", s.app_bundle_id);
    println!("  Title  : {}", s.window_title.as_deref().unwrap_or("-"));
    println!("  URL    : {}", s.url.as_deref().unwrap_or("-"));
    println!("  Anchor : {}", s.context_anchor.as_deref().unwrap_or("-"));
    println!(
        "  Tokens : {} | 7-Day Visual Snapshots: {}",
        s.token_estimate,
        detail.frames.len()
    );
    println!("------------------------------------------------------------");
    println!("{}", s.content);
    Ok(())
}

fn cmd_burn(paths: &CapyPaths, last: &str, as_json: bool) -> Result<()> {
    let dur_secs = parse_duration_secs(last)?;
    let now_ts = Local::now().timestamp();
    let since_ts = now_ts - dur_secs;

    let mut db = CapyDb::open(&paths.db_file)?;
    let report = db.burn_since(since_ts)?;

    if as_json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    println!(
        "🔥 Burned memory from the last {} (since {}):",
        last,
        fmt_local_ts(since_ts)
    );
    println!("   - Deleted text sessions   : {}", report.deleted_sessions);
    println!(
        "   - Deleted visual frames   : {} rows ({} snapshot files unlinked)",
        report.deleted_frame_rows, report.deleted_frame_files
    );
    println!(
        "   - Deleted audio chunks    : {} rows ({} audio files unlinked)",
        report.deleted_audio_rows, report.deleted_audio_files
    );
    Ok(())
}

fn cmd_resume(
    paths: &CapyPaths,
    topic: &str,
    window: &str,
    lookback_days: u32,
    as_json: bool,
) -> Result<()> {
    request_daemon_flush(&paths.pid_file);
    let win_secs = parse_duration_secs(window)?;
    let win_mins = ((win_secs + 59) / 60).clamp(1, 180) as u32;
    let now_ts = Local::now().timestamp();

    let db = CapyDb::open(&paths.db_file)?;
    let bundle = db.resume_context(topic, lookback_days, win_mins, now_ts)?;

    if as_json {
        println!("{}", serde_json::to_string_pretty(&bundle)?);
        return Ok(());
    }

    println!("{}", format_resume_bundle_markdown(&bundle));
    Ok(())
}

fn cmd_rec(paths: &CapyPaths, action: RecAction) -> Result<()> {
    paths.ensure_dirs()?;
    match action {
        RecAction::Start { title } => {
            if paths.rec_state_file.exists() {
                let existing: ActiveRecState =
                    serde_json::from_str(&fs::read_to_string(&paths.rec_state_file)?)?;
                println!(
                    "🔴 Opt-in recording is already active: \"{}\" (started at {})",
                    existing.title,
                    fmt_local_ts(existing.started_at)
                );
                return Ok(());
            }
            let state = ActiveRecState {
                title: title.clone(),
                started_at: Local::now().timestamp(),
            };
            fs::write(&paths.rec_state_file, serde_json::to_string_pretty(&state)?)?;
            println!(
                "🔴 [REC ON] Started opt-in meeting session: \"{}\"",
                title
            );
            println!(
                "   Run `capy rec stop --note \"[我] ... / [对方] ...\"` (or `--transcript-file`) when finished to stitch onto the timeline."
            );
            Ok(())
        }
        RecAction::Stop {
            note,
            transcript_file,
        } => {
            if !paths.rec_state_file.exists() {
                println!("⚪ No active opt-in recording session.");
                return Ok(());
            }
            let state: ActiveRecState =
                serde_json::from_str(&fs::read_to_string(&paths.rec_state_file)?)?;
            let _ = fs::remove_file(&paths.rec_state_file);

            let ended_at = Local::now().timestamp().max(state.started_at + 1);
            let mut body_parts = Vec::new();
            if let Some(file_path) = transcript_file {
                let file_text = fs::read_to_string(&file_path).with_context(|| {
                    format!("Failed to read transcript file {}", file_path.display())
                })?;
                if !file_text.trim().is_empty() {
                    body_parts.push(file_text.trim().to_string());
                }
            }
            if let Some(n) = note {
                if !n.trim().is_empty() {
                    body_parts.push(n.trim().to_string());
                }
            }

            let content = if body_parts.is_empty() {
                format!("[会议标记] {}", state.title)
            } else {
                body_parts.join("\n")
            };

            let mut db = CapyDb::open(&paths.db_file)?;
            let session_id = db.insert_session_with_frames(
                &NewSession {
                    source_type: "audio".to_string(),
                    app_bundle_id: "com.capy.rec".to_string(),
                    app_name: "Capy Rec".to_string(),
                    window_title: Some(state.title.clone()),
                    url: None,
                    context_anchor: Some(format!("meeting:{}", state.title)),
                    token_estimate: estimate_tokens(&content),
                    content,
                    started_at: state.started_at,
                    ended_at,
                },
                &[],
            )?;

            println!(
                "⏹️  [REC OFF] Saved meeting session #{} (\"{}\", {}s) into unified timeline.",
                session_id,
                state.title,
                ended_at - state.started_at
            );
            Ok(())
        }
        RecAction::Status => {
            if paths.rec_state_file.exists() {
                let state: ActiveRecState =
                    serde_json::from_str(&fs::read_to_string(&paths.rec_state_file)?)?;
                let elapsed = (Local::now().timestamp() - state.started_at).max(0);
                println!(
                    "🔴 [REC ON] \"{}\" — recording for {}s (started {})",
                    state.title,
                    elapsed,
                    fmt_local_ts(state.started_at)
                );
            } else {
                println!("⚪ [REC OFF] No opt-in recording active (Capy never records audio in background without explicit trigger).");
            }
            Ok(())
        }
    }
}

fn cmd_shuttle(paths: &CapyPaths) -> Result<()> {
    request_daemon_flush(&paths.pid_file);
    let current_exe = std::env::current_exe().context("Failed to locate current `capy` binary")?;
    let exe_dir = current_exe
        .parent()
        .ok_or_else(|| anyhow!("Cannot resolve parent directory of `capy` binary"))?;

    let app_bundle = exe_dir.join("CapyShuttle.app");
    if !app_bundle.exists() {
        return Err(anyhow!(
            "CapyShuttle.app not found at {}. Build it first via `bash macos-shuttle/build_shuttle.sh`.",
            app_bundle.display()
        ));
    }

    let status = Command::new("open")
        .arg("-a")
        .arg(&app_bundle)
        .env("CAPY_DATA_DIR", &paths.data_dir)
        .env("CAPY_CONFIG_PATH", &paths.config_file)
        .status()
        .with_context(|| format!("Failed to launch {}", app_bundle.display()))?;

    if !status.success() {
        return Err(anyhow!("macOS `open` exited with status {}", status));
    }
    println!("🦫 Launched Capy 时空梭 ({})", app_bundle.display());
    Ok(())
}

fn parse_toggle_flag(raw: &str) -> Result<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "1" | "yes" | "enable" | "enabled" => Ok(true),
        "off" | "false" | "0" | "no" | "disable" | "disabled" => Ok(false),
        other => Err(anyhow!(
            "Invalid toggle value '{}': expected `on`/`off` or `true`/`false`",
            other
        )),
    }
}

fn cmd_config(paths: &CapyPaths, action: Option<ConfigAction>) -> Result<()> {
    paths.ensure_dirs()?;
    let mut config = CapyConfig::load_or_create(&paths.config_file)?;

    match action.unwrap_or(ConfigAction::Show { json: false }) {
        ConfigAction::Show { json: as_json } => {
            if as_json {
                let payload = json!({
                    "config_file": paths.config_file,
                    "retention_days": config.retention_days,
                    "capture_interval_ms": config.capture_interval_ms,
                    "ocr_level": config.ocr_level,
                    "work_schedule": config.work_schedule,
                });
                println!("{}", serde_json::to_string_pretty(&payload)?);
                return Ok(());
            }
            println!("🦫 Capy Configuration ({})", paths.config_file.display());
            if config.retention_days == 0 {
                println!("  Visual Retention : 0 days (Pure-text mode — no snapshots saved)");
            } else {
                println!(
                    "  Visual Retention : {} days (HEIC snapshots auto-wipe after {}d)",
                    config.retention_days, config.retention_days
                );
            }
            println!(
                "  Monitor Schedule : {}",
                if config.work_schedule.enabled {
                    format!(
                        "🟢 Enabled ({} {} – {})",
                        if config.work_schedule.weekdays_only {
                            "Mon–Fri"
                        } else {
                            "Daily"
                        },
                        config.work_schedule.start_time,
                        config.work_schedule.end_time
                    )
                } else {
                    format!(
                        "⚪ Disabled (24/7; saved window: {} {} – {})",
                        if config.work_schedule.weekdays_only {
                            "Mon–Fri"
                        } else {
                            "Daily"
                        },
                        config.work_schedule.start_time,
                        config.work_schedule.end_time
                    )
                }
            );
            println!("  Capture Interval : {} ms", config.capture_interval_ms);
            println!("  OCR Level        : {}", config.ocr_level);
            Ok(())
        }
        ConfigAction::Set {
            retention_days,
            schedule,
            start,
            end,
            weekdays_only,
            json: as_json,
        } => {
            if retention_days.is_none()
                && schedule.is_none()
                && start.is_none()
                && end.is_none()
                && weekdays_only.is_none()
            {
                return Err(anyhow!(
                    "No configuration fields specified. Example: `capy config set --retention-days 3 --schedule on --start 09:00 --end 18:30`"
                ));
            }

            let prev_retention = config.retention_days;
            if let Some(days) = retention_days {
                config.retention_days = days;
            }
            if let Some(raw_toggle) = schedule.as_deref() {
                config.work_schedule.enabled = parse_toggle_flag(raw_toggle)?;
            }
            if let Some(raw_start) = start.as_deref() {
                config.work_schedule.start_time = normalize_hhmm(raw_start)?;
            }
            if let Some(raw_end) = end.as_deref() {
                config.work_schedule.end_time = normalize_hhmm(raw_end)?;
            }
            if let Some(wd) = weekdays_only {
                config.work_schedule.weekdays_only = wd;
            }

            config.save_with_comments(&paths.config_file)?;
            let daemon_reloaded = request_daemon_reload(&paths.pid_file);

            // If retention decreased while daemon is stopped, purge expired media immediately
            let mut purged_files = 0usize;
            if !daemon_reloaded && config.retention_days < prev_retention && paths.db_file.exists() {
                if let Ok(mut db) = CapyDb::open(&paths.db_file) {
                    if let Ok(report) =
                        db.purge_expired_media(config.retention_days, Local::now().timestamp())
                    {
                        purged_files = report.deleted_frame_files + report.deleted_audio_files;
                    }
                }
            }

            if as_json {
                let payload = json!({
                    "ok": true,
                    "config_file": paths.config_file,
                    "retention_days": config.retention_days,
                    "work_schedule": config.work_schedule,
                    "daemon_reloaded": daemon_reloaded,
                    "purged_files": purged_files,
                });
                println!("{}", serde_json::to_string_pretty(&payload)?);
                return Ok(());
            }

            println!("✅ Updated Capy configuration ({})", paths.config_file.display());
            if config.retention_days == 0 {
                println!("  Visual Retention : 0 days (Pure-text mode)");
            } else {
                println!("  Visual Retention : {} days", config.retention_days);
            }
            println!(
                "  Monitor Schedule : {}",
                if config.work_schedule.enabled {
                    format!(
                        "🟢 Enabled ({} {} – {})",
                        if config.work_schedule.weekdays_only {
                            "Mon–Fri"
                        } else {
                            "Daily"
                        },
                        config.work_schedule.start_time,
                        config.work_schedule.end_time
                    )
                } else {
                    "⚪ Disabled (24/7)".to_string()
                }
            );
            if daemon_reloaded {
                println!("  Daemon Reload    : 🟢 Hot-reloaded running `capyd` immediately");
            } else {
                println!("  Daemon Reload    : ℹ️ `capyd` not running (will apply on next `capy start`)");
            }
            if purged_files > 0 {
                println!("  Immediate Purge  : 🧹 Removed {} expired media files", purged_files);
            }
            Ok(())
        }
    }
}

fn fmt_local_ts(ts: i64) -> String {
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_else(|| ts.to_string())
}

fn human_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{} B", bytes)
    }
}
