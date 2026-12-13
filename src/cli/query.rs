use crate::cli::fmt_local_ts;
use crate::cli::resume::ResumeQuery;
use anyhow::{anyhow, Result};
use capy::config::{parse_duration_secs, CapyPaths};
use capy::daemon::request_daemon_flush;
use capy::db::CapyDb;
use capy::mcp::format_resume_bundle_markdown;
use capy::ui::{fmt_int, Theme};
use chrono::Local;
use std::io::IsTerminal;

pub(super) fn cmd_search(
    paths: &CapyPaths,
    query: &str,
    last: &str,
    app: Option<&str>,
    limit: usize,
    as_json: bool,
) -> Result<()> {
    if !as_json && !paths.db_file.try_exists()? {
        println!("No saved history yet. Run capy setup to choose what to capture.");
        return Ok(());
    }
    request_daemon_flush(&paths.pid_file);
    let mut db = CapyDb::open_preview(&paths.db_file)?;
    if let Ok(cfg) = paths.effective_config() {
        db.set_synonym_groups(cfg.search.synonym_groups);
    }
    let since_ts = if last.eq_ignore_ascii_case("all") {
        None
    } else {
        let secs = parse_duration_secs(last)?;
        Some(Local::now().timestamp() - secs)
    };

    let hits = db.search_sessions(query, since_ts, app, limit, 160)?;

    if as_json {
        println!("{}", serde_json::to_string_pretty(&hits)?);
        return Ok(());
    }

    let ui = Theme::detect();
    if hits.is_empty() {
        println!(
            "{}  No matches for \"{}\" {}",
            ui.dim("○"),
            ui.bold(query),
            ui.dim(&format!(
                "(window: {}{})",
                last,
                app.map(|a| format!(" · app: {}", a)).unwrap_or_default()
            ))
        );
        return Ok(());
    }

    ui.print_header(
        "Search",
        &format!(
            "\"{}\" · {} {}",
            query,
            fmt_int(hits.len() as i64),
            if hits.len() == 1 { "match" } else { "matches" }
        ),
    );
    for (idx, h) in hits.iter().enumerate() {
        if idx > 0 {
            println!();
        }
        println!(
            "  {}  {}{}{}{}{}{}{}{} tokens",
            ui.accent_bold(&format!("#{}", h.session_id)),
            ui.bold(&h.app_name),
            ui.dot_sep(),
            ui.dim(&h.source_type),
            ui.dot_sep(),
            ui.dim(&fmt_local_ts(h.started_at)),
            ui.dot_sep(),
            ui.dim(&fmt_int(h.token_estimate)),
            ui.dim("")
        );
        if let Some(title) = h.window_title.as_deref().filter(|t| !t.is_empty()) {
            println!(
                "    {}  {}",
                ui.dim("Title"),
                ui.highlight_matches(title, query)
            );
        }
        if let Some(url) = h.url.as_deref().filter(|u| !u.is_empty()) {
            println!(
                "    {}  {}",
                ui.dim("URL  "),
                ui.highlight_with(url, query, |part| ui.cyan(part))
            );
        }
        println!(
            "    {}  {}",
            ui.dim("Match"),
            ui.highlight_matches(&h.snippet, query)
        );
    }
    Ok(())
}

pub(super) fn cmd_timeline(paths: &CapyPaths, date: Option<&str>, as_json: bool) -> Result<()> {
    if !as_json && !paths.db_file.try_exists()? {
        println!("No saved history yet. Run capy setup to choose what to capture.");
        return Ok(());
    }
    request_daemon_flush(&paths.pid_file);
    let mut db = CapyDb::open_preview(&paths.db_file)?;
    if let Ok(cfg) = paths.effective_config() {
        db.set_synonym_groups(cfg.search.synonym_groups);
    }
    let today = Local::now().format("%Y-%m-%d").to_string();
    let target_date = date.unwrap_or(&today);

    let overview = db.get_timeline_overview(target_date)?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&overview)?);
        return Ok(());
    }

    let ui = Theme::detect();
    ui.print_header(
        "Timeline",
        &format!(
            "{} · {} sessions · {}m active · {} tokens",
            overview.date,
            fmt_int(overview.total_sessions as i64),
            overview.total_active_secs / 60,
            fmt_int(overview.total_tokens)
        ),
    );
    if overview.items.is_empty() {
        println!("  {}", ui.dim("No activity recorded on this date."));
        return Ok(());
    }
    for item in &overview.items {
        let time_range = format!("{} – {}", item.start_local, item.end_local);
        let dur = format!("{:>4}s", item.duration_secs);
        let src = format!("{:<6}", item.source_type);
        let app_col = format!("{:<16}", item.app_name);
        let title = item.window_title.as_deref().unwrap_or("—");
        println!(
            "  {}  {}  {}  {}  {}",
            ui.dim(&time_range),
            ui.dim(&dur),
            ui.cyan(&src),
            ui.bold(&app_col),
            ui.dim(title)
        );
    }
    Ok(())
}

pub(super) fn cmd_read(paths: &CapyPaths, session_id: i64, as_json: bool) -> Result<()> {
    let db = CapyDb::open_preview(&paths.db_file)?;
    let Some(detail) = db.read_session_detail(session_id)? else {
        return Err(anyhow!("Session #{} not found", session_id));
    };

    if as_json {
        println!("{}", serde_json::to_string_pretty(&detail)?);
        return Ok(());
    }

    let ui = Theme::detect();
    let s = detail.session;
    ui.print_header(
        &format!("Session #{}", s.id),
        &format!("{} · {}", s.app_name, s.source_type),
    );
    ui.print_kv(
        "Time",
        &format!(
            "{} – {}",
            fmt_local_ts(s.started_at),
            fmt_local_ts(s.ended_at)
        ),
    );
    ui.print_kv("Bundle", &ui.dim(&s.app_bundle_id));
    ui.print_kv("Title", s.window_title.as_deref().unwrap_or("—"));
    if let Some(url) = s.url.as_deref().filter(|u| !u.is_empty()) {
        ui.print_kv("URL", &ui.cyan(url));
    } else {
        ui.print_kv("URL", &ui.dim("—"));
    }
    ui.print_kv(
        "Anchor",
        &ui.dim(s.context_anchor.as_deref().unwrap_or("—")),
    );
    ui.print_kv(
        "Metrics",
        &format!(
            "{} tokens{}{}{} snapshots",
            ui.bold(&fmt_int(s.token_estimate)),
            ui.dot_sep(),
            ui.bold(&fmt_int(detail.frames.len() as i64)),
            ""
        ),
    );
    println!("{}", ui.rule(58));
    println!("{}", s.content);
    Ok(())
}

pub(super) fn cmd_resume(
    paths: &CapyPaths,
    query: &str,
    from: Option<&str>,
    force_topic: bool,
    window: Option<&str>,
    lookback_days: u32,
    as_json: bool,
) -> Result<()> {
    if !as_json && !paths.db_file.try_exists()? {
        println!("No saved history yet. Run capy setup to choose what to capture.");
        return Ok(());
    }
    request_daemon_flush(&paths.pid_file);
    let win_mins = window
        .map(parse_duration_secs)
        .transpose()?
        .map(|secs| (secs.saturating_add(59) / 60).clamp(1, 180) as u32);
    let now_ts = Local::now().timestamp();

    let mut db = CapyDb::open_preview(&paths.db_file)?;
    if let Ok(cfg) = paths.effective_config() {
        db.set_anchor_rules(cfg.anchors);
        db.set_synonym_groups(cfg.search.synonym_groups);
    }
    let request = ResumeQuery::resolve(&db, query, from, force_topic, lookback_days, now_ts)?;
    let bundle = request.fetch(&db, lookback_days, win_mins, now_ts)?;

    if as_json {
        println!("{}", serde_json::to_string_pretty(&bundle)?);
        return Ok(());
    }

    let ui = Theme::detect();
    let highlight = request.highlight(&bundle);
    let clean = |s: &str| s.replace(char::is_control, " ");
    let mark = |s: &str| ui.highlight_matches(&clean(s), highlight);
    println!(
        "{}  ·  {}",
        ui.bold("Resume"),
        mark(&request.description(&bundle))
    );
    if !bundle.found {
        println!("No saved match in the last {lookback_days} days.");
        return Ok(());
    }
    let previews = request.previews(&db, &bundle, 200)?;
    for row in &previews {
        println!(
            "\n  #{}  {}  {}  {}",
            row.id,
            fmt_local_ts(row.time),
            mark(&row.app),
            mark(&row.title)
        );
        let mut lines = row.excerpt.lines();
        println!(
            "    {}  {}",
            ui.dim(row.field),
            mark(lines.next().unwrap_or_default())
        );
        for line in lines {
            println!("    {}  {}", " ".repeat(row.field.len()), mark(line));
        }
    }
    if !std::io::stdout().is_terminal() {
        // Preserve the full handoff when piping into another tool.
        println!("\n{}", format_resume_bundle_markdown(&bundle));
        return Ok(());
    }
    for conflict in &bundle.conflicts {
        println!("  {conflict}");
    }
    for s in bundle.companion_sessions.iter().rev() {
        if let Some(warning) = &s.warning {
            println!("  {warning}");
        }
        println!(
            "\n  Related · #{}  {}  {}",
            s.session_id,
            mark(&s.app_name),
            mark(&s.excerpt)
        );
    }
    if let Some(last) = previews.first() {
        println!("\n  Read full session · capy read {}", last.id);
    }
    Ok(())
}
