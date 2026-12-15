use crate::cli::args::ShuttleExportAction;
use anyhow::{anyhow, Context, Result};
use capy::config::CapyPaths;
use capy::daemon::request_daemon_flush;
use capy::db::CapyDb;
use capy::macos_apps::locate_shuttle_app;
use capy::ui::{shorten_home, Theme};
use std::io::{self, Write};
use std::process::Command;

pub(super) fn cmd_shuttle(
    paths: &CapyPaths,
    session_id: Option<i64>,
    frame_id: Option<i64>,
) -> Result<()> {
    request_daemon_flush(&paths.pid_file);
    let app_bundle = locate_shuttle_app()?;
    capy::macos_apps::register_shuttle_app(&app_bundle);
    let current_exe = std::env::current_exe().ok();

    let mut cmd = Command::new("open");
    cmd.arg("--env")
        .arg(format!(
            "CAPY_CONFIG_PATH={}",
            std::path::absolute(&paths.config_file)?.display()
        ))
        .arg("--env")
        .arg(format!(
            "CAPY_DATA_DIR={}",
            std::path::absolute(&paths.data_dir)?.display()
        ));
    if let Some(exe) = current_exe {
        cmd.arg("--env").arg(format!("CAPY_BIN={}", exe.display()));
    }
    if let Some(sid) = session_id {
        cmd.arg("--env").arg(format!("CAPY_TARGET_SESSION={sid}"));
    }
    if let Some(fid) = frame_id {
        cmd.arg("--env").arg(format!("CAPY_TARGET_FRAME={fid}"));
    }
    cmd.arg("-a").arg(&app_bundle);
    let deeplink = session_id.map(|sid| match frame_id {
        Some(fid) => format!("capy://session/{sid}?frame={fid}"),
        None => format!("capy://session/{sid}"),
    });
    if let Some(ref url) = deeplink {
        cmd.arg(url);
    }
    let status = cmd
        .status()
        .with_context(|| format!("Failed to launch {}", app_bundle.display()))?;

    if !status.success() {
        return Err(anyhow!("macOS `open` exited with status {}", status));
    }
    let ui = Theme::detect();
    println!(
        "{}  {} {}",
        ui.green("✓"),
        ui.bold("Launched Capy Shuttle"),
        ui.dim(&match deeplink {
            Some(url) => format!("({url})"),
            None => format!("({})", shorten_home(&app_bundle)),
        })
    );
    Ok(())
}

pub(super) fn cmd_shuttle_export(paths: &CapyPaths, action: ShuttleExportAction) -> Result<()> {
    let db = CapyDb::open_read_only(&paths.db_file)?;
    match action {
        ShuttleExportAction::Frames => {
            use std::io::BufRead;
            let mut out = io::stdout().lock();
            for line in io::stdin().lock().lines() {
                let id = line?.parse::<i64>()?;
                // An absent or unauthenticated frame has an empty response.
                let image = db.frame_bytes(id).unwrap_or_default();
                out.write_all(&u32::try_from(image.len())?.to_be_bytes())?;
                out.write_all(&image)?;
                out.flush()?;
            }
        }
        ShuttleExportAction::Dates { limit, flush } => {
            if flush {
                request_daemon_flush(&paths.pid_file);
            }
            let dates = db.list_available_dates(limit)?;
            println!("{}", serde_json::to_string(&dates)?);
        }
        ShuttleExportAction::Sessions { date, query } => {
            let sessions = db.list_shuttle_sessions(&date, query.as_deref())?;
            println!("{}", serde_json::to_string(&sessions)?);
        }
    }
    Ok(())
}
