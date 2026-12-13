use anyhow::Result;
use capy::config::CapyPaths;
use capy::daemon::{active_daemon_pid, run_capture};
use capy::mcp::run_mcp_stdio_with_config;
use std::path::PathBuf;

#[derive(clap::Parser)]
#[command(version, styles = capy::ui::clap_styles())]
struct Args {
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    /// Prompt once for screen access on a user-initiated start.
    #[arg(long)]
    request_permissions: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(clap::Subcommand)]
enum Command {
    /// Run the Capy MCP stdio server for AI clients
    Mcp,
}

fn main() -> Result<()> {
    use clap::Parser;
    let args = Args::parse();
    let paths = CapyPaths::resolve(args.config.as_deref(), args.data_dir.as_deref())?;

    if matches!(args.command, Some(Command::Mcp)) {
        return run_mcp_stdio_with_config(&paths.db_file, Some(&paths.config_file));
    }

    paths.ensure_dirs()?;

    if let Some(existing_pid) = active_daemon_pid(&paths.pid_file) {
        if existing_pid as u32 != std::process::id() {
            capy::macos_apps::ensure_menu_bar(&paths);
            eprintln!("[capyd] already running with pid {}", existing_pid);
            return Ok(());
        }
    }

    run_capture(paths, args.request_permissions)
}
