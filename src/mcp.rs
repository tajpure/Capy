use crate::config::parse_duration_secs;
use crate::daemon::request_daemon_flush;
use crate::db::CapyDb;
use crate::pipeline::estimate_tokens;
use anyhow::Result;
use chrono::{Local, TimeZone};
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::path::Path;

const MCP_TOKEN_BUDGET_SEARCH: i64 = 1950;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FramingMode {
    JsonLine,
    ContentLength,
}

pub fn run_mcp_stdio(db_path: &Path) -> Result<()> {
    let db = CapyDb::open(db_path)?;
    let pid_file = db_path
        .parent()
        .map(|p| p.join("capyd.pid"));
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();

    while let Some((msg, framing)) = read_next_message(&mut reader)? {
        if msg.get("method").and_then(Value::as_str) == Some("tools/call") {
            if let Some(ref pf) = pid_file {
                request_daemon_flush(pf);
            }
        }
        if let Some(resp) = handle_jsonrpc_message(&db, &msg) {
            write_message(&mut writer, &resp, framing)?;
        }
    }
    Ok(())
}

fn read_next_message<R: BufRead>(reader: &mut R) -> Result<Option<(Value, FramingMode)>> {
    loop {
        let mut line = String::new();
        let bytes_read = reader.read_line(&mut line)?;
        if bytes_read == 0 {
            return Ok(None); // EOF
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if trimmed.to_ascii_lowercase().starts_with("content-length:") {
            let len_str = trimmed["content-length:".len()..].trim();
            let content_len: usize = len_str.parse()?;

            // Consume remaining HTTP-style headers until blank line
            loop {
                let mut hdr = String::new();
                let n = reader.read_line(&mut hdr)?;
                if n == 0 || hdr.trim().is_empty() {
                    break;
                }
            }

            let mut buf = vec![0_u8; content_len];
            reader.read_exact(&mut buf)?;
            let val: Value = serde_json::from_slice(&buf)?;
            return Ok(Some((val, FramingMode::ContentLength)));
        }

        let val: Value = serde_json::from_str(trimmed)?;
        return Ok(Some((val, FramingMode::JsonLine)));
    }
}

fn write_message<W: Write>(writer: &mut W, msg: &Value, framing: FramingMode) -> Result<()> {
    let serialized = serde_json::to_string(msg)?;
    match framing {
        FramingMode::JsonLine => {
            writer.write_all(serialized.as_bytes())?;
            writer.write_all(b"\n")?;
        }
        FramingMode::ContentLength => {
            write!(
                writer,
                "Content-Length: {}\r\n\r\n{}",
                serialized.len(),
                serialized
            )?;
        }
    }
    writer.flush()?;
    Ok(())
}

pub fn handle_jsonrpc_message(db: &CapyDb, req: &Value) -> Option<Value> {
    let id = req.get("id").cloned();
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

    // Notifications do not carry an `id` and must not receive a response
    if id.is_none() || method.starts_with("notifications/") {
        return None;
    }
    let req_id = id.unwrap_or(Value::Null);

    match method {
        "initialize" => {
            let client_proto = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or("2024-11-05");
            let negotiated = match client_proto {
                "2025-03-26" | "2024-11-05" => client_proto,
                _ => "2024-11-05",
            };
            Some(jsonrpc_ok(
                req_id,
                json!({
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": {
                            "listChanged": false
                        }
                    },
                    "serverInfo": {
                        "name": "capy",
                        "version": env!("CARGO_PKG_VERSION")
                    },
                    "instructions": "Capy is the local dashcam memory bank for macOS. Follow the two-stage retrieval pattern: 1) Call `search_memory`, `get_timeline_overview`, or `resume_context` first to inspect compact summaries. 2) Call `read_session_detail` only for specific `session_id`s that require full verbatim screen/audio text."
                }),
            ))
        }
        "ping" => Some(jsonrpc_ok(req_id, json!({}))),
        "resources/list" => Some(jsonrpc_ok(req_id, json!({ "resources": [] }))),
        "prompts/list" => Some(jsonrpc_ok(req_id, json!({ "prompts": [] }))),
        "tools/list" => Some(jsonrpc_ok(req_id, build_tools_list())),
        "tools/call" => {
            let tool_name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match dispatch_tool_call(db, tool_name, &args) {
                Ok(text) => Some(jsonrpc_ok(
                    req_id,
                    json!({
                        "content": [
                            {
                                "type": "text",
                                "text": text
                            }
                        ],
                        "isError": false
                    }),
                )),
                Err(err_msg) => Some(jsonrpc_ok(
                    req_id,
                    json!({
                        "content": [
                            {
                                "type": "text",
                                "text": format!("Error: {}", err_msg)
                            }
                        ],
                        "isError": true
                    }),
                )),
            }
        }
        _ => Some(jsonrpc_err(
            req_id,
            -32601,
            &format!("Method not found: {}", method),
        )),
    }
}

fn jsonrpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn jsonrpc_err(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}

fn build_tools_list() -> Value {
    json!({
        "tools": [
            {
                "name": "search_memory",
                "description": "Stage-1 local memory search across cleaned screen OCR and opt-in audio transcripts. Returns compact session metadata and ~150-char snippets around matches (strictly capped < 2k tokens). Call `read_session_detail` afterwards if you need full verbatim text.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "query": {
                            "type": "string",
                            "description": "Keyword or phrase to search (supports Chinese 1-2 char terms and FTS5 substrings)."
                        },
                        "time_range": {
                            "type": "string",
                            "description": "Lookback duration like '1h', '24h', '7d', '30d', or 'all' (default: '7d')."
                        },
                        "app_name": {
                            "type": "string",
                            "description": "Optional app name or bundle ID filter (e.g. 'WeChat', 'Chrome', 'Cursor')."
                        },
                        "limit": {
                            "type": "integer",
                            "description": "Maximum matching sessions to return (default: 10, max: 30)."
                        }
                    },
                    "required": ["query"]
                }
            },
            {
                "name": "get_timeline_overview",
                "description": "Stage-1 daily chronological activity directory. Returns aggregated 'Time Range + Duration + App + Window Title + Context Anchor' entries for a given date without bulky body text.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "date": {
                            "type": "string",
                            "description": "Local date in YYYY-MM-DD format (e.g. '2026-12-11'). Defaults to today if omitted."
                        }
                    }
                }
            },
            {
                "name": "read_session_detail",
                "description": "Stage-2 verbatim reader. Fetches the complete deduplicated screen/audio text, URL, context anchor, and surviving 7-day visual frame metadata for a specific `session_id`.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "session_id": {
                            "type": "integer",
                            "description": "The session_id obtained from `search_memory`, `get_timeline_overview`, or `resume_context`."
                        }
                    },
                    "required": ["session_id"]
                }
            },
            {
                "name": "resume_context",
                "description": "Context Resume for multi-threaded task switching. Locates the most recent active tail sessions for a topic/project and laterally packs cross-app companion context (+- window_minutes: reference URLs, IM confirmations, meeting notes) to reconstruct: 1) where work stopped, 2) blockers/pending replies, 3) ruled-out options, 4) key files & URLs.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "topic": {
                            "type": "string",
                            "description": "Project name, task keyword, repo name, URL domain, or contact/meeting subject."
                        },
                        "lookback_days": {
                            "type": "integer",
                            "description": "Maximum days to search backward (default: 14)."
                        },
                        "window_minutes": {
                            "type": "integer",
                            "description": "Lateral cross-app companion window in minutes before and after the tail session (default: 10)."
                        }
                    },
                    "required": ["topic"]
                }
            }
        ]
    })
}

fn dispatch_tool_call(db: &CapyDb, tool_name: &str, args: &Value) -> std::result::Result<String, String> {
    let now_ts = Local::now().timestamp();

    match tool_name {
        "search_memory" => {
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .ok_or_else(|| "Missing required string parameter 'query'".to_string())?;
            let time_range = args
                .get("time_range")
                .and_then(Value::as_str)
                .unwrap_or("7d");
            let app_name = args.get("app_name").and_then(Value::as_str);
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(10)
                .clamp(1, 30) as usize;

            let since_ts = if time_range.eq_ignore_ascii_case("all") {
                None
            } else {
                let dur = parse_duration_secs(time_range).map_err(|e| e.to_string())?;
                Some(now_ts - dur)
            };

            let hits = db
                .search_sessions(query, since_ts, app_name, limit, 150)
                .map_err(|e| e.to_string())?;

            if hits.is_empty() {
                return Ok(format!(
                    "No matching memory sessions found for query='{}' (time_range={}).",
                    query, time_range
                ));
            }

            let mut out = format!(
                "Found {} matching sessions for '{}' (showing compact ~150-char snippets; call `read_session_detail` for full text):\n\n",
                hits.len(),
                query
            );
            let mut used_tokens = estimate_tokens(&out);
            let mut included = 0_usize;

            for h in &hits {
                let entry = format!(
                    "- [session_id={}] {} .. {} | {} ({}) | title={} | url={} | anchor={} | full_tokens={}\n  snippet: {}\n",
                    h.session_id,
                    fmt_ts(h.started_at),
                    fmt_ts_hm(h.ended_at),
                    h.app_name,
                    h.source_type,
                    h.window_title.as_deref().unwrap_or("-"),
                    h.url.as_deref().unwrap_or("-"),
                    h.context_anchor.as_deref().unwrap_or("-"),
                    h.token_estimate,
                    h.snippet
                );
                let entry_tokens = estimate_tokens(&entry);
                if included > 0 && (used_tokens + entry_tokens) > MCP_TOKEN_BUDGET_SEARCH {
                    out.push_str(&format!(
                        "\n[Flow-Control: {} additional hits omitted to stay within 2k token budget. Narrow `time_range` or `app_name` if needed.]\n",
                        hits.len() - included
                    ));
                    break;
                }
                used_tokens += entry_tokens;
                out.push_str(&entry);
                included += 1;
            }

            Ok(out)
        }
        "get_timeline_overview" => {
            let today = Local::now().format("%Y-%m-%d").to_string();
            let date_str = args
                .get("date")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&today);

            let overview = db
                .get_timeline_overview(date_str)
                .map_err(|e| e.to_string())?;

            if overview.items.is_empty() {
                return Ok(format!("No recorded activity on {}.", overview.date));
            }

            let mut out = format!(
                "Timeline Overview for {} (sessions={}, active={}m, cleaned_tokens={}):\n\n",
                overview.date,
                overview.total_sessions,
                overview.total_active_secs / 60,
                overview.total_tokens
            );

            for item in &overview.items {
                let ids_str = item
                    .session_ids
                    .iter()
                    .map(|id| id.to_string())
                    .collect::<Vec<_>>()
                    .join(",");
                out.push_str(&format!(
                    "- {} - {} ({}s) | [{}] {} | title: {} | anchor: {}{} | session_ids=[{}]\n",
                    item.start_local,
                    item.end_local,
                    item.duration_secs,
                    item.source_type,
                    item.app_name,
                    item.window_title.as_deref().unwrap_or("-"),
                    item.context_anchor.as_deref().unwrap_or("-"),
                    item.url
                        .as_deref()
                        .map(|u| format!(" | url: {}", u))
                        .unwrap_or_default(),
                    ids_str
                ));
            }
            Ok(out)
        }
        "read_session_detail" => {
            let session_id = args
                .get("session_id")
                .and_then(Value::as_i64)
                .ok_or_else(|| "Missing required integer parameter 'session_id'".to_string())?;

            let detail = db
                .read_session_detail(session_id)
                .map_err(|e| e.to_string())?;

            let Some(detail) = detail else {
                return Err(format!("Session #{} not found (may have been burned or never existed).", session_id));
            };

            let s = detail.session;
            let mut out = format!(
                "=== Session #{} ===\n\
                 Time: {} .. {} ({}s)\n\
                 Source: {}\n\
                 App: {} ({})\n\
                 Window Title: {}\n\
                 URL: {}\n\
                 Context Anchor: {}\n\
                 Token Estimate: {}\n\
                 7-Day Visual Frames Available: {}\n\n\
                 --- Verbatim Cleaned Content ---\n{}\n",
                s.id,
                fmt_ts(s.started_at),
                fmt_ts(s.ended_at),
                (s.ended_at - s.started_at).max(0),
                s.source_type,
                s.app_name,
                s.app_bundle_id,
                s.window_title.as_deref().unwrap_or("-"),
                s.url.as_deref().unwrap_or("-"),
                s.context_anchor.as_deref().unwrap_or("-"),
                s.token_estimate,
                detail.frames.len(),
                s.content
            );

            if !detail.frames.is_empty() {
                out.push_str("\n--- Retained Visual Snapshots (7-Day Loop) ---\n");
                for f in detail.frames.iter().take(10) {
                    if !f.video_chunk_path.is_empty() {
                        out.push_str(&format!(
                            "- [{}] {} (ocr_boxes={})\n",
                            fmt_ts(f.captured_at),
                            f.video_chunk_path,
                            f.has_ocr_boxes
                        ));
                    }
                }
            }

            Ok(out)
        }
        "resume_context" => {
            let topic = args
                .get("topic")
                .and_then(Value::as_str)
                .ok_or_else(|| "Missing required string parameter 'topic'".to_string())?;
            let lookback_days = args
                .get("lookback_days")
                .and_then(Value::as_u64)
                .unwrap_or(14)
                .clamp(1, 90) as u32;
            let window_minutes = args
                .get("window_minutes")
                .and_then(Value::as_u64)
                .unwrap_or(10)
                .clamp(1, 120) as u32;

            let bundle = db
                .resume_context(topic, lookback_days, window_minutes, now_ts)
                .map_err(|e| e.to_string())?;

            Ok(format_resume_bundle_markdown(&bundle))
        }
        other => Err(format!("Unknown MCP tool '{}'", other)),
    }
}

pub fn format_resume_bundle_markdown(bundle: &crate::db::ResumeBundle) -> String {
    if !bundle.found {
        return format!(
            "No recent activity found for topic '{}' in local memory.",
            bundle.topic
        );
    }

    let mut out = format!(
        "# Context Resume Checkpoint: `{}`\n\
         - Active Window: {} .. {}\n\
         - Involved Apps: {}\n\
         - Context Anchors: {}\n",
        bundle.topic,
        bundle.anchor_window_start.map(fmt_ts).unwrap_or_default(),
        bundle.anchor_window_end.map(fmt_ts).unwrap_or_default(),
        bundle.involved_apps.join(", "),
        if bundle.context_anchors.is_empty() {
            "-".to_string()
        } else {
            bundle.context_anchors.join(", ")
        }
    );

    if !bundle.key_urls.is_empty() {
        out.push_str("- Key URLs:\n");
        for u in &bundle.key_urls {
            out.push_str(&format!("  * {}\n", u));
        }
    }

    out.push_str("\n## 1. Tail Primary Sessions (Where Work Stopped)\n");
    for p in &bundle.primary_sessions {
        out.push_str(&format!(
            "\n### [session_id={}] {} ({}) | {} .. {}\nTitle: {} | URL: {}\n```\n{}\n```\n",
            p.id,
            p.app_name,
            p.source_type,
            fmt_ts(p.started_at),
            fmt_ts_hm(p.ended_at),
            p.window_title.as_deref().unwrap_or("-"),
            p.url.as_deref().unwrap_or("-"),
            p.content
        ));
    }

    if !bundle.companion_sessions.is_empty() {
        out.push_str("\n## 2. Cross-App Companion Context (Chats, Meetings, Reference Pages in Time Window)\n");
        for c in &bundle.companion_sessions {
            out.push_str(&format!(
                "- [session_id={}] {} ({}) @ {} | title={} | url={}\n  excerpt: {}\n",
                c.session_id,
                c.app_name,
                c.source_type,
                fmt_ts_hm(c.started_at),
                c.window_title.as_deref().unwrap_or("-"),
                c.url.as_deref().unwrap_or("-"),
                c.excerpt.replace('\n', " ")
            ));
        }
    }

    out.push_str(
        "\n## 3. Agent Resume Anchors Prompt\n\
         Use the deterministic ground-truth records above to summarize for the user:\n\
         1. 上次停在哪一步 (Last active step)\n\
         2. 卡在何处 / 等谁反馈 (Blockers or pending replies)\n\
         3. 已排除哪些方案 (Ruled-out approaches)\n\
         4. 当时的关键文件与网页 (Key files & URLs to reopen)\n",
    );

    out
}

fn fmt_ts(ts: i64) -> String {
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_else(|| ts.to_string())
}

fn fmt_ts_hm(ts: i64) -> String {
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|dt| dt.format("%H:%M:%S").to_string())
        .unwrap_or_else(|| ts.to_string())
}
