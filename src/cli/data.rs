use crate::cli::args::{CleanArgs, ExportArgs};
use crate::cli::{ensure_initialized, fmt_local_ts, prompt_line};
use anyhow::{anyhow, Context, Result};
use capy::config::{parse_duration_secs, CapyPaths};
use capy::daemon::request_daemon_reload;
use capy::db::{CapyDb, CleanFilter, ExportFilter, ImportOptions};
use capy::maintenance::Maintenance;
use capy::ui::{fmt_int, human_bytes, shorten_home, SelectMenuItem, Theme};
use chrono::{Local, NaiveDate, TimeZone};
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};

use capy::db::{archive, is_plaintext_sqlite_file};
use std::io::Read;

fn password(confirm: bool) -> Result<String> {
    if let Ok(pass) = std::env::var("CAPY_BACKUP_PASSWORD") {
        anyhow::ensure!(!pass.trim().is_empty(), "Empty backup password");
        return Ok(pass);
    }
    anyhow::ensure!(
        io::stdin().is_terminal(),
        "Set CAPY_BACKUP_PASSWORD for non-interactive encrypted backups"
    );
    let read = |message: &str| -> Result<String> {
        eprint!("{message}");
        io::stderr().flush()?;
        // Always restore terminal echo, including on EOF or read errors.
        struct Echo(libc::termios);
        impl Drop for Echo {
            fn drop(&mut self) {
                unsafe {
                    libc::tcsetattr(0, libc::TCSANOW, &self.0);
                }
            }
        }
        let mut settings = unsafe { std::mem::zeroed::<libc::termios>() };
        anyhow::ensure!(
            unsafe { libc::tcgetattr(0, &mut settings) } == 0,
            "Cannot read terminal settings"
        );
        let _echo = Echo(settings);
        settings.c_lflag &= !libc::ECHO;
        anyhow::ensure!(
            unsafe { libc::tcsetattr(0, libc::TCSANOW, &settings) } == 0,
            "Cannot hide password"
        );
        let mut line = String::new();
        io::stdin().read_line(&mut line)?;
        eprintln!();
        anyhow::ensure!(!line.trim().is_empty(), "Missing password");
        Ok(line.trim_end_matches(['\r', '\n']).to_owned())
    };
    let pass = read("Backup password: ")?;
    if confirm {
        anyhow::ensure!(
            pass == read("Confirm password: ")?,
            "Passwords did not match"
        );
    }
    Ok(pass)
}

fn archive_password(path: &Path) -> Result<Option<String>> {
    anyhow::ensure!(path.is_file(), "Archive file missing: {}", path.display());
    if is_plaintext_sqlite_file(path) {
        Ok(None)
    } else {
        Ok(Some(password(false)?))
    }
}

fn is_archive(path: &Path) -> Result<bool> {
    if path.is_dir() {
        return Ok(false);
    }
    if is_plaintext_sqlite_file(path) || path.extension().is_some_and(|ext| ext == "capybak") {
        return Ok(true);
    }
    let file = fs::File::open(path)?;
    for byte in io::BufReader::new(file).bytes() {
        let byte = byte?;
        if !byte.is_ascii_whitespace() {
            return Ok(!matches!(byte, b'{' | b'['));
        }
    }
    Ok(false)
}

pub(super) fn backup(
    paths: &CapyPaths,
    output: Option<&Path>,
    encrypt: bool,
    verify: Option<&Path>,
    json: bool,
) -> Result<()> {
    let report = if let Some(source) = verify {
        let pass = archive_password(source)?;
        anyhow::ensure!(!encrypt || pass.is_some(), "This backup is not encrypted");
        archive::verify(source, pass.as_deref())?
    } else {
        let pass = if encrypt { Some(password(true)?) } else { None };
        let default = PathBuf::from(format!(
            "capy-{}.capybak",
            Local::now().format("%Y%m%d-%H%M%S")
        ));
        ensure_initialized(paths)?;
        let _guard = Maintenance::enter(paths)?;
        CapyDb::open(&paths.db_file)?.backup(paths, output.unwrap_or(&default), pass.as_deref())?
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        let ui = Theme::detect();
        ui.print_header("Backup verified", &shorten_home(&report.path));
        ui.print_kv(
            "Protection",
            if report.encrypted {
                "SQLCipher"
            } else {
                "Unencrypted · keep private"
            },
        );
        ui.print_kv(
            "Contents",
            &format!(
                "{} sessions · {} frames · {} topics",
                report.sessions, report.frames, report.topics
            ),
        );
    }
    Ok(())
}

pub(super) fn menu(paths: &CapyPaths) -> Result<()> {
    let ui = Theme::detect();
    ensure_initialized(paths)?;
    let db = CapyDb::open(&paths.db_file)?;
    let stats = db.get_stats(0, &paths.chunks_dir)?;
    println!("  {}\n", ui.dim(&shorten_home(&paths.data_dir)));
    ui.print_kv(
        "Database",
        &human_bytes(stats.db_size_bytes + stats.db_wal_bytes),
    );
    ui.print_kv("Images", &human_bytes(stats.visual_cache_bytes));
    let cfg = paths.initialize_config()?;
    let text = match cfg.retention.text_days {
        0 => "indefinitely".to_owned(),
        days => format!("{days}d"),
    };
    ui.print_kv(
        "Retention",
        &format!("Text {text} · Images {}d", cfg.image_days()),
    );
    let schedule = match cfg.backup.interval_hours {
        0 => "Off".to_owned(),
        hours => format!("Every {hours}h · encrypted"),
    };
    ui.print_kv("Backup schedule", &schedule);
    if let Some((start, end)) = db.session_range()? {
        ui.print_kv(
            "History",
            &format!("{start} → {end} · {} sessions", stats.total_sessions),
        );
    }
    drop(db);
    let entries = [
        ("export", "Export JSON", "Plain text"),
        ("backup", "Encrypted backup", "All records and settings"),
        ("verify", "Verify backup", "Check integrity"),
        ("restore", "Restore backup", "Merge · keep local settings"),
        ("older", "Clean history", "By age"),
        ("media", "Clear media", "Keep text"),
        ("all", "Clear all history", "Delete sessions and media"),
    ];
    let items: Vec<_> = entries
        .iter()
        .map(|&(id, label, value)| SelectMenuItem {
            id,
            label: label.into(),
            value: value.into(),
        })
        .collect();
    let Some(index) =
        ui.prompt_select_menu(&items, 0, "↑↓ Navigate  |  Enter Select  |  Q Back")?
    else {
        return Ok(());
    };
    ui.open_page(&format!("Settings  /  Data  /  {}", items[index].label))?;
    run_data_action(paths, items[index].id)?;
    ui.wait_for_back("Settings")
}

fn run_data_action(paths: &CapyPaths, id: &str) -> Result<()> {
    if matches!(id, "older" | "media" | "all") {
        let age = if id == "older" {
            let Some(age) =
                prompt_line("Delete sessions older than (e.g. 30d): ")?.filter(|s| !s.is_empty())
            else {
                return Ok(());
            };
            Some(age)
        } else {
            None
        };
        return cmd_clean(
            paths,
            CleanArgs {
                older_than: age,
                media_only: id == "media",
                all: id == "all",
                ..Default::default()
            },
        );
    }
    let Some(file) = prompt_line("File path: ")?.filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let path = Path::new(&file);
    match id {
        "backup" => backup(paths, Some(path), true, None, false),
        "verify" => backup(paths, None, false, Some(path), false),
        "restore" => cmd_import(paths, path, false, false, false, false, false),
        _ => cmd_export(
            paths,
            ExportArgs {
                output: Some(path.to_owned()),
                ..Default::default()
            },
        ),
    }
}

pub(super) fn cmd_burn(paths: &CapyPaths, last: &str, as_json: bool) -> Result<()> {
    ensure_initialized(paths)?;
    let _guard = Maintenance::enter(paths)?;
    let dur_secs = parse_duration_secs(last)?;
    let now_ts = Local::now().timestamp();
    let since_ts = now_ts - dur_secs;

    let mut db = CapyDb::open(&paths.db_file)?;
    let report = db.burn_since(since_ts)?;

    if as_json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    let ui = Theme::detect();
    ui.print_header(
        "Burn",
        &format!("Last {} · since {}", last, fmt_local_ts(since_ts)),
    );
    ui.print_kv(
        "Text Sessions",
        &format!(
            "{} {}",
            ui.red_bold(&fmt_int(report.deleted_sessions as i64)),
            ui.dim("deleted")
        ),
    );
    ui.print_kv(
        "Visual Frames",
        &format!(
            "{} rows{}{}{} files removed",
            ui.red_bold(&fmt_int(report.deleted_frame_rows as i64)),
            ui.dot_sep(),
            fmt_int(report.deleted_frame_files as i64),
            ""
        ),
    );
    Ok(())
}

pub(super) fn local_midnight(date: NaiveDate) -> Result<i64> {
    Local
        .from_local_datetime(&date.and_hms_opt(0, 0, 0).unwrap())
        .earliest()
        .map(|dt| dt.timestamp())
        .with_context(|| format!("Unable to resolve local midnight for '{date}'"))
}

fn parse_local_date(date_str: &str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(date_str.trim(), "%Y-%m-%d")
        .with_context(|| format!("Invalid date '{date_str}': expected YYYY-MM-DD"))
}

fn parse_session_ids(raw_ids: &[String]) -> Result<Vec<i64>> {
    let mut parsed = Vec::new();
    for item in raw_ids {
        for part in item.split(',') {
            let trimmed = part.trim();
            anyhow::ensure!(!trimmed.is_empty(), "Empty session ID");
            let id: i64 = trimmed
                .parse()
                .with_context(|| format!("Invalid session ID '{}': expected integer", trimmed))?;
            if id <= 0 {
                return Err(anyhow!("Session ID must be positive, got {}", id));
            }
            parsed.push(id);
        }
    }
    Ok(parsed)
}

pub(super) fn cmd_export(paths: &CapyPaths, args: ExportArgs) -> Result<()> {
    let ExportArgs {
        format,
        output,
        with_images,
        date,
        since,
        until,
        last,
        app,
        query,
        json: as_json,
    } = args;
    let output = output.as_deref();
    let format = format.into();
    ensure_initialized(paths)?;
    let _guard = Maintenance::enter(paths)?;

    if with_images {
        eprintln!("Exporting decrypted images. Use capy backup for an encrypted archive.");
    }
    let mut since_ts: Option<i64> = None;
    let mut until_ts: Option<i64> = None;

    if let Some(d) = date.as_deref() {
        let day = parse_local_date(d)?;
        since_ts = Some(local_midnight(day)?);
        until_ts = Some(local_midnight(
            day.succ_opt().context("Date out of range")?,
        )?);
    }
    if let Some(s) = since.as_deref() {
        let ts = local_midnight(parse_local_date(s)?)?;
        since_ts = Some(since_ts.map_or(ts, |prev| prev.max(ts)));
    }
    if let Some(u) = until.as_deref() {
        let ts = local_midnight(parse_local_date(u)?)?;
        until_ts = Some(until_ts.map_or(ts, |prev| prev.min(ts)));
    }
    if let Some(l) = last.as_deref() {
        let dur = parse_duration_secs(l)?;
        let ts = Local::now().timestamp() - dur;
        since_ts = Some(since_ts.map_or(ts, |prev| prev.max(ts)));
    }

    let filter = ExportFilter {
        since_ts,
        until_ts,
        app_filter: app,
        query,
    };

    let auto_dir: Option<PathBuf> = if with_images && output.is_none() {
        let stamp = Local::now().format("%Y%m%d-%H%M%S");
        Some(PathBuf::from(format!("capy-backup-{}", stamp)))
    } else {
        None
    };
    let effective_output = output.or(auto_dir.as_deref());

    let db = CapyDb::open(&paths.db_file)?;
    let (report, stdout_payload) =
        db.export_backup(&filter, format, effective_output, with_images)?;

    if let Some(payload) = stdout_payload {
        print!("{}", payload);
        return Ok(());
    }

    if as_json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    let ui = Theme::detect();
    let mode_label = if report.with_images {
        format!("{} + images", report.format)
    } else {
        report.format.clone()
    };
    ui.print_header("Export", &mode_label);
    if let Some(ref out_p) = report.output_path {
        ui.print_kv("Output", &shorten_home(Path::new(out_p)));
    }
    ui.print_kv(
        "Sessions",
        &format!(
            "{} exported{}{}",
            ui.green_bold(&fmt_int(report.sessions_exported as i64)),
            ui.dot_sep(),
            human_bytes(report.bytes_written)
        ),
    );
    if report.with_images {
        let mut img_summary = format!(
            "{} copied (from {} frame records)",
            ui.green_bold(&fmt_int(report.images_copied as i64)),
            fmt_int(report.frames_exported as i64)
        );
        if report.images_missing > 0 {
            img_summary.push_str(&format!(
                "{}{}",
                ui.dot_sep(),
                ui.amber(&format!("{} missing on disk", report.images_missing))
            ));
        }
        ui.print_kv("Images", &img_summary);
    } else {
        ui.print_kv(
            "Frame Meta",
            &format!("{} records", fmt_int(report.frames_exported as i64)),
        );
    }
    Ok(())
}

fn open_data_for_maintenance(
    paths: &CapyPaths,
    dry_run: bool,
) -> Result<(Option<Maintenance>, CapyDb)> {
    if dry_run {
        return Ok((None, CapyDb::open_preview(&paths.db_file)?));
    }
    ensure_initialized(paths)?;
    let guard = Maintenance::enter(paths)?;
    Ok((Some(guard), CapyDb::open(&paths.db_file)?))
}

pub(super) fn cmd_import(
    paths: &CapyPaths,
    source: &Path,
    skip_images: bool,
    allow_duplicates: bool,
    dry_run: bool,
    restore_config: bool,
    as_json: bool,
) -> Result<()> {
    let archive = is_archive(source)?;
    anyhow::ensure!(
        archive || !restore_config,
        "Only a full backup includes config.toml"
    );
    let verified = if archive {
        let password = archive_password(source)?;
        Some(capy::db::archive::VerifiedArchive::open(
            source,
            password.as_deref(),
        )?)
    } else {
        None
    };
    let (_guard, mut db) = open_data_for_maintenance(paths, dry_run)?;
    let opts = ImportOptions {
        skip_images,
        allow_duplicates,
        dry_run,
    };
    let report = if let Some(archive) = verified {
        archive.restore(&mut db, paths, &opts, restore_config)?
    } else {
        db.import_backup(source, &paths.chunks_dir, &opts)?
    };
    if report.config_restored {
        request_daemon_reload(&paths.pid_file);
    }

    if as_json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    let ui = Theme::detect();
    let subtitle = if report.dry_run {
        format!("Dry run · {}", shorten_home(source))
    } else {
        shorten_home(source)
    };
    ui.print_header("Import", &subtitle);
    ui.print_kv(
        "Sessions",
        &format!(
            "{} {}{}{}",
            ui.green_bold(&fmt_int(report.imported_sessions as i64)),
            if report.dry_run {
                "would import"
            } else {
                "imported"
            },
            ui.dot_sep(),
            ui.dim(&format!(
                "{} duplicate(s) skipped · {} total in backup",
                fmt_int(report.skipped_duplicates as i64),
                fmt_int(report.total_in_backup as i64)
            ))
        ),
    );
    let mut img_line = format!(
        "{} {} ({} frame records)",
        ui.green_bold(&fmt_int(report.images_restored as i64)),
        if report.dry_run {
            "would restore"
        } else {
            "restored"
        },
        fmt_int(report.imported_frames as i64)
    );
    if report.images_missing > 0 {
        img_line.push_str(&format!(
            "{}{}",
            ui.dot_sep(),
            ui.amber(&format!("{} missing", report.images_missing))
        ));
    }
    ui.print_kv("Images", &img_line);
    if archive && restore_config {
        ui.print_kv(
            "Configuration",
            if dry_run { "Would replace" } else { "Restored" },
        );
    }
    Ok(())
}

pub(super) fn cmd_clean(paths: &CapyPaths, args: CleanArgs) -> Result<()> {
    let CleanArgs {
        older_than,
        before,
        date,
        last,
        app,
        query,
        ids,
        media_only,
        all,
        dry_run,
        yes,
        json: as_json,
    } = args;
    let mut older_than_ts: Option<i64> = None;
    let mut since_ts: Option<i64> = None;
    let mut until_ts: Option<i64> = None;

    if let Some(ot) = older_than.as_deref() {
        let dur = parse_duration_secs(ot)?;
        anyhow::ensure!(dur > 0, "--older-than must be positive");
        let ts = Local::now().timestamp() - dur;
        older_than_ts = Some(ts);
    }
    if let Some(b) = before.as_deref() {
        let ts = local_midnight(parse_local_date(b)?)?;
        older_than_ts = Some(older_than_ts.map_or(ts, |prev| prev.min(ts)));
    }
    if let Some(d) = date.as_deref() {
        let day = parse_local_date(d)?;
        since_ts = Some(local_midnight(day)?);
        until_ts = Some(local_midnight(
            day.succ_opt().context("Date out of range")?,
        )?);
    }
    if let Some(l) = last.as_deref() {
        let dur = parse_duration_secs(l)?;
        let ts = Local::now().timestamp() - dur;
        since_ts = Some(since_ts.map_or(ts, |prev| prev.max(ts)));
    }

    let session_ids = parse_session_ids(&ids)?;

    let filter = CleanFilter {
        older_than_ts,
        since_ts,
        until_ts,
        app_filter: app,
        query,
        session_ids,
        media_only,
        all,
    };

    let (_guard, mut db) = open_data_for_maintenance(paths, dry_run)?;
    let preview = db.clean(&filter, &paths.chunks_dir, true)?;

    if dry_run {
        if as_json {
            println!("{}", serde_json::to_string_pretty(&preview)?);
            return Ok(());
        }
        print_clean_report(&preview);
        return Ok(());
    }

    let nothing_to_delete = preview.deleted_sessions == 0
        && preview.deleted_frame_rows == 0
        && preview.deleted_frame_files == 0;

    if nothing_to_delete && preview.deleted_orphan_topics == 0 {
        let mut report = preview;
        report.dry_run = false;
        if as_json {
            println!("{}", serde_json::to_string_pretty(&report)?);
        } else {
            print_clean_report(&report);
        }
        return Ok(());
    }
    if !yes {
        if !io::stdin().is_terminal() {
            return Err(anyhow!(
                "Refusing to delete data in non-interactive mode without --yes (-y). Run with --dry-run to preview."
            ));
        }
        let ui = Theme::detect();
        print_clean_report(&preview);
        println!();
        let prompt = if filter.all {
            "Type 'DELETE ALL' to permanently wipe all Capy data: "
        } else {
            "Proceed with permanent deletion? [y/N]: "
        };
        print!("  {} ", ui.red_bold(prompt));
        io::stdout().flush()?;
        let mut answer = String::new();
        io::stdin().read_line(&mut answer)?;
        let trimmed = answer.trim();
        let confirmed = if filter.all {
            trimmed == "DELETE ALL"
        } else {
            matches!(trimmed.to_lowercase().as_str(), "y" | "yes")
        };
        if !confirmed {
            println!("  {}", ui.dim("Cancelled. No data was modified."));
            return Ok(());
        }
        println!();
    }

    let report = db.clean(&filter, &paths.chunks_dir, false)?;

    if as_json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    print_clean_report(&report);
    Ok(())
}

fn print_clean_report(report: &capy::db::CleanReport) {
    let ui = Theme::detect();
    let mode = if report.all {
        "Full Reset (--all)"
    } else if report.media_only {
        "Media Cache Only (--media-only)"
    } else {
        "Selective Cleanup"
    };
    let subtitle = if report.dry_run {
        format!("Dry run · {}", mode)
    } else {
        mode.to_string()
    };
    ui.print_header("Clean", &subtitle);

    let verb = if report.dry_run {
        "would delete"
    } else {
        "deleted"
    };
    ui.print_kv(
        "Text Sessions",
        &format!(
            "{} {}",
            ui.red_bold(&fmt_int(report.deleted_sessions as i64)),
            ui.dim(verb)
        ),
    );
    ui.print_kv(
        "Visual Frames",
        &format!(
            "{} rows{}{} files",
            ui.red_bold(&fmt_int(report.deleted_frame_rows as i64)),
            ui.dot_sep(),
            fmt_int(report.deleted_frame_files as i64)
        ),
    );
    ui.print_kv("Media Freed", &human_bytes(report.freed_media_bytes));
    if report.deleted_orphan_topics > 0 {
        ui.print_kv(
            "Orphan Topics",
            &format!("{} {}", fmt_int(report.deleted_orphan_topics as i64), verb),
        );
    }
}
