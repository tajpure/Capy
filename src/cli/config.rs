use crate::cli::args::{ConfigAction, ConfigPatch};
use anyhow::{anyhow, Context, Result};
use capy::config::{normalize_hhmm, CapyConfig, CapyPaths, ConfigWrite};
use capy::daemon::request_daemon_reload;
use capy::db::CapyDb;
use capy::maintenance::Maintenance;
use capy::ui::{fmt_int, shorten_home, Theme};
use chrono::Local;
use serde_json::json;
use std::fs::{self, OpenOptions};
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::process::Command;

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

fn normalize_pattern_list(items: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for raw in items {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let key = trimmed.to_lowercase();
        if seen.insert(key) {
            out.push(trimmed.to_string());
        }
    }
    out
}

fn parse_json_string_list(raw: &str, flag_name: &str) -> Result<Vec<String>> {
    let parsed: Vec<String> = serde_json::from_str(raw).with_context(|| {
        format!(
            "Invalid JSON array for `{}`: expected e.g. '[\"App1\",\"App2\"]'",
            flag_name
        )
    })?;
    Ok(normalize_pattern_list(parsed))
}

fn add_patterns_ci(list: &mut Vec<String>, incoming: &[String]) -> Vec<String> {
    let mut added = Vec::new();
    for raw in incoming {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let exists = list.iter().any(|item| item.eq_ignore_ascii_case(trimmed));
        if !exists {
            list.push(trimmed.to_string());
            added.push(trimmed.to_string());
        }
    }
    added
}

fn remove_patterns_ci(list: &mut Vec<String>, targets: &[String]) -> Vec<String> {
    let mut removed = Vec::new();
    for raw in targets {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let before = list.len();
        list.retain(|item| !item.eq_ignore_ascii_case(trimmed));
        if list.len() < before {
            removed.push(trimmed.to_string());
        }
    }
    removed
}

fn format_list_preview(items: &[String], max_show: usize) -> String {
    if items.is_empty() {
        return "(none)".to_string();
    }
    if items.len() <= max_show {
        return items.join(", ");
    }
    let head = items[..max_show].join(", ");
    format!("{}, ... (+{} more)", head, items.len() - max_show)
}

fn parse_ocr_level(raw: &str) -> Result<String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "accurate" => Ok("accurate".to_string()),
        "fast" => Ok("fast".to_string()),
        other => Err(anyhow!(
            "Invalid OCR level '{}': expected `accurate` or `fast`",
            other
        )),
    }
}

fn validate_ratio(val: f64, flag_name: &str) -> Result<f64> {
    if !val.is_finite() || !(0.0..=1.0).contains(&val) {
        return Err(anyhow!(
            "Invalid value {} for `{}`: expected a number between 0.0 and 1.0",
            val,
            flag_name
        ));
    }
    Ok(val)
}

fn save_and_reload_config(
    guard: ConfigWrite<'_>,
    paths: &CapyPaths,
    config: &CapyConfig,
    prev_retention: u32,
) -> Result<(bool, usize)> {
    guard.save(config)?;
    let daemon_reloaded = request_daemon_reload(&paths.pid_file);

    // Apply media policy when the daemon is stopped.
    let mut purged_files = 0usize;
    if !daemon_reloaded && config.retention_days < prev_retention && paths.db_file.exists() {
        let _guard = Maintenance::enter(paths)?;
        let mut db = CapyDb::open(&paths.db_file)?;
        let report = db.apply_retention(config.image_days(), 0, 0, Local::now().timestamp())?;
        purged_files = report.deleted_frame_files;
    }
    Ok((daemon_reloaded, purged_files))
}

fn cmd_config_edit(paths: &CapyPaths) -> Result<()> {
    let ui = Theme::detect();
    let editor = std::env::var("VISUAL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("EDITOR")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_else(|| "vi".to_string());

    let mut parts = editor.split_whitespace();
    let bin = parts
        .next()
        .ok_or_else(|| anyhow!("Empty $VISUAL / $EDITOR value"))?;
    let mut cmd = Command::new(bin);
    for arg in parts {
        cmd.arg(arg);
    }
    // The editor never sees the live file. Invalid changes cannot break a running daemon.
    struct Draft(PathBuf);
    impl Drop for Draft {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    let path = &paths.config_file;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension(format!("edit-{}.toml", std::process::id()));
    let snapshot = || match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    };
    let original = snapshot()?;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)?;
    let draft = Draft(temp);
    if let Some(bytes) = &original {
        file.write_all(bytes)?;
    } else {
        file.write_all(paths.preferences()?.render()?.as_bytes())?;
    }
    drop(file);
    cmd.arg(&draft.0);

    let status = cmd
        .status()
        .with_context(|| format!("Failed to launch editor `{}`", editor))?;
    if !status.success() {
        return Err(anyhow!("Editor `{}` exited with status {}", editor, status));
    }

    // Validate edited TOML before signaling daemon reload
    let edited = fs::read_to_string(&draft.0)?;
    let validated =
        CapyConfig::parse(&edited, &draft.0).context("Edited config.toml failed validation")?;
    let guard = ConfigWrite::acquire(path)?;
    anyhow::ensure!(
        snapshot()? == original,
        "Settings changed while editing. Reopen the editor and try again."
    );
    guard.publish(edited.as_bytes())?;
    let daemon_reloaded = request_daemon_reload(&paths.pid_file);

    println!(
        "{}  Validated {} {}",
        ui.green("✓"),
        ui.bold(&shorten_home(&paths.config_file)),
        ui.dim(&format!(
            "(retention {}d · {} · {} ms)",
            validated.retention_days, validated.ocr_level, validated.capture_interval_ms
        ))
    );
    if daemon_reloaded {
        println!("   {}", ui.green("Hot-reloaded running capyd"));
    } else {
        println!(
            "   {}",
            ui.dim("capyd not running (applies on next `capy start`)")
        );
    }
    Ok(())
}

mod interactive;
pub(super) mod mode;
use interactive::{cmd_config_interactive, interactive_select_system_apps};
pub(super) fn pick_setup_apps(ui: &Theme, cfg: &mut CapyConfig) -> Result<bool> {
    let _menu = capy::ui::MenuSession::enter()?;
    let items = [
        capy::ui::SelectMenuItem {
            id: "keep",
            label: "Keep current filters".into(),
            value: "All except exclusions".into(),
        },
        capy::ui::SelectMenuItem {
            id: "select",
            label: "Only selected apps".into(),
            value: "Choose apps".into(),
        },
    ];
    ui.open_page("Set up  /  Which apps can be recorded?")?;
    match ui.prompt_select_menu(&items, 0, "↑↓ Move  Enter Select  Esc Cancel")? {
        Some(0) => Ok(true),
        Some(1) => {
            let picked = interactive_select_system_apps(
                ui,
                "Select work apps",
                "Space toggles an app · Enter accepts",
                &mut cfg.allow_apps,
            )?;
            if !picked || cfg.allow_apps.is_empty() {
                println!("No apps selected. Setup cancelled without starting capture.");
                return Ok(false);
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}

pub(super) fn cmd_config(paths: &CapyPaths, action: Option<ConfigAction>) -> Result<()> {
    match action {
        None if io::stdin().is_terminal() && io::stdout().is_terminal() => {
            cmd_config_interactive(paths, &mut paths.preferences()?)
        }
        None => show_config(paths, false, None),
        Some(ConfigAction::Mode(args)) => mode::run(paths, args),
        Some(ConfigAction::Edit) => cmd_config_edit(paths),
        Some(ConfigAction::Show { json }) => show_config(paths, json, None),
        Some(ConfigAction::Set(patch)) => {
            let (guard, mut config) = paths.edit_preferences()?;
            let previous = config.retention_days;
            let json = patch.json;
            patch.apply(&mut config)?;
            let update = save_and_reload_config(guard, paths, &config, previous)?;
            show_config(paths, json, Some(update))
        }
        Some(ConfigAction::Allow { action }) => allow_list(paths, action),
        Some(ConfigAction::Deny { action }) => deny_list(paths, action),
    }
}

fn show_config(paths: &CapyPaths, as_json: bool, update: Option<(bool, usize)>) -> Result<()> {
    let config = paths.effective_config()?;
    if as_json {
        let mut payload = json!({
            "config_file": paths.config_file,
            "capture_mode": config.capture_mode,
            "save_images": config.save_images(),
            "checkpoint_secs": config.checkpoint_secs,
            "event_capture": config.event_capture,
            "capture_diagnostics": config.capture_diagnostics,
            "balanced_region_ocr": config.balanced_region_ocr,
            "retention_days": config.retention_days,
            "retention": config.retention,
            "backup": config.backup,
            "capture_interval_ms": config.capture_interval_ms,
            "ocr_level": config.ocr_level,
            "idle_threshold_secs": config.idle_threshold_secs,
            "min_frame_diff_ratio": config.min_frame_diff_ratio,
            "fullscreen_video_diff_ratio": config.fullscreen_video_diff_ratio,
            "work_schedule": config.work_schedule,
            "allow_apps": config.allow_apps,
            "deny_apps": config.deny_apps,
            "deny_window_titles": config.deny_window_titles,
            "deny_url_keywords": config.deny_url_keywords,
            "anchors": config.anchors,
            "mcp": config.mcp,
        });
        if let Some((reloaded, purged)) = update {
            payload["ok"] = json!(true);
            payload["daemon_reloaded"] = json!(reloaded);
            payload["purged_files"] = json!(purged);
        }
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(());
    }
    let ui = Theme::detect();
    ui.print_header(
        if update.is_some() {
            "Configuration Updated"
        } else {
            "Configuration"
        },
        &shorten_home(&paths.config_file),
    );
    if config.image_days() == 0 {
        ui.print_kv(
            "Visual Retention",
            &format!(
                "{} {}",
                ui.bold("0 days"),
                ui.dim("(pure-text mode · no snapshots)")
            ),
        );
    } else if !config.save_images() {
        ui.print_kv(
            "Visual Retention",
            &format!("{} days (existing images only)", config.image_days()),
        );
    } else {
        ui.print_kv(
            "Visual Retention",
            &format!(
                "{} {}",
                ui.bold(&format!("{} days", config.image_days())),
                ui.dim(&format!("(auto-wipe after {}d)", config.image_days()))
            ),
        );
    }
    let sched_val = if config.work_schedule.enabled {
        format!(
            "{} {} {}",
            ui.green("●"),
            ui.green_bold("Enabled"),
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
        format!(
            "{} {} {}",
            ui.dim("○"),
            ui.dim("Disabled"),
            ui.dim(&format!(
                "(24/7 · saved: {} {} – {})",
                if config.work_schedule.weekdays_only {
                    "Mon–Fri"
                } else {
                    "Daily"
                },
                config.work_schedule.start_time,
                config.work_schedule.end_time
            ))
        )
    };
    ui.print_kv("Monitor Schedule", &sched_val);
    ui.print_kv(
        "Capture Interval",
        &format!(
            "{} ms",
            ui.bold(&fmt_int(config.capture_interval_ms as i64))
        ),
    );
    ui.print_kv("Capture mode", config.capture_mode.label());
    ui.print_kv(
        "Change events",
        if config.event_capture { "on" } else { "off" },
    );
    ui.print_kv(
        "Checkpoint",
        &format!("{} s (0 = legacy)", config.checkpoint_secs),
    );
    ui.print_kv(
        "Diagnostics",
        if config.capture_diagnostics {
            "on"
        } else {
            "off"
        },
    );
    ui.print_kv(
        "Balanced region OCR (experimental)",
        if config.balanced_region_ocr {
            "on"
        } else {
            "off"
        },
    );
    ui.print_kv("OCR Level", &ui.bold(&config.ocr_level));
    ui.print_kv(
        "Idle Threshold",
        &ui.bold(&format!("{:.0}s", config.idle_threshold_secs)),
    );
    let mcp_shot_val = if config.mcp.include_screenshots {
        format!(
            "{} {} {}",
            ui.green("●"),
            ui.green_bold("Enabled"),
            ui.dim(&format!(
                "(max {}, {}px, q={})",
                config.mcp.max_screenshots,
                if config.mcp.screenshot_max_dimension == 0 {
                    "orig".to_string()
                } else {
                    config.mcp.screenshot_max_dimension.to_string()
                },
                config.mcp.screenshot_jpeg_quality
            ))
        )
    } else {
        format!("{} {}", ui.dim("○"), ui.dim("Disabled (text + paths only)"))
    };
    ui.print_kv("MCP Screenshots", &mcp_shot_val);

    ui.print_section("Privacy Rules");
    ui.print_kv(
        "Allow Apps",
        &if config.allow_apps.is_empty() {
            ui.dim("All apps allowed (whitelist empty)")
        } else {
            format!(
                "{} rules{}{}",
                ui.bold(&fmt_int(config.allow_apps.len() as i64)),
                ui.dot_sep(),
                ui.dim(&format_list_preview(&config.allow_apps, 6))
            )
        },
    );
    ui.print_kv(
        "Deny Apps",
        &format!(
            "{} rules{}{}",
            ui.bold(&fmt_int(config.deny_apps.len() as i64)),
            ui.dot_sep(),
            ui.dim(&format_list_preview(&config.deny_apps, 6))
        ),
    );
    ui.print_kv(
        "Deny Titles",
        &format!(
            "{} rules{}{}",
            ui.bold(&fmt_int(config.deny_window_titles.len() as i64)),
            ui.dot_sep(),
            ui.dim(&format_list_preview(&config.deny_window_titles, 6))
        ),
    );
    ui.print_kv(
        "Deny URLs",
        &format!(
            "{} rules{}{}",
            ui.bold(&fmt_int(config.deny_url_keywords.len() as i64)),
            ui.dot_sep(),
            ui.dim(&format_list_preview(&config.deny_url_keywords, 6))
        ),
    );
    if let Some((daemon_reloaded, purged_files)) = update {
        if daemon_reloaded {
            ui.print_kv(
                "Daemon Reload",
                &format!(
                    "{} {}",
                    ui.green("✓"),
                    ui.green("Hot-reloaded running capyd")
                ),
            );
        } else {
            ui.print_kv(
                "Daemon Reload",
                &ui.dim("capyd not running (applies on next `capy start`)"),
            );
        }
        if purged_files > 0 {
            ui.print_kv(
                "Immediate Purge",
                &format!(
                    "Removed {} expired media files",
                    ui.bold(&fmt_int(purged_files as i64))
                ),
            );
        }
    }
    Ok(())
}

impl ConfigPatch {
    fn apply(self, config: &mut CapyConfig) -> Result<()> {
        anyhow::ensure!(
            self != Self {
                json: self.json,
                ..Default::default()
            },
            "No configuration fields specified"
        );
        let ConfigPatch {
            mode,
            event_capture,
            checkpoint_secs,
            capture_diagnostics,
            balanced_region_ocr,
            retention_days,
            capture_interval_ms,
            ocr_level,
            idle_threshold_secs,
            min_frame_diff_ratio,
            fullscreen_video_diff_ratio,
            schedule,
            start,
            end,
            weekdays_only,
            allow_apps_json,
            deny_apps_json,
            deny_titles_json,
            deny_urls_json,
            mcp_screenshots,
            mcp_max_screenshots,
            mcp_screenshot_max_dim,
            mcp_screenshot_quality,
            json: _,
        } = self;
        if let Some(mode) = mode {
            config.capture_mode = mode;
        }
        if let Some(raw) = event_capture {
            config.event_capture = parse_toggle_flag(&raw)?;
        }
        if let Some(raw) = balanced_region_ocr {
            config.balanced_region_ocr = parse_toggle_flag(&raw)?;
        }
        if let Some(raw) = capture_diagnostics {
            config.capture_diagnostics = parse_toggle_flag(&raw)?;
        }
        if let Some(secs) = checkpoint_secs {
            config.checkpoint_secs = secs;
        }
        if let Some(days) = retention_days {
            config.set_retention_days(days)?;
        }
        if let Some(ms) = capture_interval_ms {
            if ms < 2000 {
                return Err(anyhow!(
                    "Invalid `--capture-interval-ms {}`: minimum allowed interval is 2000 ms",
                    ms
                ));
            }
            config.capture_interval_ms = ms;
        }
        if let Some(raw_level) = ocr_level.as_deref() {
            config.ocr_level = parse_ocr_level(raw_level)?;
        }
        if let Some(secs) = idle_threshold_secs {
            if !secs.is_finite() || secs <= 0.0 {
                return Err(anyhow!(
                    "Invalid `--idle-threshold-secs {}`: must be a positive number",
                    secs
                ));
            }
            config.idle_threshold_secs = secs;
        }
        if let Some(ratio) = min_frame_diff_ratio {
            config.min_frame_diff_ratio = validate_ratio(ratio, "--min-frame-diff-ratio")?;
        }
        if let Some(ratio) = fullscreen_video_diff_ratio {
            config.fullscreen_video_diff_ratio =
                validate_ratio(ratio, "--fullscreen-video-diff-ratio")?;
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
        if let Some(raw) = allow_apps_json.as_deref() {
            config.allow_apps = parse_json_string_list(raw, "--allow-apps-json")?;
        }
        if let Some(raw) = deny_apps_json.as_deref() {
            config.deny_apps = parse_json_string_list(raw, "--deny-apps-json")?;
        }
        if let Some(raw) = deny_titles_json.as_deref() {
            config.deny_window_titles = parse_json_string_list(raw, "--deny-titles-json")?;
        }
        if let Some(raw) = deny_urls_json.as_deref() {
            config.deny_url_keywords = parse_json_string_list(raw, "--deny-urls-json")?;
        }
        if let Some(raw_toggle) = mcp_screenshots.as_deref() {
            config.mcp.include_screenshots = parse_toggle_flag(raw_toggle)?;
        }
        if let Some(max_shots) = mcp_max_screenshots {
            if max_shots > 10 {
                return Err(anyhow!(
                    "Invalid `--mcp-max-screenshots {}`: maximum allowed is 10",
                    max_shots
                ));
            }
            config.mcp.max_screenshots = max_shots;
        }
        if let Some(max_dim) = mcp_screenshot_max_dim {
            config.mcp.screenshot_max_dimension = max_dim;
        }
        if let Some(quality) = mcp_screenshot_quality {
            if !(10..=100).contains(&quality) {
                return Err(anyhow!(
                    "Invalid `--mcp-screenshot-quality {}`: must be between 10 and 100",
                    quality
                ));
            }
            config.mcp.screenshot_jpeg_quality = quality;
        }

        Ok(())
    }
}

mod lists;
use lists::{allow_list, deny_list};
