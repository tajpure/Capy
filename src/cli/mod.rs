mod access;
mod args;
mod config;
mod daemon;
mod data;
mod doctor;
mod home;
mod onboarding;
mod query;
mod resume;
mod shuttle;
mod uninstall;
mod update;
use crate::cli::args::{Cli, Commands};
use access::{cmd_agents, cmd_mcp_access};
use anyhow::Result;
use capy::config::CapyPaths;
use capy::db::CapyDb;
use capy::mcp::run_mcp_stdio_with_config;
use capy::ui::{shorten_home, Theme};
use chrono::{Local, TimeZone};
use clap::{CommandFactory, Parser};
use config::cmd_config;
use daemon::{cmd_start, cmd_status, cmd_stop, resolve_sibling_capyd};
use data::{cmd_burn, cmd_clean, cmd_export, cmd_import, local_midnight};
use query::{cmd_audit, cmd_parse, cmd_pin, cmd_read, cmd_resume, cmd_search, cmd_timeline};
use shuttle::{cmd_shuttle, cmd_shuttle_export};
use std::io::{self, IsTerminal, Write};
use uninstall::cmd_uninstall;

pub(super) fn run() -> Result<()> {
    let cli = Cli::parse();
    let paths = CapyPaths::resolve(cli.config.as_deref(), cli.data_dir.as_deref())?;
    let Some(command) = cli.command else {
        if io::stdin().is_terminal() && io::stdout().is_terminal() {
            return home::run(&paths, cli.config.as_deref(), cli.data_dir.as_deref());
        }
        let mut help_cmd = Cli::command();
        help_cmd.print_help()?;
        println!();
        return Ok(());
    };

    match command {
        Commands::Doctor { json } => doctor::run(&paths, json),
        Commands::Setup { preview } => onboarding::setup(&paths, preview),
        Commands::Privacy { action, json } => onboarding::privacy(&paths, action, json),
        Commands::Mcp => run_mcp_via_capyd(&paths, cli.config.as_deref(), cli.data_dir.as_deref()),
        Commands::Start {
            foreground,
            request_permissions,
        } => cmd_start(
            &paths,
            cli.config.as_deref(),
            cli.data_dir.as_deref(),
            foreground,
            request_permissions,
        ),
        Commands::Stop => cmd_stop(&paths),
        Commands::Upgrade { check, json } => update::cmd_update(
            &paths,
            cli.config.as_deref(),
            cli.data_dir.as_deref(),
            check,
            json,
        ),
        Commands::Uninstall(args) => cmd_uninstall(&paths, args),
        Commands::Status { json } => cmd_status(&paths, json),
        Commands::Agents { json, snippet } => cmd_agents(
            json,
            snippet,
            cli.config.as_deref(),
            cli.data_dir.as_deref(),
        ),
        Commands::Search {
            query,
            last,
            app,
            limit,
            json,
        } => cmd_search(&paths, &query, &last, app.as_deref(), limit, json),
        Commands::Timeline {
            date,
            last,
            app,
            view,
            sort,
            limit,
            json,
        } => cmd_timeline(
            &paths,
            date.as_deref(),
            last.as_deref(),
            app.as_deref(),
            view,
            sort,
            limit,
            json,
        ),
        Commands::Read { session_id, json } => cmd_read(&paths, session_id, json),
        Commands::Burn { last, json } => cmd_burn(&paths, &last, json),
        Commands::Export(args) => cmd_export(&paths, args),
        Commands::Backup {
            output,
            encrypt,
            plaintext,
            verify,
            json,
        } => {
            let protect = encrypt || (verify.is_none() && !plaintext);
            data::backup(&paths, output.as_deref(), protect, verify.as_deref(), json)
        }
        Commands::Import {
            source,
            merge: _,
            restore_config,
            skip_images,
            allow_duplicates,
            dry_run,
            json,
        } => cmd_import(
            &paths,
            &source,
            skip_images,
            allow_duplicates,
            dry_run,
            restore_config,
            json,
        ),
        Commands::Clean(args) => cmd_clean(&paths, args),
        Commands::Resume {
            query,
            topic,
            from,
            window,
            lookback_days,
            json,
        } => cmd_resume(
            &paths,
            query.as_deref().unwrap_or(""),
            from.as_deref(),
            topic,
            window.as_deref(),
            lookback_days,
            json,
        ),
        Commands::Shuttle { session, frame } => cmd_shuttle(&paths, session, frame),
        Commands::Pin {
            note,
            session,
            json,
        } => cmd_pin(&paths, note.as_deref(), session, json),
        Commands::Parse { session, raw, json } => cmd_parse(&paths, session, raw, json),
        Commands::Audit {
            limit,
            json,
            details,
        } => cmd_audit(&paths, limit, json, details),
        Commands::Mode(args) => config::mode::run(&paths, args),
        Commands::Config { action } => cmd_config(&paths, action),
        Commands::ShuttleExport { action } => cmd_shuttle_export(&paths, action),
    }
}

/// Initialize local storage for commands that require it.
/// "First run" is keyed on the encrypted DB: a missing `capy.db` means this data dir was never set up.
fn ensure_initialized(paths: &CapyPaths) -> Result<()> {
    if paths.db_file.exists() {
        return Ok(());
    }
    paths.ensure_dirs()?;
    let _ = paths.initialize_config()?;
    let _ = CapyDb::open(&paths.db_file)?;

    if io::stderr().is_terminal() {
        let ui = Theme::detect();
        eprintln!(
            "  {} {}",
            ui.green("✓"),
            ui.bold("First run: Capy initialized automatically")
        );
        eprintln!(
            "    {}  {}",
            ui.dim("Config  "),
            ui.dim(&shorten_home(&paths.config_file))
        );
        eprintln!(
            "    {}  {}{}{}",
            ui.dim("Database"),
            ui.dim(&shorten_home(&paths.db_file)),
            ui.dot_sep(),
            ui.green("SQLCipher AES-256 + Keychain ACL")
        );
        eprintln!(
            "    {}  {}  {}",
            ui.dim("Next    "),
            ui.bold("capy"),
            ui.dim("(open interactive menu to start capture and manage agent access)")
        );
        eprintln!();
    }
    Ok(())
}

fn prompt_line(prompt: &str) -> Result<Option<String>> {
    if capy::ui::MenuSession::active() {
        return capy::ui::MenuSession::read_line(prompt);
    }
    print!("{}", prompt);
    io::stdout().flush()?;
    let mut line = String::new();
    let n = io::stdin().read_line(&mut line)?;
    if n == 0 {
        return Ok(None);
    }
    Ok(Some(line.trim().to_string()))
}

fn run_mcp_via_capyd(
    paths: &CapyPaths,
    custom_cfg: Option<&std::path::Path>,
    custom_data: Option<&std::path::Path>,
) -> Result<()> {
    if let Ok(capyd_bin) = resolve_sibling_capyd() {
        if capyd_bin.file_name().and_then(|s| s.to_str()) == Some("capyd") {
            use std::os::unix::process::CommandExt;
            let mut cmd = std::process::Command::new(&capyd_bin);
            if let Some(cfg) = custom_cfg {
                cmd.arg("--config").arg(cfg);
            }
            if let Some(data) = custom_data {
                cmd.arg("--data-dir").arg(data);
            }
            cmd.arg("mcp");
            let err = cmd.exec();
            return Err(anyhow::anyhow!(
                "Failed to exec {} mcp: {err}",
                capyd_bin.display()
            ));
        }
    }
    run_mcp_stdio_with_config(&paths.db_file, Some(&paths.config_file))
}

fn fmt_local_ts(ts: i64) -> String {
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_else(|| ts.to_string())
}
