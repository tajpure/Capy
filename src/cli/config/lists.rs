use super::{
    add_patterns_ci, interactive_select_system_apps, remove_patterns_ci, save_and_reload_config,
};
use crate::cli::args::{AllowListAction, DenyKind, DenyListAction};
use anyhow::Result;
use capy::config::{CapyConfig, CapyPaths};
use capy::ui::Theme;
use serde_json::json;
use std::io::{self, IsTerminal};

pub(super) fn allow_list(paths: &CapyPaths, action: Option<AllowListAction>) -> Result<()> {
    let resolved = match action {
        Some(a) => a,
        None => {
            if io::stdin().is_terminal() && io::stdout().is_terminal() {
                let ui = Theme::detect();
                let original = paths.preferences()?;
                let mut config = original.clone();
                let prev_retention = config.retention_days;
                if interactive_select_system_apps(
                    &ui,
                    "Allow Apps (Whitelist)",
                    "Empty = allow all non-blocked apps · ● = running",
                    &mut config.allow_apps,
                )? {
                    let (daemon_reloaded, _) = save_and_reload_config(
                        paths.confirm_preferences(&original)?,
                        paths,
                        &config,
                        prev_retention,
                    )?;
                    if daemon_reloaded {
                        println!("   {}", ui.green("Hot-reloaded running capyd"));
                    }
                }
                return Ok(());
            }
            AllowListAction::List { json: false }
        }
    };
    match resolved {
        AllowListAction::List { json: as_json } => {
            let config = paths.preferences()?;
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "allow_apps": config.allow_apps,
                        "mode": if config.allow_apps.is_empty() { "all_except_blacklist" } else { "whitelist_only" }
                    }))?
                );
                return Ok(());
            }
            let ui = Theme::detect();
            if config.allow_apps.is_empty() {
                println!(
                    "{}  {} {}",
                    ui.dim("○"),
                    ui.bold("Allow Apps"),
                    ui.dim("· whitelist empty (all non-blacklisted apps allowed)")
                );
            } else {
                ui.print_header(
                    "Allow Apps",
                    &format!("{} rules · whitelist only", config.allow_apps.len()),
                );
                for item in &config.allow_apps {
                    println!("  {} {}", ui.green("·"), item);
                }
            }
            Ok(())
        }
        AllowListAction::Add {
            patterns,
            json: as_json,
        } => {
            let (guard, mut config) = paths.edit_preferences()?;
            let added = add_patterns_ci(&mut config.allow_apps, &patterns);
            let (daemon_reloaded, _) =
                save_and_reload_config(guard, paths, &config, config.retention_days)?;
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "ok": true,
                        "added": added,
                        "allow_apps": config.allow_apps,
                        "daemon_reloaded": daemon_reloaded,
                    }))?
                );
                return Ok(());
            }
            let ui = Theme::detect();
            println!(
                "{}  Updated {} {}",
                ui.green("✓"),
                ui.bold("allow_apps"),
                ui.dim(&format!(
                    "(+{} · {} total)",
                    added.len(),
                    config.allow_apps.len()
                ))
            );
            if daemon_reloaded {
                println!("   {}", ui.dim("Hot-reloaded running capyd"));
            }
            Ok(())
        }
        AllowListAction::Remove {
            patterns,
            json: as_json,
        } => {
            let (guard, mut config) = paths.edit_preferences()?;
            let removed = remove_patterns_ci(&mut config.allow_apps, &patterns);
            let (daemon_reloaded, _) =
                save_and_reload_config(guard, paths, &config, config.retention_days)?;
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "ok": true,
                        "removed": removed,
                        "allow_apps": config.allow_apps,
                        "daemon_reloaded": daemon_reloaded,
                    }))?
                );
                return Ok(());
            }
            let ui = Theme::detect();
            println!(
                "{}  Updated {} {}",
                ui.green("✓"),
                ui.bold("allow_apps"),
                ui.dim(&format!(
                    "-{} · {} remaining",
                    removed.len(),
                    config.allow_apps.len()
                ))
            );
            if daemon_reloaded {
                println!("   {}", ui.dim("Hot-reloaded running capyd"));
            }
            Ok(())
        }
        AllowListAction::Clear { json: as_json } => {
            let (guard, mut config) = paths.edit_preferences()?;
            let cleared = config.allow_apps.len();
            config.allow_apps.clear();
            let (daemon_reloaded, _) =
                save_and_reload_config(guard, paths, &config, config.retention_days)?;
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "ok": true,
                        "cleared": cleared,
                        "allow_apps": config.allow_apps,
                        "daemon_reloaded": daemon_reloaded,
                    }))?
                );
                return Ok(());
            }
            let ui = Theme::detect();
            println!(
                "{}  Cleared {} {}",
                ui.green("✓"),
                ui.bold("allow_apps"),
                ui.dim(&format!(
                    "(removed {} rules · all non-blacklisted apps allowed)",
                    cleared
                ))
            );
            if daemon_reloaded {
                println!("   {}", ui.dim("Hot-reloaded running capyd"));
            }
            Ok(())
        }
    }
}
pub(super) fn deny_list(paths: &CapyPaths, action: Option<DenyListAction>) -> Result<()> {
    let resolved = match action {
        Some(a) => a,
        None => {
            if io::stdin().is_terminal() && io::stdout().is_terminal() {
                let ui = Theme::detect();
                let original = paths.preferences()?;
                let mut config = original.clone();
                let prev_retention = config.retention_days;
                if interactive_select_system_apps(
                    &ui,
                    "Deny Apps (Blacklist)",
                    "Selected apps are never captured · ● = running",
                    &mut config.deny_apps,
                )? {
                    let (daemon_reloaded, _) = save_and_reload_config(
                        paths.confirm_preferences(&original)?,
                        paths,
                        &config,
                        prev_retention,
                    )?;
                    if daemon_reloaded {
                        println!("   {}", ui.green("Hot-reloaded running capyd"));
                    }
                }
                return Ok(());
            }
            DenyListAction::List {
                kind: None,
                json: false,
            }
        }
    };
    match resolved {
        DenyListAction::List {
            kind,
            json: as_json,
        } => {
            let config = paths.effective_config()?;
            if as_json {
                let payload = match kind {
                    Some(DenyKind::App) => json!({ "deny_apps": config.deny_apps }),
                    Some(DenyKind::Title) => {
                        json!({ "deny_window_titles": config.deny_window_titles })
                    }
                    Some(DenyKind::Url) => {
                        json!({ "deny_url_keywords": config.deny_url_keywords })
                    }
                    None => json!({
                        "deny_apps": config.deny_apps,
                        "deny_window_titles": config.deny_window_titles,
                        "deny_url_keywords": config.deny_url_keywords,
                    }),
                };
                println!("{}", serde_json::to_string_pretty(&payload)?);
                return Ok(());
            }
            let ui = Theme::detect();
            let show_app = kind.is_none() || kind == Some(DenyKind::App);
            let show_title = kind.is_none() || kind == Some(DenyKind::Title);
            let show_url = kind.is_none() || kind == Some(DenyKind::Url);
            ui.print_header("Privacy Blacklist", "Never captured");
            if show_app {
                ui.print_section_with_meta(
                    "Deny Apps",
                    &format!("{} rules", config.deny_apps.len()),
                );
                for item in &config.deny_apps {
                    println!("  {} {}", ui.dim("·"), item);
                }
            }
            if show_title {
                ui.print_section_with_meta(
                    "Deny Window Titles",
                    &format!("{} rules", config.deny_window_titles.len()),
                );
                for item in &config.deny_window_titles {
                    println!("  {} {}", ui.dim("·"), item);
                }
            }
            if show_url {
                ui.print_section_with_meta(
                    "Deny URLs",
                    &format!("{} rules", config.deny_url_keywords.len()),
                );
                for item in &config.deny_url_keywords {
                    println!("  {} {}", ui.dim("·"), item);
                }
            }
            Ok(())
        }
        DenyListAction::Add {
            kind,
            patterns,
            purge,
            json: as_json,
        } => {
            let (guard, mut config) = paths.edit_preferences()?;
            let (label, kind_str, list) = match kind {
                DenyKind::App => ("deny_apps", "app", &mut config.deny_apps),
                DenyKind::Title => (
                    "deny_window_titles",
                    "title",
                    &mut config.deny_window_titles,
                ),
                DenyKind::Url => ("deny_url_keywords", "url", &mut config.deny_url_keywords),
            };
            let added = add_patterns_ci(list, &patterns);
            let total = list.len();
            let (daemon_reloaded, _) =
                save_and_reload_config(guard, paths, &config, config.retention_days)?;

            let purged_report = if purge && paths.db_file.exists() {
                let _maint = capy::maintenance::Maintenance::enter(paths)?;
                let mut db = capy::db::CapyDb::open(&paths.db_file)?;
                Some(db.purge_matching_deny(kind_str, &patterns, &paths.chunks_dir)?)
            } else {
                None
            };

            if as_json {
                let mut payload = json!({
                    "ok": true,
                    "field": label,
                    "added": added,
                    "items": match kind {
                        DenyKind::App => &config.deny_apps,
                        DenyKind::Title => &config.deny_window_titles,
                        DenyKind::Url => &config.deny_url_keywords,
                    },
                    "daemon_reloaded": daemon_reloaded,
                });
                if let Some(ref rep) = purged_report {
                    payload["purged_sessions"] = json!(rep.deleted_sessions);
                    payload["purged_frame_files"] = json!(rep.deleted_frame_files);
                }
                println!("{}", serde_json::to_string_pretty(&payload)?);
                return Ok(());
            }
            let ui = Theme::detect();
            println!(
                "{}  Updated {} {}",
                ui.green("✓"),
                ui.bold(label),
                ui.dim(&format!("(+{} · {} total)", added.len(), total))
            );
            if daemon_reloaded {
                println!("   {}", ui.dim("Hot-reloaded running capyd"));
            }
            if let Some(rep) = purged_report {
                println!(
                    "   {} Purged {} matching sessions ({} frame files)",
                    ui.green("✓"),
                    ui.bold(&rep.deleted_sessions.to_string()),
                    rep.deleted_frame_files
                );
            }
            Ok(())
        }
        DenyListAction::Remove {
            kind,
            patterns,
            json: as_json,
        } => {
            let (guard, mut config) = paths.edit_preferences()?;
            let (label, list) = match kind {
                DenyKind::App => ("deny_apps", &mut config.deny_apps),
                DenyKind::Title => ("deny_window_titles", &mut config.deny_window_titles),
                DenyKind::Url => ("deny_url_keywords", &mut config.deny_url_keywords),
            };
            let removed = remove_patterns_ci(list, &patterns);
            let total = list.len();
            let (daemon_reloaded, _) =
                save_and_reload_config(guard, paths, &config, config.retention_days)?;
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "ok": true,
                        "field": label,
                        "removed": removed,
                        "items": match kind {
                            DenyKind::App => &config.deny_apps,
                            DenyKind::Title => &config.deny_window_titles,
                            DenyKind::Url => &config.deny_url_keywords,
                        },
                        "daemon_reloaded": daemon_reloaded,
                    }))?
                );
                return Ok(());
            }
            let ui = Theme::detect();
            println!(
                "{}  Updated {} {}",
                ui.green("✓"),
                ui.bold(label),
                ui.dim(&format!("-{} · {} remaining", removed.len(), total))
            );
            if daemon_reloaded {
                println!("   {}", ui.dim("Hot-reloaded running capyd"));
            }
            Ok(())
        }
        DenyListAction::Clear {
            kind,
            json: as_json,
        } => {
            let (guard, mut config) = paths.edit_preferences()?;
            match kind {
                Some(DenyKind::App) => config.deny_apps.clear(),
                Some(DenyKind::Title) => config.deny_window_titles.clear(),
                Some(DenyKind::Url) => config.deny_url_keywords.clear(),
                None => {
                    config.deny_apps.clear();
                    config.deny_window_titles.clear();
                    config.deny_url_keywords.clear();
                }
            }
            let (daemon_reloaded, _) =
                save_and_reload_config(guard, paths, &config, config.retention_days)?;
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "ok": true,
                        "deny_apps": config.deny_apps,
                        "deny_window_titles": config.deny_window_titles,
                        "deny_url_keywords": config.deny_url_keywords,
                        "daemon_reloaded": daemon_reloaded,
                    }))?
                );
                return Ok(());
            }
            let ui = Theme::detect();
            println!("{}  Cleared requested blacklist rules.", ui.green("✓"));
            if daemon_reloaded {
                println!("   {}", ui.dim("Hot-reloaded running capyd"));
            }
            Ok(())
        }
        DenyListAction::Reset {
            kind,
            json: as_json,
        } => {
            let (guard, mut config) = paths.edit_preferences()?;
            let defaults = CapyConfig::default();
            match kind {
                Some(DenyKind::App) => config.deny_apps = defaults.deny_apps,
                Some(DenyKind::Title) => config.deny_window_titles = defaults.deny_window_titles,
                Some(DenyKind::Url) => config.deny_url_keywords = defaults.deny_url_keywords,
                None => {
                    config.deny_apps = defaults.deny_apps;
                    config.deny_window_titles = defaults.deny_window_titles;
                    config.deny_url_keywords = defaults.deny_url_keywords;
                }
            }
            let (daemon_reloaded, _) =
                save_and_reload_config(guard, paths, &config, config.retention_days)?;
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "ok": true,
                        "deny_apps": config.deny_apps,
                        "deny_window_titles": config.deny_window_titles,
                        "deny_url_keywords": config.deny_url_keywords,
                        "daemon_reloaded": daemon_reloaded,
                    }))?
                );
                return Ok(());
            }
            let ui = Theme::detect();
            println!(
                "{}  Restored default privacy blacklist {}",
                ui.green("✓"),
                ui.dim(&format!(
                    "({} apps · {} titles · {} URLs)",
                    config.deny_apps.len(),
                    config.deny_window_titles.len(),
                    config.deny_url_keywords.len()
                ))
            );
            if daemon_reloaded {
                println!("   {}", ui.dim("Hot-reloaded running capyd"));
            }
            Ok(())
        }
    }
}
