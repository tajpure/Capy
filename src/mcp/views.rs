//! On-demand Shuttle views. Keep legacy reports and compact searches unchanged.
use super::{fmt_ts, screenshot_blocks, slice_chars, text_content, CapyDb, McpConfig, ToolOutput};
use crate::bridge::reading_blocks;
use crate::db::SessionDetail;
use serde_json::{json, Value};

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
                "window_title": item.window_title,
                "started_at": item.start_ts,
                "ended_at": item.end_ts,
                "start_local": item.start_local,
                "end_local": item.end_local,
                "context_anchor": item.context_anchor,
                "url": item.url,
            })
        })
        .collect();
    Ok(structured(json!({
        "view": "timeline", "scope": "day", "date": overview.date,
        "total_sessions": overview.total_sessions, "sessions": sessions,
    })))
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
    let mut data = json!({
        "view": view,
        "session_id": session.id,
        "source_type": session.source_type,
        "app_name": session.app_name,
        "app_bundle_id": session.app_bundle_id,
        "window_title": session.window_title,
        "url": session.url,
        "context_anchor": session.context_anchor,
        "started_at": session.started_at,
        "ended_at": session.ended_at,
        "frame_count": detail.frames.len(),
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
            return Ok(structured(data));
        }
        Some("raw") => {
            let (text, total_chars, truncated, next_offset) =
                slice_chars(&session.content, offset, max_chars);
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
            let (text, total_chars, truncated, next_offset) = slice_chars(
                pane.as_deref().unwrap_or(&session.content),
                offset,
                max_chars,
            );
            let blocks = reading_blocks(&session.app_bundle_id, Some(&text), None)
                .map_err(|_| "Could not format session text. Try view=raw.")?;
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
            let blocks = reading_blocks(&session.app_bundle_id, None, Some(&boxes))
                .map_err(|_| unavailable)?;
            if blocks.is_empty() {
                return Err(unavailable.into());
            }
            data["frame_id"] = json!(frame.id);
            data["captured_at"] = json!(frame.captured_at);
            data["blocks"] = json!(blocks);
            images = std::slice::from_ref(frame);
        }
        _ => return Err("Expected view to be frame, session, raw or timeline".into()),
    }
    let (attachments, times) = screenshot_blocks(db, images, cfg, attach);
    if !times.is_empty() {
        data["attached_image_times"] = json!(times);
    }
    let mut output = structured(data);
    output.content.extend(attachments);
    Ok(output)
}
