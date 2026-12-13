use super::{
    add_patterns_ci, cmd_config_edit, format_list_preview, parse_ocr_level, parse_toggle_flag,
    remove_patterns_ci, save_and_reload_config,
};
use crate::cli::{data, prompt_line};
use anyhow::Result;
use capy::bridge::MacOSCaptureProvider;
use capy::config::{normalize_hhmm, CapyConfig, CapyPaths};
use capy::privacy::wildcard_match_ci;
use capy::ui::{fmt_int, shorten_home, MultiSelectItem, SelectMenuItem, Theme};

pub(super) fn interactive_select_system_apps(
    ui: &Theme,
    title: &str,
    subtitle: &str,
    list: &mut Vec<String>,
) -> Result<bool> {
    let mut apps = MacOSCaptureProvider::list_installed_apps()?;
    if apps.is_empty() {
        println!(
            "  {}",
            ui.amber("No installed macOS applications discovered.")
        );
        return Ok(false);
    }

    let matches_app = |pat: &str, app: &capy::bridge::InstalledApp| -> bool {
        wildcard_match_ci(pat, &app.bundle_id) || wildcard_match_ci(pat, &app.name)
    };

    // Order: currently selected first, then running apps, then alphabetical by display name
    apps.sort_by(|a, b| {
        let a_sel = list.iter().any(|p| matches_app(p, a));
        let b_sel = list.iter().any(|p| matches_app(p, b));
        b_sel
            .cmp(&a_sel)
            .then_with(|| b.running.cmp(&a.running))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.bundle_id.to_lowercase().cmp(&b.bundle_id.to_lowercase()))
    });

    let initial_flags: Vec<bool> = apps
        .iter()
        .map(|app| list.iter().any(|p| matches_app(p, app)))
        .collect();

    let mut picker_items: Vec<MultiSelectItem> = apps
        .iter()
        .zip(initial_flags.iter())
        .map(|(app, &sel)| MultiSelectItem {
            label: app.name.clone(),
            detail: app.bundle_id.clone(),
            detected: app.running,
            selected: sel,
        })
        .collect();

    println!();
    ui.print_header(title, subtitle);

    let Some(final_flags) = ui.prompt_searchable_multi_select(&mut picker_items)? else {
        println!("  {}", ui.dim("Cancelled."));
        return Ok(false);
    };

    let mut changed = false;
    let mut added_count = 0usize;
    let mut removed_count = 0usize;

    // 1. Remove rules for apps that were unchecked
    for (app, (&was, &now)) in apps
        .iter()
        .zip(initial_flags.iter().zip(final_flags.iter()))
    {
        if was && !now {
            let before = list.len();
            list.retain(|pat| !matches_app(pat, app));
            if list.len() < before {
                changed = true;
                removed_count += 1;
            }
        }
    }

    // 2. Add bundle IDs for newly checked apps
    for (app, (&was, &now)) in apps
        .iter()
        .zip(initial_flags.iter().zip(final_flags.iter()))
    {
        if !was && now {
            let already_matches = list.iter().any(|pat| matches_app(pat, app));
            if !already_matches {
                list.push(app.bundle_id.clone());
                changed = true;
                added_count += 1;
            }
        }
    }

    if changed {
        println!(
            "  {} Updated app selection {}",
            ui.green("✓"),
            ui.dim(&format!(
                "(+{} / -{} · {} total rules)",
                added_count,
                removed_count,
                list.len()
            ))
        );
    } else {
        println!("  {}", ui.dim("No changes."));
    }
    Ok(changed)
}

fn interactive_edit_privacy_list(
    ui: &Theme,
    title: &str,
    list: &mut Vec<String>,
    allow_reset: Option<Vec<String>>,
) -> Result<bool> {
    println!();
    ui.print_section_with_meta(title, &format!("{} rules", list.len()));
    if list.is_empty() {
        println!("  {}", ui.dim("(empty)"));
    } else {
        for (i, item) in list.iter().enumerate() {
            println!("  {:>2}. {}", ui.dim(&(i + 1).to_string()), item);
        }
    }
    println!();
    let action_hint = if allow_reset.is_some() {
        "Commands: `add <a, b>` · `rm <a, b>` · `clear` · `reset` · Enter to go back"
    } else {
        "Commands: `add <a, b>` · `rm <a, b>` · `clear` · Enter to go back"
    };
    println!("  {}", ui.dim(action_hint));

    let Some(raw) = prompt_line(&format!("  {} ", ui.bold(">")))? else {
        return Ok(false);
    };
    if raw.is_empty() {
        return Ok(false);
    }

    let mut parts = raw.splitn(2, char::is_whitespace);
    let verb = parts.next().unwrap_or("").to_ascii_lowercase();
    let rest = parts.next().unwrap_or("").trim();

    let parse_items = |s: &str| -> Vec<String> {
        s.split(',')
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
            .collect()
    };

    match verb.as_str() {
        "add" | "+" => {
            let items = parse_items(rest);
            if items.is_empty() {
                println!(
                    "  {}",
                    ui.amber("Provide at least one pattern (comma-separated).")
                );
                return Ok(false);
            }
            let added = add_patterns_ci(list, &items);
            println!("  {} Added {} rule(s).", ui.green("✓"), added.len());
            Ok(!added.is_empty())
        }
        "rm" | "remove" | "del" | "-" => {
            let items = parse_items(rest);
            if items.is_empty() {
                println!("  {}", ui.amber("Provide at least one pattern to remove."));
                return Ok(false);
            }
            let removed = remove_patterns_ci(list, &items);
            println!("  {} Removed {} rule(s).", ui.green("✓"), removed.len());
            Ok(!removed.is_empty())
        }
        "clear" => {
            if list.is_empty() {
                println!("  {}", ui.dim("List is already empty."));
                return Ok(false);
            }
            let n = list.len();
            list.clear();
            println!("  {} Cleared {} rule(s).", ui.green("✓"), n);
            Ok(true)
        }
        "reset" => {
            if let Some(defaults) = allow_reset {
                *list = defaults;
                println!(
                    "  {} Restored {} default rule(s).",
                    ui.green("✓"),
                    list.len()
                );
                Ok(true)
            } else {
                println!("  {}", ui.amber("Reset is only available for deny lists."));
                Ok(false)
            }
        }
        _ => {
            println!(
                "  {}",
                ui.amber("Unknown command. Use `add <pattern>`, `rm <pattern>`, or `clear`.")
            );
            Ok(false)
        }
    }
}

pub(super) fn cmd_config_interactive(paths: &CapyPaths, config: &mut CapyConfig) -> Result<()> {
    let ui = Theme::detect();
    let _session = capy::ui::MenuSession::enter()?;
    let mut cursor = 0usize;

    loop {
        ui.open_page("Settings")?;
        println!("  {}\n", ui.dim(&shorten_home(&paths.config_file)));

        let retention_val = if config.image_days() == 0 {
            "Off".to_string()
        } else if !config.save_images() {
            format!("{} days · existing images only", config.image_days())
        } else {
            format!("{} days", config.image_days())
        };
        let sched_val = if config.work_schedule.enabled {
            format!(
                "Enabled ({} {} – {})",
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
                "Disabled (24/7 · saved: {} {} – {})",
                if config.work_schedule.weekdays_only {
                    "Mon–Fri"
                } else {
                    "Daily"
                },
                config.work_schedule.start_time,
                config.work_schedule.end_time
            )
        };
        let allow_val = if config.allow_apps.is_empty() {
            "All apps allowed (whitelist empty)".to_string()
        } else {
            format!(
                "{} rules · {}",
                config.allow_apps.len(),
                format_list_preview(&config.allow_apps, 4)
            )
        };
        let deny_apps_val = format!(
            "{} rules · {}",
            config.deny_apps.len(),
            format_list_preview(&config.deny_apps, 4)
        );
        let deny_titles_val = format!(
            "{} rules · {}",
            config.deny_window_titles.len(),
            format_list_preview(&config.deny_window_titles, 4)
        );
        let deny_urls_val = format!(
            "{} rules · {}",
            config.deny_url_keywords.len(),
            format_list_preview(&config.deny_url_keywords, 4)
        );

        let items = vec![
            SelectMenuItem {
                id: "mode",
                label: "Capture Mode".into(),
                value: config.capture_mode.label().into(),
            },
            SelectMenuItem {
                id: "data",
                label: "Data Management".into(),
                value: "Storage · Export · Backup · Restore · Clean".into(),
            },
            SelectMenuItem {
                id: "retention",
                label: "Visual Retention".to_string(),
                value: retention_val,
            },
            SelectMenuItem {
                id: "schedule",
                label: "Monitor Schedule".to_string(),
                value: sched_val,
            },
            SelectMenuItem {
                id: "interval",
                label: "Capture Interval".to_string(),
                value: format!("{} ms", fmt_int(config.capture_interval_ms as i64)),
            },
            SelectMenuItem {
                id: "ocr",
                label: "OCR Level".to_string(),
                value: if config.ocr_level == "fast" {
                    "fast (English-only · lowest CPU)".to_string()
                } else {
                    "accurate (CJK + English)".to_string()
                },
            },
            SelectMenuItem {
                id: "idle",
                label: "Idle Threshold".to_string(),
                value: format!("{:.0}s", config.idle_threshold_secs),
            },
            SelectMenuItem {
                id: "allow_apps",
                label: "Allow Apps".to_string(),
                value: allow_val,
            },
            SelectMenuItem {
                id: "deny_apps",
                label: "Deny Apps".to_string(),
                value: deny_apps_val,
            },
            SelectMenuItem {
                id: "deny_titles",
                label: "Deny Titles".to_string(),
                value: deny_titles_val,
            },
            SelectMenuItem {
                id: "deny_urls",
                label: "Deny URLs".to_string(),
                value: deny_urls_val,
            },
            SelectMenuItem {
                id: "editor",
                label: "Open in Editor".to_string(),
                value: shorten_home(&paths.config_file),
            },
        ];

        let Some(selected_idx) =
            ui.prompt_select_menu(&items, cursor, "↑↓ Move    Enter Edit    Esc Back")?
        else {
            return Ok(());
        };
        cursor = selected_idx;
        ui.open_page(&format!("Settings  /  {}", items[cursor].label))?;

        let original = config.clone();
        let prev_retention = config.retention_days;
        let mut changed = false;

        match items[selected_idx].id {
            "mode" => {
                super::mode::run(paths, Default::default())?;
                *config = paths.preferences()?;
            }
            "data" => {
                if let Err(err) = data::menu(paths) {
                    eprintln!("  {err:#}");
                    ui.wait_for_back("Settings")?;
                }
                *config = paths.preferences()?;
            }
            "retention" => {
                println!();
                println!(
                    "  {}",
                    ui.dim("Presets: 0 (outside Full), 1, 3, 7, 14, 30 · Enter to keep current")
                );
                if config.retention.image_days.is_some() {
                    println!(
                        "  {}",
                        ui.amber(
                            "Per-media overrides in [retention] take precedence over this default."
                        )
                    );
                }
                if let Some(raw) = prompt_line(&format!(
                    "  {} [{}]: ",
                    ui.bold("Default media retention days"),
                    config.retention_days
                ))? {
                    if !raw.is_empty() {
                        match raw.parse::<u32>() {
                            Ok(days) => {
                                config.set_retention_days(days)?;
                                changed = true;
                            }
                            Err(_) => println!("  {}", ui.amber("Invalid integer.")),
                        }
                    }
                }
            }
            "schedule" => {
                println!();
                let cur_state = if config.work_schedule.enabled {
                    "on"
                } else {
                    "off"
                };
                if let Some(raw) = prompt_line(&format!(
                    "  {} [{}]: ",
                    ui.bold("Schedule (on/off)"),
                    cur_state
                ))? {
                    if !raw.is_empty() {
                        match parse_toggle_flag(&raw) {
                            Ok(v) => {
                                config.work_schedule.enabled = v;
                                changed = true;
                            }
                            Err(e) => println!("  {}", ui.amber(&e.to_string())),
                        }
                    }
                }
                if config.work_schedule.enabled {
                    let cur_days = if config.work_schedule.weekdays_only {
                        "weekdays"
                    } else {
                        "daily"
                    };
                    if let Some(raw) = prompt_line(&format!(
                        "  {} [{}]: ",
                        ui.bold("Days (weekdays/daily)"),
                        cur_days
                    ))? {
                        match raw.to_ascii_lowercase().as_str() {
                            "" => {}
                            "weekdays" | "mon-fri" | "true" | "1" => {
                                config.work_schedule.weekdays_only = true;
                                changed = true;
                            }
                            "daily" | "all" | "false" | "0" => {
                                config.work_schedule.weekdays_only = false;
                                changed = true;
                            }
                            _ => println!("  {}", ui.amber("Expected `weekdays` or `daily`.")),
                        }
                    }
                    if let Some(raw) = prompt_line(&format!(
                        "  {} [{}]: ",
                        ui.bold("Start time (HH:MM)"),
                        config.work_schedule.start_time
                    ))? {
                        if !raw.is_empty() {
                            match normalize_hhmm(&raw) {
                                Ok(t) => {
                                    config.work_schedule.start_time = t;
                                    changed = true;
                                }
                                Err(e) => println!("  {}", ui.amber(&e.to_string())),
                            }
                        }
                    }
                    if let Some(raw) = prompt_line(&format!(
                        "  {} [{}]: ",
                        ui.bold("End time (HH:MM)"),
                        config.work_schedule.end_time
                    ))? {
                        if !raw.is_empty() {
                            match normalize_hhmm(&raw) {
                                Ok(t) => {
                                    config.work_schedule.end_time = t;
                                    changed = true;
                                }
                                Err(e) => println!("  {}", ui.amber(&e.to_string())),
                            }
                        }
                    }
                }
            }
            "interval" => {
                println!();
                if let Some(raw) = prompt_line(&format!(
                    "  {} [{}]: ",
                    ui.bold("Capture interval ms (>= 2000)"),
                    config.capture_interval_ms
                ))? {
                    if !raw.is_empty() {
                        match raw.parse::<u64>() {
                            Ok(ms) if ms >= 2000 => {
                                config.capture_interval_ms = ms;
                                changed = true;
                            }
                            Ok(_) => println!("  {}", ui.amber("Minimum interval is 2000 ms.")),
                            Err(_) => println!("  {}", ui.amber("Invalid integer.")),
                        }
                    }
                }
            }
            "ocr" => {
                println!();
                if let Some(raw) = prompt_line(&format!(
                    "  {} [{}]: ",
                    ui.bold("OCR level (accurate/fast)"),
                    config.ocr_level
                ))? {
                    if !raw.is_empty() {
                        match parse_ocr_level(&raw) {
                            Ok(lvl) => {
                                config.ocr_level = lvl;
                                changed = true;
                            }
                            Err(e) => println!("  {}", ui.amber(&e.to_string())),
                        }
                    }
                }
            }
            "idle" => {
                println!();
                if let Some(raw) = prompt_line(&format!(
                    "  {} [{:.0}]: ",
                    ui.bold("Idle threshold seconds (> 0)"),
                    config.idle_threshold_secs
                ))? {
                    if !raw.is_empty() {
                        match raw.parse::<f64>() {
                            Ok(secs) if secs.is_finite() && secs > 0.0 => {
                                config.idle_threshold_secs = secs;
                                changed = true;
                            }
                            _ => println!("  {}", ui.amber("Expected a positive number.")),
                        }
                    }
                }
            }
            "allow_apps" => {
                changed = interactive_select_system_apps(
                    &ui,
                    "Allow Apps (Whitelist)",
                    "Empty = allow all non-blocked apps · ● = running",
                    &mut config.allow_apps,
                )?;
            }
            "deny_apps" => {
                changed = interactive_select_system_apps(
                    &ui,
                    "Deny Apps (Blacklist)",
                    "Selected apps are never captured · ● = running",
                    &mut config.deny_apps,
                )?;
            }
            "deny_titles" => {
                let defaults = CapyConfig::default().deny_window_titles;
                changed = interactive_edit_privacy_list(
                    &ui,
                    "Deny Window Titles",
                    &mut config.deny_window_titles,
                    Some(defaults),
                )?;
            }
            "deny_urls" => {
                let defaults = CapyConfig::default().deny_url_keywords;
                changed = interactive_edit_privacy_list(
                    &ui,
                    "Deny URL Keywords",
                    &mut config.deny_url_keywords,
                    Some(defaults),
                )?;
            }
            "editor" => {
                println!();
                if let Err(err) = cmd_config_edit(paths) {
                    println!("  {} {}", ui.red("✗"), ui.red(&format!("{:#}", err)));
                } else {
                    *config = paths.preferences()?;
                }
            }
            _ => {}
        }

        if changed {
            let (daemon_reloaded, purged_files) = save_and_reload_config(
                paths.confirm_preferences(&original)?,
                paths,
                config,
                prev_retention,
            )?;
            let reload_note = if daemon_reloaded {
                ui.green("hot-reloaded capyd")
            } else {
                ui.dim("saved (applies on next `capy start`)")
            };
            println!("  {} Saved · {}", ui.green("✓"), reload_note);
            if purged_files > 0 {
                println!(
                    "  {} Purged {} expired media file(s)",
                    ui.green("✓"),
                    purged_files
                );
            }
        }
        if changed
            || !matches!(
                items[cursor].id,
                "mode" | "data" | "allow_apps" | "deny_apps"
            )
        {
            ui.wait_for_back("Settings")?;
        }
    }
}
