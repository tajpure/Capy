use crate::cli::args::{TimelineSortArg, TimelineViewArg};
use crate::cli::fmt_local_ts;
use crate::cli::resume::ResumeQuery;
use anyhow::{anyhow, Result};
use capy::config::{parse_duration_secs, CapyPaths};
use capy::daemon::request_daemon_flush;
use capy::db::{CapyDb, TimelineQuery};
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

#[allow(clippy::too_many_arguments)]
pub(super) fn cmd_timeline(
    paths: &CapyPaths,
    date: Option<&str>,
    last: Option<&str>,
    app: Option<&str>,
    view: TimelineViewArg,
    sort: Option<TimelineSortArg>,
    limit: Option<usize>,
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
    let now_ts = Local::now().timestamp();
    let today = Local::now().format("%Y-%m-%d").to_string();

    let (resolved_date, since_ts) = if let Some(last_str) = last {
        let since = if last_str.eq_ignore_ascii_case("all") {
            None
        } else {
            let secs = parse_duration_secs(last_str)?;
            Some(now_ts.saturating_sub(secs))
        };
        (None, since)
    } else {
        (Some(date.unwrap_or(&today)), None)
    };

    let merge_adjacent = view == TimelineViewArg::Summary;
    let recent_first = match sort {
        Some(TimelineSortArg::Recent) => true,
        Some(TimelineSortArg::Chronological) => false,
        None => last.is_some(),
    };
    let effective_limit = limit.or_else(|| last.map(|_| 50));

    let overview = db.query_timeline(
        &TimelineQuery {
            date: resolved_date,
            since_ts,
            app,
            merge_adjacent,
            recent_first,
            limit: effective_limit,
            include_preview: !merge_adjacent,
        },
        now_ts,
    )?;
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
        println!("  {}", ui.dim("No activity recorded in this window."));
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
        if let Some(preview) = item.preview.as_deref().filter(|p| !p.is_empty()) {
            println!("    {}", ui.dim(preview));
        }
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
        let mut data = serde_json::to_value(&bundle)?;
        data["status"] = bundle.status().into();
        data["requires_confirmation"] = bundle.requires_confirmation().into();
        println!("{}", serde_json::to_string_pretty(&data)?);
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
    if !bundle.candidates.is_empty() {
        print!("{}", format_resume_bundle_markdown(&bundle));
        return Ok(());
    }
    if !bundle.found {
        println!("{}", format_resume_bundle_markdown(&bundle));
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

pub(super) fn cmd_pin(
    paths: &CapyPaths,
    note: Option<&str>,
    session_id: Option<i64>,
    as_json: bool,
) -> Result<()> {
    request_daemon_flush(&paths.pid_file);
    paths.ensure_dirs()?;
    let mut db = CapyDb::open(&paths.db_file)?;
    let now = Local::now().timestamp();

    let linked = if let Some(sid) = session_id {
        db.read_session_detail(sid)?
            .map(|d| d.session)
            .ok_or_else(|| anyhow!("Session #{sid} not found"))?
            .into()
    } else {
        db.search_sessions("", None, None, 1, 160)?
            .into_iter()
            .next()
            .and_then(|h| db.read_session_detail(h.session_id).ok().flatten())
            .map(|d| d.session)
    };

    let clean_note = note
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(capy::redact::redact_secrets);

    if clean_note.is_none() && linked.is_none() {
        return Err(anyhow!(
            "Nothing to pin yet. Provide a note (e.g. `capy pin \"check OAuth timeout\"`) or record a session first."
        ));
    }

    let (app_bundle_id, app_name, window_title, url, context_anchor, content) =
        match (clean_note, linked) {
            (Some(n), Some(ref s)) => (
                s.app_bundle_id.clone(),
                s.app_name.clone(),
                Some(format!(
                    "[PIN] {}",
                    s.window_title.as_deref().unwrap_or(&s.app_name)
                )),
                s.url.clone(),
                s.context_anchor
                    .clone()
                    .or_else(|| Some("pin:bookmark".into())),
                format!(
                    "[Pinned Note] {n}\n[Linked Session #{} | {}]\n{}",
                    s.id,
                    s.app_name,
                    s.content.chars().take(600).collect::<String>()
                ),
            ),
            (Some(n), None) => (
                "com.capy.pin".into(),
                "Capy Pin".into(),
                Some("[PIN] Bookmark".into()),
                None,
                Some("pin:bookmark".into()),
                format!("[Pinned Note] {n}"),
            ),
            (None, Some(ref s)) => (
                s.app_bundle_id.clone(),
                s.app_name.clone(),
                Some(format!(
                    "[PIN] {}",
                    s.window_title.as_deref().unwrap_or(&s.app_name)
                )),
                s.url.clone(),
                s.context_anchor
                    .clone()
                    .or_else(|| Some("pin:bookmark".into())),
                format!(
                    "[Pinned Session #{} | {}]\n{}",
                    s.id,
                    s.app_name,
                    s.content.chars().take(800).collect::<String>()
                ),
            ),
            (None, None) => unreachable!(),
        };

    let new_pin = capy::db::NewSession {
        source_type: "pin".into(),
        app_bundle_id,
        app_name: app_name.clone(),
        window_title: window_title.clone(),
        url,
        context_anchor,
        token_estimate: capy::pipeline::estimate_tokens(&content),
        content,
        started_at: now,
        ended_at: now,
    };
    let pin_id = db.insert_session_with_frames(&new_pin, &[])?;

    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "ok": true,
                "session_id": pin_id,
                "app": app_name,
                "window_title": window_title,
                "shuttle_url": format!("capy://session/{pin_id}"),
            }))?
        );
        return Ok(());
    }

    let ui = Theme::detect();
    println!(
        "{}  Pinned memory {} {}",
        ui.green("✓"),
        ui.accent_bold(&format!("#{pin_id}")),
        ui.dim(&format!(
            "({} · capy://session/{pin_id})",
            window_title.as_deref().unwrap_or(&app_name)
        ))
    );
    Ok(())
}

pub(super) fn cmd_parse(
    paths: &CapyPaths,
    session_id: Option<i64>,
    show_raw: bool,
    as_json: bool,
) -> Result<()> {
    let db = CapyDb::open_read_only(&paths.db_file)?;
    let detail = if let Some(sid) = session_id {
        db.read_session_detail(sid)?
            .ok_or_else(|| anyhow!("Session #{sid} not found"))?
    } else {
        let latest = db
            .search_sessions("", None, None, 1, 160)?
            .into_iter()
            .next()
            .ok_or_else(|| anyhow!("No saved sessions found"))?;
        db.read_session_detail(latest.session_id)?
            .ok_or_else(|| anyhow!("Session #{} not found", latest.session_id))?
    };

    let s = &detail.session;
    let ocr_frames: Vec<_> = detail.frames.iter().filter(|f| f.has_ocr_boxes).collect();
    let start = ocr_frames.len().saturating_sub(8);
    let mut frames_boxes = Vec::new();
    for f in &ocr_frames[start..] {
        if let Ok(boxes) = db.frame_ocr(s.id, f.id) {
            if !boxes.is_empty() {
                frames_boxes.push(boxes);
            }
        }
    }

    let raw_text = capy::redact::redact_secrets(&s.content);
    let parsed = capy::parser_dsl::default_registry().clean_session(
        &s.app_bundle_id,
        &s.app_name,
        &raw_text,
        &frames_boxes,
        None,
    );
    let raw_chars = raw_text.chars().count();
    let parsed_chars = parsed.text.chars().count();
    let raw_tokens = capy::pipeline::estimate_tokens(&raw_text);
    let parsed_tokens = capy::pipeline::estimate_tokens(&parsed.text);
    let saved_pct = if raw_chars > 0 {
        ((raw_chars as f64 - parsed_chars as f64) / raw_chars as f64) * 100.0
    } else {
        0.0
    };

    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "session_id": s.id,
                "app_name": s.app_name,
                "app_bundle_id": s.app_bundle_id,
                "ocr_frames_available": ocr_frames.len(),
                "raw_chars": raw_chars,
                "parsed_chars": parsed_chars,
                "raw_tokens_est": raw_tokens,
                "parsed_tokens_est": parsed_tokens,
                "saved_percent": (saved_pct * 10.0).round() / 10.0,
                "parsed": parsed,
            }))?
        );
        return Ok(());
    }

    let ui = Theme::detect();
    ui.print_header(
        &format!("Capy Parse · Session #{}", s.id),
        &format!("{} ({})", s.app_name, s.app_bundle_id),
    );
    let rule_label = parsed
        .rule_id
        .as_deref()
        .map(|id| format!("{id} ({})", parsed.kind))
        .unwrap_or_else(|| "none (passthrough)".into());
    println!("  {}  {}", ui.dim("Rule:"), ui.bold(&rule_label));
    println!(
        "  {}  region_cropped={}  frames_used={}/{}  dropped_lines={}  folded_lines={}  fallback={}",
        ui.dim("Stats:"),
        parsed.region_cropped,
        parsed.frames_used,
        ocr_frames.len(),
        parsed.dropped_lines,
        parsed.folded_lines,
        parsed.used_fallback
    );
    println!(
        "  {}  {} chars (~{} tok) → {} chars (~{} tok)  {}",
        ui.dim("Size:"),
        raw_chars,
        raw_tokens,
        parsed_chars,
        parsed_tokens,
        if saved_pct > 0.5 {
            ui.green(&format!("-{saved_pct:.1}%"))
        } else {
            ui.dim(&format!("{saved_pct:+.1}%"))
        }
    );
    if show_raw {
        ui.print_section("Raw");
        println!("{raw_text}");
    }
    ui.print_section("Parsed");
    println!("{}", parsed.text);
    Ok(())
}

pub(super) fn cmd_audit(
    paths: &CapyPaths,
    limit: usize,
    as_json: bool,
    details: bool,
) -> Result<()> {
    let entries = capy::mcp::read_mcp_audit(&paths.db_file, limit);
    if as_json {
        println!("{}", serde_json::to_string_pretty(&entries)?);
        return Ok(());
    }
    let ui = Theme::detect();
    ui.print_header(
        "MCP Audit",
        &format!(
            "{} recent {}",
            entries.len(),
            if entries.len() == 1 { "call" } else { "calls" }
        ),
    );
    if entries.is_empty() {
        println!("  {}", ui.dim("No MCP client reads recorded yet."));
        return Ok(());
    }
    for e in &entries {
        let status = if e.ok { ui.green("✓") } else { ui.red("✗") };
        let target = e.target.as_deref().unwrap_or("—");
        println!(
            "  {}  {}  {:<18}  {:<16}  {}",
            status,
            ui.dim(&fmt_local_ts(e.ts)),
            ui.bold(&e.client),
            ui.cyan(&e.tool),
            ui.dim(target)
        );
        if let Some(rows) = &e.returned {
            println!(
                "    {} · records {} · images {}",
                e.status.as_deref().unwrap_or("unknown"),
                rows.len(),
                e.images.unwrap_or(0)
            );
            if details {
                for row in rows {
                    println!("      #{}  {}  {}", row.session_id, row.app, row.kind);
                }
            }
        } else {
            println!("    Returned records unknown (older log)");
        }
    }
    if details {
        println!("Open a retained record with capy read <id>. Deleted records are unavailable.");
    } else {
        println!("Use capy audit --details to list returned records.");
    }
    Ok(())
}
