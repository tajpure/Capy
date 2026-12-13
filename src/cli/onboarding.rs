//! Commands that must also work before first launch, without creating a database.
use crate::cli::{cmd_mcp_access, cmd_start, ensure_initialized, local_midnight, prompt_line};
use anyhow::{Context, Result};
use capy::bridge::MacOSCaptureProvider;
use capy::config::{CaptureMode, CapyConfig, CapyPaths};
use capy::daemon::active_daemon_pid;
use capy::db::CapyDb;
use capy::init::discover_mcp_clients;
use capy::mcp::pause_marker;
use capy::ui::{human_bytes, shorten_home, MenuSession, Report, SelectMenuItem, Theme};
use chrono::Local;
use clap::ValueEnum;
use serde_json::json;
use std::fs::{self, OpenOptions};
use std::io::{self, IsTerminal};

pub(super) const PRIVACY_TITLE: &str = "Privacy";

#[derive(ValueEnum, Debug, Clone, Copy)]
pub enum PrivacyAction {
    /// Count saved records and show the date range without printing any content
    Inventory,
    /// Block new MCP queries, including on connected clients. Capture continues.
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
    info["daemon_running"] = json!(active_daemon_pid(&paths.pid_file).is_some());
    info["database_exists"] = json!(paths.db_file.try_exists()?);
    info["data_dir"] = json!(paths.data_dir);
    if matches!(action, Some(PrivacyAction::Inventory)) {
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
        show_capture_status(&mut report, info["daemon_running"] == true);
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
        } else {
            report.kv("Saved data", "capy privacy inventory");
        }
        report.section("Recording and retention settings");
        show_recording_rules(&mut report, &cfg);
        report.display(&format!("{PRIVACY_TITLE}  /  Saved data"))?;
        if MenuSession::active() {
            return Ok(());
        }
        println!("\n  capy stop               Stop capture, keep saved history");
        println!(
            "  capy privacy {}       {} agent queries for this data folder",
            if paused { "resume" } else { "pause " },
            if paused { "Allow" } else { "Block" }
        );
        println!("  capy                    Open Agent access to connect or disconnect agents");
        println!("  capy config show        Inspect all rules");
        println!("  capy clean --last 15m --dry-run    Preview deletion");
    }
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
    if active_daemon_pid(&paths.pid_file).is_none() {
        println!(
            "  Screen Recording and Accessibility permissions are both required for local capture."
        );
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
        let permissions = MacOSCaptureProvider::check_permissions_static()?;
        let has_screen =
            permissions.screen_capture || MacOSCaptureProvider::request_screen_permission();
        let has_ax =
            permissions.accessibility || MacOSCaptureProvider::request_accessibility_permission();
        if !has_screen || !has_ax {
            let missing = match (has_screen, has_ax) {
                (false, false) => "Screen Recording and Accessibility",
                (false, true) => "Screen Recording",
                (true, false) => "Accessibility",
                (true, true) => unreachable!(),
            };
            anyhow::bail!(
                "Enable {missing} in System Settings → Privacy & Security, reopen Terminal and run capy setup again."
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
    }
    // Pin the exact paths this user reviewed, even when a GUI client has a different environment.
    let config = std::path::absolute(&paths.config_file)?;
    let data = std::path::absolute(&paths.data_dir)?;
    cmd_mcp_access(paths, Some(&config), Some(&data))?;
    let reader = CapyDb::open_read_only(&paths.db_file)
        .context("Cannot read saved sessions. Check capy status")?;
    let sample = reader.search_sessions("", None, None, 1, 1)?;
    if sample.is_empty() {
        println!("\n  Local search is ready. No sessions saved yet.");
    } else {
        println!("\n  Local search verified against saved history.");
    }
    println!("  Once a session is saved, try searching for text you saw on screen:");
    println!("  capy search \"project name\"    Replace the example with your project name.");
    println!("  capy privacy                  Review settings or pause agent access.");
    Ok(())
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
}
