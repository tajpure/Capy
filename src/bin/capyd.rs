use anyhow::Result;
use capy::bridge::MacOSCaptureProvider;
use capy::config::{CapyConfig, CapyPaths};
use capy::daemon::{read_running_pid, DaemonEngine};
use capy::db::CapyDb;
use std::path::PathBuf;

fn main() -> Result<()> {
    let mut custom_config: Option<PathBuf> = None;
    let mut custom_data: Option<PathBuf> = None;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config" => {
                if let Some(v) = args.next() {
                    custom_config = Some(PathBuf::from(v));
                }
            }
            "--data-dir" => {
                if let Some(v) = args.next() {
                    custom_data = Some(PathBuf::from(v));
                }
            }
            _ => {}
        }
    }

    let paths = CapyPaths::resolve(custom_config.as_deref(), custom_data.as_deref())?;
    paths.ensure_dirs()?;

    if let Some(existing_pid) = read_running_pid(&paths.pid_file) {
        if existing_pid as u32 != std::process::id() {
            eprintln!("[capyd] already running with pid {}", existing_pid);
            return Ok(());
        }
    }

    let config = CapyConfig::load_or_create(&paths.config_file)?;
    let db = CapyDb::open(&paths.db_file)?;
    let provider = MacOSCaptureProvider::new();

    let mut engine = DaemonEngine::new(config, paths, db, provider);
    engine.run_forever()
}
