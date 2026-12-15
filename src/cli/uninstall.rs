//! `capy uninstall`: undo what Capy changed outside its own binaries.
//!
//! The default run is conservative. It stops capture, removes Capy's entry from AI
//! client MCP configs and unloads the optional LaunchAgent. Saved history, config
//! and the Keychain key are removed only with `--purge` and an explicit confirmation.
use crate::cli::args::UninstallArgs;
use crate::cli::daemon::resolve_sibling_capyd;
use crate::cli::prompt_line;
use anyhow::{bail, Result};
use capy::config::CapyPaths;
use capy::daemon::{read_running_pid, request_daemon_stop};
use capy::init::{
    configure_mcp_clients, discover_installed_skills, discover_mcp_clients, remove_skill,
    SkillTarget,
};
use capy::ui::{shorten_home, Theme};
use serde::Serialize;
use std::fs;
use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

const LAUNCH_AGENT: &str = "Library/LaunchAgents/com.capy.daemon.plist";

#[derive(Serialize, Default)]
struct Report {
    dry_run: bool,
    purge: bool,
    daemon_stopped: bool,
    revoked_clients: Vec<String>,
    removed_skills: Vec<String>,
    launch_agent_removed: bool,
    data_removed: bool,
    config_removed: bool,
    /// removed | not_found | skipped_env_key | kept | failed
    keychain_key: &'static str,
    manual_steps: Vec<String>,
    warnings: Vec<String>,
}

struct Plan {
    daemon_running: bool,
    clients: Vec<(String, String)>,
    skills: Vec<SkillTarget>,
    launch_agent: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    config_file: Option<PathBuf>,
}

pub(super) fn cmd_uninstall(paths: &CapyPaths, args: UninstallArgs) -> Result<()> {
    let UninstallArgs {
        purge,
        dry_run,
        yes,
        json,
    } = args;
    if json && !dry_run && !yes {
        bail!("`capy uninstall --json` requires --yes, or use --dry-run to preview");
    }
    let home = dirs::home_dir().ok_or_else(|| anyhow::anyhow!("Cannot resolve home directory"))?;
    let ui = Theme::detect();

    let plan = Plan {
        daemon_running: read_running_pid(&paths.pid_file).is_some(),
        clients: discover_mcp_clients(&home)
            .into_iter()
            .filter(|c| c.mcp_enabled)
            .map(|c| (c.id, c.agent_name))
            .collect(),
        skills: discover_installed_skills(&home),
        launch_agent: Some(home.join(LAUNCH_AGENT)).filter(|p| p.exists()),
        data_dir: purge.then(|| paths.data_dir.clone()).filter(|p| p.exists()),
        config_file: purge
            .then(|| paths.config_file.clone())
            .filter(|p| p.exists()),
    };

    let mut report = Report {
        dry_run,
        purge,
        keychain_key: "kept",
        manual_steps: manual_steps(purge),
        ..Report::default()
    };

    if !json {
        print_plan(&ui, &plan, paths, purge, dry_run);
    }
    if dry_run {
        finish(&ui, &report, json)?;
        return Ok(());
    }
    if !yes && !confirm(purge)? {
        println!("  {}", ui.dim("Cancelled. Nothing was changed."));
        return Ok(());
    }

    // Validate the destructive target before touching anything.
    if purge {
        if let Some(dir) = &plan.data_dir {
            validate_data_dir(dir, &home)?;
        }
    }

    // 1. A KeepAlive LaunchAgent would respawn the daemon, so remove it first.
    if let Some(plist) = &plan.launch_agent {
        let _ = Command::new("launchctl")
            .arg("unload")
            .arg(plist)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        match fs::remove_file(plist) {
            Ok(()) => report.launch_agent_removed = true,
            Err(e) => report
                .warnings
                .push(format!("Could not remove {}: {e}", plist.display())),
        }
    }

    // 2. Stop capture.
    if plan.daemon_running {
        request_daemon_stop(&paths.pid_file)?;
        for _ in 0..50 {
            if read_running_pid(&paths.pid_file).is_none() {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        if read_running_pid(&paths.pid_file).is_some() {
            let msg = "capyd is still running (managed by launchd or Homebrew Services). Run `brew services stop capy`, then retry.";
            if purge {
                bail!("{msg} No data was deleted.");
            }
            report.warnings.push(msg.to_string());
        } else {
            report.daemon_stopped = true;
        }
    }

    // 3. Remove only Capy's entry from AI client MCP configs.
    if !plan.clients.is_empty() {
        let ids: Vec<String> = plan.clients.iter().map(|(id, _)| id.clone()).collect();
        let bin = resolve_sibling_capyd().or_else(|_| std::env::current_exe())?;
        match configure_mcp_clients(&home, &bin, None, None, &[], &ids, false) {
            Ok(outcomes) => {
                report.revoked_clients = outcomes
                    .into_iter()
                    .filter(|o| o.action == "revoked")
                    .map(|o| o.agent_name)
                    .collect();
            }
            Err(e) => report
                .warnings
                .push(format!("Could not update some AI client configs: {e:#}")),
        }
    }

    // 3b. Remove installed Capy Agent Skills from known client directories.
    for skill in &plan.skills {
        match remove_skill(&skill.path) {
            Ok(true) => report.removed_skills.push(shorten_home(&skill.path)),
            Ok(false) => {}
            Err(e) => report.warnings.push(format!(
                "Could not remove Agent Skill {}: {e:#}",
                shorten_home(&skill.path)
            )),
        }
    }

    // 4. Optional purge. The Keychain key goes last, and only after the data is gone.
    if purge {
        let account = capy::db::db_key_account(&paths.db_file);
        let mut data_ok = true;
        if let Some(dir) = &plan.data_dir {
            match fs::remove_dir_all(dir) {
                Ok(()) => report.data_removed = true,
                Err(e) => {
                    data_ok = false;
                    report
                        .warnings
                        .push(format!("Could not delete {}: {e}", dir.display()));
                }
            }
        }
        if let Some(cfg) = &plan.config_file {
            let lock = cfg.with_added_extension("lock");
            let _ = fs::remove_file(&lock);
            match fs::remove_file(cfg) {
                Ok(()) => {
                    report.config_removed = true;
                    if let Some(parent) = cfg.parent() {
                        let _ = fs::remove_dir(parent); // only succeeds when empty
                    }
                }
                Err(e) => report
                    .warnings
                    .push(format!("Could not delete {}: {e}", cfg.display())),
            }
        }
        report.keychain_key = if !data_ok {
            "kept"
        } else if std::env::var("CAPY_DB_KEY").is_ok_and(|k| !k.trim().is_empty()) {
            "skipped_env_key"
        } else {
            match capy::db::delete_db_key(&account) {
                Ok(true) => "removed",
                Ok(false) => "not_found",
                Err(e) => {
                    report
                        .warnings
                        .push(format!("Could not remove the Keychain key: {e:#}"));
                    "failed"
                }
            }
        };
    }

    finish(&ui, &report, json)
}

fn print_plan(ui: &Theme, plan: &Plan, paths: &CapyPaths, purge: bool, dry_run: bool) {
    ui.print_header(
        "Capy uninstall",
        if dry_run {
            "Dry run: nothing will be changed"
        } else if purge {
            "Remove Capy and ALL saved data"
        } else {
            "Disconnect Capy and keep saved data"
        },
    );
    let line = |what: String| println!("  {} {}", ui.dim("•"), what);
    if plan.daemon_running {
        line("Stop the running capyd capture daemon".into());
    }
    if let Some(p) = &plan.launch_agent {
        line(format!("Unload and remove LaunchAgent {}", shorten_home(p)));
    }
    if plan.clients.is_empty() {
        line("No AI clients have Capy MCP access enabled".into());
    } else {
        let names: Vec<&str> = plan.clients.iter().map(|(_, n)| n.as_str()).collect();
        line(format!("Remove Capy MCP access from: {}", names.join(", ")));
    }
    if !plan.skills.is_empty() {
        let paths: Vec<String> = plan.skills.iter().map(|s| shorten_home(&s.path)).collect();
        line(format!(
            "Remove Capy Agent Skill from: {}",
            paths.join(", ")
        ));
    }
    if purge {
        line(format!(
            "Delete all saved history in {}",
            shorten_home(&paths.data_dir)
        ));
        line(format!(
            "Delete config {}",
            shorten_home(&paths.config_file)
        ));
        line("Delete the database encryption key from macOS Keychain".into());
    } else {
        line(format!(
            "Keep saved history in {} (add --purge to delete it)",
            shorten_home(&paths.data_dir)
        ));
    }
    println!();
}

fn confirm(purge: bool) -> Result<bool> {
    if !io::stdin().is_terminal() {
        bail!("Refusing to uninstall in non-interactive mode without --yes (-y). Run with --dry-run to preview.");
    }
    let prompt = if purge {
        "Type 'DELETE ALL' to permanently remove Capy and all saved data: "
    } else {
        "Proceed? [y/N]: "
    };
    let Some(answer) = prompt_line(prompt)? else {
        return Ok(false);
    };
    Ok(if purge {
        answer == "DELETE ALL"
    } else {
        matches!(answer.to_lowercase().as_str(), "y" | "yes")
    })
}

/// Refuse anything that is not clearly a Capy data directory.
fn validate_data_dir(dir: &Path, home: &Path) -> Result<()> {
    if fs::symlink_metadata(dir)?.file_type().is_symlink() {
        bail!(
            "Refusing to delete symlinked data directory {}",
            dir.display()
        );
    }
    let canon = fs::canonicalize(dir)?;
    let is_home = fs::canonicalize(home).is_ok_and(|h| h == canon);
    if canon.parent().is_none() || is_home {
        bail!("Refusing to delete {}", canon.display());
    }
    let looks_like_capy = ["capy.db", "capyd.pid", "capture.lock", "chunks"]
        .iter()
        .any(|name| canon.join(name).exists());
    if !looks_like_capy {
        bail!(
            "{} does not look like a Capy data directory. Remove it manually if you really intend to.",
            canon.display()
        );
    }
    Ok(())
}

fn manual_steps(purge: bool) -> Vec<String> {
    let mut steps = Vec::new();
    if !purge {
        steps.push(
            "Saved history is kept. Run `capy uninstall --purge` before removing the binaries to also delete it and its Keychain key.".to_string(),
        );
    }
    let exe = std::env::current_exe().ok();
    let canon = exe.as_deref().and_then(|p| fs::canonicalize(p).ok());
    let text = [exe.as_deref(), canon.as_deref()]
        .into_iter()
        .flatten()
        .map(|p| p.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ");
    if text.contains("/Cellar/") || text.contains("/homebrew/") {
        steps.push("Remove the binaries: `brew uninstall capy`".to_string());
    } else if text.contains("node_modules") {
        steps.push("Remove the binaries: `npm uninstall -g capy-cli`".to_string());
    } else if let Some(dir) = exe.as_deref().and_then(Path::parent) {
        let items: Vec<String> = [
            "capy",
            "capyd",
            "Capy.app",
            "CapydMenu.app",
            "CapyShuttle.app",
        ]
        .iter()
        .map(|n| dir.join(n))
        .filter(|p| p.exists())
        .map(|p| shorten_home(&p))
        .collect();
        if !items.is_empty() {
            steps.push(format!("Remove the binaries: `rm -rf {}`", items.join(" ")));
        }
    }
    steps.push(
        "Remove Capy, capyd and your terminal from System Settings → Privacy & Security → Screen Recording and Accessibility (macOS does not let apps revoke these)."
            .to_string(),
    );
    steps.push(
        "If you installed the Capy Agent Skill in another location, delete its `capy` folder from that client's skills directory.".to_string(),
    );
    steps
}

fn finish(ui: &Theme, report: &Report, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(report)?);
        return Ok(());
    }
    if !report.dry_run {
        let ok = |what: String| println!("  {} {}", ui.green("✓"), what);
        if report.daemon_stopped {
            ok("Stopped capyd".into());
        }
        if report.launch_agent_removed {
            ok("Removed LaunchAgent".into());
        }
        if !report.revoked_clients.is_empty() {
            ok(format!(
                "Removed Capy MCP access from {}",
                report.revoked_clients.join(", ")
            ));
        }
        if !report.removed_skills.is_empty() {
            ok(format!(
                "Removed Capy Agent Skill from {}",
                report.removed_skills.join(", ")
            ));
        }
        if report.data_removed {
            ok("Deleted saved history".into());
        }
        if report.config_removed {
            ok("Deleted config".into());
        }
        match report.keychain_key {
            "removed" => ok("Deleted the encryption key from Keychain".into()),
            "not_found" => ok("No Keychain key was stored".into()),
            "skipped_env_key" => {
                ok("Keychain untouched (CAPY_DB_KEY is set in your environment)".into())
            }
            _ => {}
        }
        for w in &report.warnings {
            println!("  {} {}", ui.amber("!"), ui.amber(w));
        }
        println!();
    }
    println!("  {}", ui.bold("Still to do by hand"));
    for step in &report.manual_steps {
        println!("  {} {}", ui.dim("•"), step);
    }
    Ok(())
}
