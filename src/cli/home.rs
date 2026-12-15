//! The no-argument CLI. Home itself never opens the history database.
use crate::cli::args::Cli;
use crate::cli::resume::ResumeQuery;
use crate::cli::{
    cmd_config, cmd_mcp_access, cmd_shuttle, cmd_start, cmd_status, cmd_stop, onboarding,
    prompt_line,
};
use anyhow::Result;
use capy::config::CapyPaths;
use capy::daemon::{active_daemon_pid, request_daemon_flush};
use capy::db::CapyDb;
use capy::ui::{CommandMenuAction, CommandMenuItem, Theme};
use chrono::{Local, TimeZone};
use clap::CommandFactory;
use std::path::Path;

use capy::ui::{HistoryRow, HomeState, MenuSession};

fn item(
    id: &'static str,
    title: &'static str,
    description: &'static str,
    short_description: &'static str,
) -> CommandMenuItem {
    CommandMenuItem {
        id,
        title,
        description,
        short_description,
    }
}

fn commands(state: &HomeState) -> Vec<CommandMenuItem> {
    let access = item(
        "agents",
        super::access::ACCESS_TITLE,
        if state.paused {
            "Manage agents · Access paused"
        } else {
            "Choose which agents can read your history"
        },
        if state.paused {
            "Paused"
        } else {
            "Choose agents"
        },
    );
    if state.fresh {
        return vec![
            item(
                "setup",
                "Set up",
                "Review privacy before you start recording",
                "Review settings",
            ),
            access,
            item(
                "preview",
                onboarding::PRIVACY_TITLE,
                "Preview recording and agent access settings",
                "Data and access",
            ),
            item(
                "mode",
                "Capture mode",
                "Choose Full, Balanced or Lite before setup",
                "Choose mode",
            ),
        ];
    }
    // Keep number shortcuts stable across capture and access states.
    vec![
        if state.pid.is_some() {
            item(
                "stop",
                "Stop",
                "Save the current session and stop capture",
                "Stop capture",
            )
        } else {
            item(
                "start",
                "Start",
                "Start recording with your saved settings",
                "Start capture",
            )
        },
        access,
        item(
            "search",
            "Search",
            "Find text across all your apps",
            "All history",
        ),
        item(
            "timeline",
            "Timeline",
            "Review today, most recent first",
            "Today",
        ),
        item(
            "shuttle",
            "Shuttle",
            "Open screen history in Capy Shuttle",
            "Screen history",
        ),
        item(
            "resume",
            "Resume",
            "Pick up a task by topic or app",
            "Continue a task",
        ),
        item(
            "status",
            "Status",
            "Check permissions, storage and usage",
            "System health",
        ),
        if state.paused {
            item(
                "privacy",
                onboarding::PRIVACY_TITLE,
                "Resume agent access or review saved data",
                "Access paused",
            )
        } else {
            item(
                "privacy",
                onboarding::PRIVACY_TITLE,
                "Pause agent access or review saved data",
                "Pause / data",
            )
        },
        item(
            "settings",
            "Settings",
            "Change capture mode and retention rules",
            "Recording rules",
        ),
    ]
}

pub fn run(paths: &CapyPaths, cfg: Option<&Path>, data: Option<&Path>) -> Result<()> {
    let ui = Theme::detect();
    let _session = MenuSession::enter()?;
    let mut focus = "";
    loop {
        let state = HomeState {
            fresh: !paths.db_file.try_exists()?,
            pid: active_daemon_pid(&paths.pid_file),
            paused: capy::mcp::access_paused(&paths.db_file),
        };
        let items = commands(&state);
        let cursor = items.iter().position(|c| c.id == focus).unwrap_or(0);
        let daemon_changed = || active_daemon_pid(&paths.pid_file) != state.pid;
        let mut watch_start = false;
        match ui.prompt_home(&items, &state, cursor, daemon_changed)? {
            CommandMenuAction::Refresh(id) => {
                focus = id;
                continue;
            }
            CommandMenuAction::Quit => return Ok(()),
            CommandMenuAction::Help => {
                let text = Cli::command().render_help().to_string();
                ui.read_history("Commands", &text, "")?;
                continue;
            }
            CommandMenuAction::Version => {
                ui.open_page("Version")?;
                println!("  Capy {}", env!("CARGO_PKG_VERSION"));
            }
            CommandMenuAction::Select(id) => {
                focus = id;
                let item = items
                    .iter()
                    .find(|item| item.id == id)
                    .expect("selected menu item");
                if !matches!(id, "settings" | "privacy" | "preview") {
                    ui.open_page(item.title)?;
                }
                match open(id, paths, cfg, data, &ui) {
                    Ok(()) if id == "start" => {
                        // The same shortcut now means Stop. Don't replay keys
                        // typed while the daemon was starting on the new menu.
                        unsafe { libc::tcflush(libc::STDIN_FILENO, libc::TCIFLUSH) };
                        continue;
                    }
                    Ok(()) if matches!(id, "stop" | "shuttle") => {}
                    Ok(()) if id == "setup" && paths.db_file.try_exists()? => {
                        focus = "";
                        continue;
                    }
                    Ok(()) => continue,
                    Err(e) => {
                        // A slow startup can finish even after the CLI's wait expires.
                        watch_start = id == "start";
                        println!("\n  {}  {e:#}", ui.red_bold("!"));
                    }
                }
            }
        }
        if !ui.wait_for_home(|| watch_start && daemon_changed())? {
            return Ok(());
        }
    }
}

fn open(
    id: &str,
    paths: &CapyPaths,
    cfg: Option<&Path>,
    data: Option<&Path>,
    ui: &Theme,
) -> Result<()> {
    match id {
        "agents" => cmd_mcp_access(paths, cfg, data),
        "setup" => onboarding::setup(paths, false),
        "mode" => super::config::mode::run(paths, Default::default()),
        "privacy" | "preview" => onboarding::privacy_menu(paths, id == "preview"),
        "status" => cmd_status(paths, false),
        "start" => cmd_start(paths, cfg, data, false, false),
        "stop" => cmd_stop(paths),
        "settings" => cmd_config(paths, None),
        "shuttle" => cmd_shuttle(paths, None, None),
        "resume" | "search" | "timeline" => history(id, paths, ui),
        _ => unreachable!("unknown home item"),
    }
}

fn stamp(ts: i64) -> String {
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|t| t.format("%m/%d %H:%M").to_string())
        .unwrap_or_default()
}

fn history(id: &str, paths: &CapyPaths, ui: &Theme) -> Result<()> {
    let query = match id {
        "resume" => {
            println!("  {}\n", ui.dim("Last 14 days · Esc to return home"));
            println!(
                "  App names take priority. Use @wechat for the app or ?wechat for the topic."
            );
            prompt_line("  App or topic  › ")?.unwrap_or_default()
        }
        "search" => {
            println!("  {}\n", ui.dim("All saved history · Esc to return home"));
            prompt_line("  Search  › ")?.unwrap_or_default()
        }
        _ => String::new(),
    };
    if id != "timeline"
        && (query.is_empty() || (id == "resume" && matches!(query.as_str(), "@" | "?")))
    {
        return Ok(());
    }
    request_daemon_flush(&paths.pid_file);
    let mut db = CapyDb::open_read_only(&paths.db_file)?;
    let cfg = paths.effective_config()?;
    db.set_anchor_rules(cfg.anchors);
    db.set_synonym_groups(cfg.search.synonym_groups);
    let now = Local::now();
    let mut highlight = query.clone();
    let mut pane_details = Vec::new();
    let mut rows = Vec::new();
    let title = match id {
        "timeline" => {
            let day = db.get_timeline_overview(&now.format("%Y-%m-%d").to_string())?;
            for group in day.items.into_iter().rev() {
                rows.push(HistoryRow {
                    ids: group.session_ids,
                    label: format!(
                        "{}–{}   {}",
                        group.start_local, group.end_local, group.app_name
                    ),
                    excerpt: group
                        .window_title
                        .filter(|v| !v.is_empty())
                        .or(group.url)
                        .unwrap_or(group.source_type),
                });
            }
            format!(
                "Timeline  ·  Today  ·  {}m active",
                day.total_active_secs / 60
            )
        }
        "search" => {
            for hit in db.search_sessions(&query, None, None, 100, 160)? {
                rows.push(HistoryRow {
                    ids: vec![hit.session_id],
                    label: format!(
                        "{}   {}   {}",
                        stamp(hit.started_at),
                        hit.app_name,
                        hit.window_title.unwrap_or_default()
                    ),
                    excerpt: hit.snippet,
                });
            }
            format!("Search  ·  {query}")
        }
        _ => {
            let request = ResumeQuery::resolve(&db, &query, None, false, 14, now.timestamp())?;
            let bundle = request.fetch(&db, 14, None, now.timestamp())?;
            highlight = request.highlight(&bundle).to_owned();
            let title = format!("Resume  ·  {}", request.description(&bundle));
            for row in request.previews(&db, &bundle, 64)? {
                pane_details.push(row.detail);
                rows.push(HistoryRow {
                    ids: vec![row.id],
                    label: format!(
                        "{}   {} · {}   {}",
                        stamp(row.time),
                        row.app,
                        row.field,
                        row.title
                    ),
                    excerpt: row.excerpt.replace('\n', " · "),
                });
            }
            for candidate in bundle.candidates {
                rows.push(HistoryRow {
                    label: format!(
                        "Choose task · {} · {}",
                        stamp(candidate.started_at),
                        candidate.app
                    ),
                    excerpt: format!("Review session #{} before continuing", candidate.session_id),
                    ids: vec![candidate.session_id],
                });
            }
            for conflict in bundle.conflicts {
                rows.push(HistoryRow {
                    label: format!("Verify project · {}", conflict.file),
                    excerpt: conflict.to_string(),
                    ids: conflict.session_ids,
                });
            }
            for s in bundle.companion_sessions.into_iter().rev() {
                rows.push(HistoryRow {
                    ids: vec![s.session_id],
                    label: format!(
                        "{}   {} · {}",
                        stamp(s.started_at),
                        s.app_name,
                        if s.warning.is_some() {
                            "Verify project"
                        } else {
                            "Related"
                        }
                    ),
                    excerpt: s.excerpt,
                });
            }
            title
        }
    };
    if rows.is_empty() {
        let hint = match id {
            "timeline" => {
                "No saved activity today. Switch windows after recording starts, then check again."
            }
            "search" => "No matching text in saved history. Try a shorter phrase.",
            _ => "No saved match in the last 14 days. Try ?topic or @app.",
        };
        let body = if active_daemon_pid(&paths.pid_file).is_none() {
            format!("{hint}\n\nCapture is stopped. Choose Start to record new activity.")
        } else {
            hint.into()
        };
        return ui.read_history(&title, &body, "");
    }

    let mut cursor = 0;
    while ui.pick_history(&title, &rows, &mut cursor, &highlight)? {
        let row = &rows[cursor];
        if let Some(Some(detail)) = pane_details.get(cursor) {
            let body = format!("{}\n\nFull window · capy read {}", detail, row.ids[0]);
            ui.read_history(&row.label, &body, &highlight)?;
            continue;
        }
        let mut text = String::new();
        for &sid in &row.ids {
            if let Some(detail) = db.read_session_detail(sid)? {
                let s = detail.session;
                if id == "resume" {
                    text.push_str(&format!("{title}\n"));
                    if s.content.chars().nth(160).is_some() {
                        text.push_str(&format!("Preview · {}\n\n", row.excerpt));
                    }
                }
                text.push_str(&format!(
                    "#{}  ·  {}  ·  {}\n",
                    sid,
                    stamp(s.started_at),
                    s.app_name
                ));
                for value in [s.window_title, s.url].into_iter().flatten() {
                    text.push_str(&value);
                    text.push('\n');
                }
                text.push('\n');
                text.push_str(&s.content);
                text.push_str("\n\n");
            }
        }
        if text.is_empty() {
            text.push_str("This session is no longer available.");
        }
        let page = match id {
            "resume" => "Resume",
            "search" => "Search",
            _ => "Timeline",
        };
        ui.read_history(&format!("{page}  /  {}", row.label), &text, &highlight)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_keeps_capture_first_and_agent_access_second() {
        for (pid, capture) in [(None, "start"), (Some(123), "stop")] {
            for paused in [true, false] {
                let items = commands(&HomeState {
                    fresh: false,
                    paused,
                    pid,
                });
                assert_eq!(
                    items.iter().map(|item| item.id).collect::<Vec<_>>(),
                    [
                        capture, "agents", "search", "timeline", "shuttle", "resume", "status",
                        "privacy", "settings",
                    ]
                );
            }
        }
    }

    #[test]
    fn agent_access_and_privacy_remain_available_before_and_after_setup() {
        for fresh in [true, false] {
            for paused in [true, false] {
                let items = commands(&HomeState {
                    fresh,
                    paused,
                    pid: None,
                });
                if fresh {
                    assert_eq!(
                        items.iter().map(|item| item.id).collect::<Vec<_>>(),
                        ["setup", "agents", "preview", "mode"]
                    );
                }
                let access = items.iter().find(|item| item.id == "agents").unwrap();
                assert_eq!(access.title, "Agent access");
                let expected = if paused {
                    ("Manage agents · Access paused", "Paused")
                } else {
                    ("Choose which agents can read your history", "Choose agents")
                };
                assert_eq!((access.description, access.short_description), expected);
                let privacy = items.iter().find(|item| item.title == "Privacy").unwrap();
                assert_eq!(privacy.id, if fresh { "preview" } else { "privacy" });
                assert!(items.len() <= 9);
            }
        }
    }
}
