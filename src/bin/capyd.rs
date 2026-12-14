use anyhow::Result;
use capy::config::CapyPaths;
use capy::daemon::{active_daemon_pid, rotate_log_if_oversized, MAX_DAEMON_LOG_BYTES};
use capy::mcp::run_mcp_stdio_with_config;
use std::fs::OpenOptions;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

#[derive(clap::Parser)]
#[command(version, styles = capy::ui::clap_styles())]
struct Args {
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    /// Append stdout/stderr to this log file (used when launched via LaunchServices).
    #[arg(long)]
    log_file: Option<PathBuf>,
    /// Prompt once for screen access on a user-initiated start.
    #[arg(long)]
    request_permissions: bool,
    /// Check TCC permissions on startup without prompting and publish missing state immediately.
    #[arg(long)]
    check_permissions: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

fn redirect_logs(log_path: &Path) {
    rotate_log_if_oversized(log_path, MAX_DAEMON_LOG_BYTES);
    if let Ok(file) = OpenOptions::new().create(true).append(true).open(log_path) {
        let fd = file.as_raw_fd();
        unsafe {
            libc::dup2(fd, libc::STDOUT_FILENO);
            libc::dup2(fd, libc::STDERR_FILENO);
        }
    }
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
    if let Some(ref log_path) = args.log_file {
        redirect_logs(log_path);
    }

    if let Some(existing_pid) = active_daemon_pid(&paths.pid_file) {
        if existing_pid as u32 != std::process::id() {
            capy::macos_apps::ensure_menu_bar(&paths);
            eprintln!("[capyd] already running with pid {}", existing_pid);
            return Ok(());
        }
    }

    capy::daemon::run_capture_with_mode(
        paths,
        if args.request_permissions {
            capy::daemon::StartupPermissionMode::PromptAll
        } else if args.check_permissions {
            capy::daemon::StartupPermissionMode::CheckOnly
        } else {
            capy::daemon::StartupPermissionMode::None
        },
    )
}
