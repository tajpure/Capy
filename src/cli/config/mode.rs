use super::save_and_reload_config;
use crate::cli::args::{ModeArgs, QUICK_MODES};
use anyhow::Result;
use capy::config::{CaptureMode, CapyConfig, CapyPaths, DEFAULT_RETENTION_DAYS};
use capy::ui::{MenuSession, SelectMenuItem, Theme};
use serde_json::json;
use std::io::{self, IsTerminal};

pub(in crate::cli) fn pick(ui: &Theme, config: &CapyConfig) -> Result<Option<CaptureMode>> {
    let standalone = !MenuSession::active();
    let _session = MenuSession::enter()?;
    if standalone {
        ui.open_page("Capture mode")?;
    }
    println!("  Current · {}\n", config.capture_mode.label());
    let days = match config.image_days() {
        0 => DEFAULT_RETENTION_DAYS,
        days => days,
    };
    let compact = capy::ui::terminal_columns() < 56;
    let items = QUICK_MODES.map(|mode| {
        let (title, detail) = match mode {
            CaptureMode::Full if compact => ("Full", format!("Images · {days} days")),
            CaptureMode::Balanced if compact => ("Balanced", "Text only · OCR".into()),
            CaptureMode::Lite if compact => ("Lite", "TextEdit only".into()),
            CaptureMode::Full => ("Full", format!("{days} days of images · OCR and replay")),
            CaptureMode::Balanced => ("Balanced", "Text only · OCR and Accessibility".into()),
            CaptureMode::Lite => ("Lite", "TextEdit only · no screenshots".into()),
            CaptureMode::Legacy => unreachable!(),
        };
        SelectMenuItem {
            id: mode.label(),
            label: if mode == config.capture_mode {
                format!("{title} ✓")
            } else {
                title.into()
            },
            value: detail,
        }
    });
    // On legacy installs, focus the choice closest to the existing image policy.
    let cursor = QUICK_MODES
        .iter()
        .position(|m| *m == config.capture_mode)
        .unwrap_or(usize::from(!config.save_images()));
    Ok(ui
        .prompt_select_menu(&items, cursor, "↑↓ Move  Enter Apply  Esc Cancel")?
        .map(|index| QUICK_MODES[index]))
}

pub(in crate::cli) fn apply(config: &mut CapyConfig, mode: CaptureMode) {
    if mode == CaptureMode::Full && config.image_days() == 0 {
        if config.retention_days == 0 {
            config.retention_days = DEFAULT_RETENTION_DAYS;
            config.retention.image_days = None;
        } else {
            config.retention.image_days = Some(DEFAULT_RETENTION_DAYS);
        }
    }
    config.capture_mode = mode;
}

pub(in crate::cli) fn run(paths: &CapyPaths, args: ModeArgs) -> Result<()> {
    let mut config = paths.preferences()?;
    let ui = Theme::detect();
    let mode = match args.mode {
        None if !args.json && io::stdin().is_terminal() && io::stdout().is_terminal() => {
            let Some(selected) = pick(&ui, &config)? else {
                return Ok(());
            };
            Some(selected)
        }
        mode => mode,
    };
    let reloaded = if let Some(selected) = mode {
        let guard = if args.mode.is_none() {
            paths.confirm_preferences(&config)?
        } else {
            let (guard, current) = paths.edit_preferences()?;
            config = current;
            guard
        };
        let previous = config.retention_days;
        apply(&mut config, selected);
        Some(save_and_reload_config(guard, paths, &config, previous)?.0)
    } else {
        None
    };
    if args.json {
        let mut result = json!({
            "capture_mode": config.capture_mode,
            "save_images": config.save_images(),
            "image_days": config.image_days(),
        });
        if let Some(reloaded) = reloaded {
            result["daemon_reloaded"] = json!(reloaded);
        }
        println!("{result}");
    } else {
        let snapshots = if config.save_images() {
            format!("screenshots kept for {} days", config.image_days())
        } else {
            "no new screenshots saved".into()
        };
        println!("  {} · {snapshots}", ui.bold(config.capture_mode.label()));
        if let Some(reloaded) = reloaded {
            println!(
                "  {}",
                ui.dim(if reloaded {
                    "Saved · reload requested for capyd"
                } else {
                    "Saved · applies on next start"
                })
            );
        }
    }
    if MenuSession::active() {
        ui.wait_for_back("Back")?;
    }
    Ok(())
}
