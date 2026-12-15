//! On-demand Shuttle views. Keep legacy reports and compact searches unchanged.
use super::{
    capture_health, fmt_ts, screenshot_blocks, slice_chars, text_content, CapyDb, McpConfig,
    ToolOutput,
};
use crate::bridge::reading_blocks;
use crate::db::SessionDetail;
use crate::redact::{redact_opt, redact_secrets};
use serde_json::{json, Value};

fn redact_blocks(blocks: &mut [crate::bridge::ReadingBlock]) {
    for b in blocks {
        b.text = redact_secrets(&b.text);
    }
}

fn structured(data: Value) -> ToolOutput {
    // Clients that only forward text to the model receive the same object.
    let mut output = text_content(data.to_string());
    output.structured = Some(data);
    output
}

pub(super) fn day(db: &CapyDb, date: &str) -> Result<ToolOutput, String> {
    let overview = db.timeline(date, false).map_err(|e| e.to_string())?;
    let sessions: Vec<_> = overview
        .items
        .iter()
        .map(|item| {
            json!({
                "session_id": item.session_ids[0],
                "app_name": item.app_name,
                "source_type": item.source_type,
                "window_title": redact_opt(item.window_title.as_deref()),
                "started_at": item.start_ts,
                "ended_at": item.end_ts,
                "start_local": item.start_local,
                "end_local": item.end_local,
                "context_anchor": item.context_anchor,
                "url": redact_opt(item.url.as_deref()),
            })
        })
        .collect();
    let (capture_status, last_captured_at) = capture_health(db);
    let mut output = structured(json!({
        "view": "timeline", "scope": "day", "date": overview.date,
        "total_sessions": overview.total_sessions, "sessions": sessions,
        "history_access": "allowed", "capture_status": capture_status,
        "last_captured_at": last_captured_at.map(fmt_ts),
    }));
    for item in &overview.items {
        output
            .receipt
            .add(item.session_ids[0], &item.app_name, "metadata");
    }
    Ok(output)
}

pub(super) fn detail(
    db: &CapyDb,
    detail: &SessionDetail,
    args: &Value,
    cfg: &McpConfig,
    attach: bool,
    offset: usize,
    max_chars: usize,
) -> Result<ToolOutput, String> {
    let view = args.get("view").and_then(Value::as_str);
    if args.get("frame_id").is_some() && view != Some("frame") {
        return Err("frame_id requires view=frame".into());
    }
    let session = &detail.session;
    let (capture_status, last_captured_at) = capture_health(db);
    let mut data = json!({
        "view": view,
        "session_id": session.id,
        "source_type": session.source_type,
        "app_name": session.app_name,
        "app_bundle_id": session.app_bundle_id,
        "window_title": redact_opt(session.window_title.as_deref()),
        "url": redact_opt(session.url.as_deref()),
        "context_anchor": session.context_anchor,
        "started_at": session.started_at,
        "ended_at": session.ended_at,
        "start_local": fmt_ts(session.started_at),
        "end_local": fmt_ts(session.ended_at),
        "shuttle_url": format!("capy://session/{}", session.id),
        "frame_count": detail.frames.len(),
        "history_access": "allowed", "capture_status": capture_status,
        "last_captured_at": last_captured_at.map(fmt_ts),
    });
    let mut images = detail.frames.as_slice();
    match view {
        Some("timeline") => {
            data["scope"] = json!("session");
            data["frames"] = Value::Array(
                detail
                    .frames
                    .iter()
                    .map(|frame| {
                        json!({
                            "frame_id": frame.id,
                            "captured_at": frame.captured_at,
                            "time_local": fmt_ts(frame.captured_at),
                            "has_ocr_boxes": frame.has_ocr_boxes,
                        })
                    })
                    .collect(),
            );
            let mut output = structured(data);
            output
                .receipt
                .add(session.id, &session.app_name, "timeline");
            return Ok(output);
        }
        Some("raw") => {
            let redacted = redact_secrets(&session.content);
            let (text, total_chars, truncated, next_offset) =
                slice_chars(&redacted, offset, max_chars);
            data["text"] = json!(text);
            if truncated {
                data["truncated"] = json!(true);
                data["offset"] = json!(offset.min(total_chars));
                data["total_chars"] = json!(total_chars);
                if let Some(next) = next_offset {
                    data["next_offset"] = json!(next);
                }
            }
        }
        Some("session") => {
            let pane = db.chat_session_text(detail);
            let redacted = redact_secrets(pane.as_deref().unwrap_or(&session.content));
            let (text, total_chars, truncated, next_offset) =
                slice_chars(&redacted, offset, max_chars);
            let mut blocks = reading_blocks(&session.app_bundle_id, Some(&text), None)
                .map_err(|_| "Could not format session text. Try view=raw.")?;
            redact_blocks(&mut blocks);
            data["blocks"] = json!(blocks);
            if truncated {
                data["truncated"] = json!(true);
                data["offset"] = json!(offset.min(total_chars));
                data["total_chars"] = json!(total_chars);
                if let Some(next) = next_offset {
                    data["next_offset"] = json!(next);
                }
            }
        }
        Some("frame") => {
            let frame = if let Some(id) = args.get("frame_id") {
                let id = id
                    .as_i64()
                    .filter(|id| *id > 0)
                    .ok_or("frame_id must be a positive integer")?;
                detail
                    .frames
                    .iter()
                    .find(|f| f.id == id)
                    .ok_or("Frame not found in this session. Check view=timeline.")?
            } else {
                detail
                    .frames
                    .iter()
                    .rev()
                    .find(|f| f.has_ocr_boxes)
                    .ok_or("No saved OCR frame in this session. Try view=session.")?
            };
            let unavailable = "No readable OCR for this frame. Try view=timeline or view=session.";
            let boxes = db
                .frame_ocr(session.id, frame.id)
                .map_err(|_| unavailable)?;
            let mut blocks = reading_blocks(&session.app_bundle_id, None, Some(&boxes))
                .map_err(|_| unavailable)?;
            redact_blocks(&mut blocks);
            if blocks.is_empty() {
                return Err(unavailable.into());
            }
            data["frame_id"] = json!(frame.id);
            data["captured_at"] = json!(frame.captured_at);
            data["shuttle_url"] =
                json!(format!("capy://session/{}?frame={}", session.id, frame.id));
            data["blocks"] = json!(blocks);
            images = std::slice::from_ref(frame);
        }
        _ => return Err("Expected view to be frame, session, raw or timeline".into()),
    }
    let (attachments, times) = screenshot_blocks(db, images, cfg, attach);
    if !times.is_empty() {
        data["attached_image_times"] = json!(times);
    }
    let kind = if data["text"] == "" || data["blocks"].as_array().is_some_and(Vec::is_empty) {
        "metadata"
    } else {
        view.unwrap_or("text")
    };
    let mut output = structured(data);
    let data = output.structured.as_ref().unwrap();
    let body = data["text"].as_str().map(str::to_owned).unwrap_or_else(|| {
        data["blocks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    });
    output
        .receipt
        .add_text(session.id, &session.app_name, kind, &body);
    output.content.extend(attachments);
    Ok(output)
}
