//! Recover titled content panes from saved text coordinates, without reading screenshots.
use super::*;
use crate::app_ocr::{active_layout, chat_pane};
use crate::config::{AnchorRulesConfig, ChatLayout};
use crate::pipeline::normalize_line;

pub struct PanePreview {
    pub captured_at: i64,
    pub title: String,
    pub lines: Vec<String>,
}

impl CapyDb {
    pub fn set_anchor_rules(&mut self, rules: AnchorRulesConfig) {
        self.anchors = rules;
    }

    // A readable view of older sessions can omit sidebar lines while their
    // coordinates still exist. Never add frame-only text or rewrite history.
    pub(crate) fn chat_session_text(&self, detail: &SessionDetail) -> Option<String> {
        let s = &detail.session;
        if s.source_type != "screen" || !(1..=12).contains(&detail.frames.len()) {
            return None;
        }
        let layout = active_layout(&s.app_bundle_id, &s.app_name, &self.anchors)?;
        let mut seen = BTreeSet::new();
        let mut keep = BTreeSet::new();
        let mut size = 0;
        for frame in &detail.frames {
            if !frame.has_ocr_boxes || !(s.started_at..=s.ended_at).contains(&frame.captured_at) {
                return None;
            }
            let boxes = self.frame_ocr(s.id, frame.id).ok()?;
            size += boxes.iter().map(|b| b.text.len()).sum::<usize>();
            if size > 512 * 1024 {
                return None;
            }
            let pane = chat_pane(&boxes, layout)?;
            keep.insert(normalize_line(pane.title));
            keep.insert(normalize_line(pane.original_title));
            keep.extend(pane.lines.iter().map(|line| normalize_line(line)));
            seen.extend(boxes.iter().map(|b| normalize_line(&b.text)));
        }
        let lines: Vec<_> = s
            .content
            .lines()
            .filter(|line| {
                let normalized = normalize_line(line);
                !seen.contains(&normalized) || keep.contains(&normalized)
            })
            .collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    /// Use just the most recent readable view of each pane in this session.
    pub fn pane_previews(&self, session_id: i64) -> Result<Vec<PanePreview>> {
        let Some((bundle, app)) = self
            .conn
            .query_row(
                "SELECT app_bundle_id, app_name FROM sessions WHERE id=?1",
                [session_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?
        else {
            return Ok(Vec::new());
        };
        let layout = active_layout(&bundle, &app, &self.anchors);
        let mut stmt = self.conn.prepare(
            "SELECT id, captured_at FROM frames
             WHERE session_id = ?1 AND ocr_boxes_zstd IS NOT NULL
               AND captured_at BETWEEN (SELECT started_at FROM sessions WHERE id = ?1)
                                   AND (SELECT ended_at FROM sessions WHERE id = ?1)
             ORDER BY captured_at DESC, id DESC LIMIT 12",
        )?;
        let frames = stmt.query_map([session_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        let mut panes = Vec::new();
        let mut seen = BTreeSet::new();
        for frame in frames {
            let (id, captured_at) = frame?;
            // An expired or damaged frame should not prevent reading earlier ones.
            let Ok(boxes) = self.frame_ocr(session_id, id) else {
                continue;
            };
            let parsed = match layout {
                Some(layout) => {
                    chat_pane(&boxes, layout).map(|pane| (pane.title.to_owned(), pane.lines))
                }
                None => main_pane(&boxes),
            };
            let Some((title, lines)) = parsed else {
                continue;
            };
            if seen.insert(title.clone()) {
                panes.push(PanePreview {
                    captured_at,
                    title,
                    lines,
                });
            }
        }
        Ok(panes)
    }
}

impl SessionRecord {
    /// Keep line boundaries for terminal output, code and single-column text.
    pub fn preview_lines(&self) -> Vec<&str> {
        if permission_sheet(self.content.lines()) {
            return Vec::new();
        }
        let mut lines: Vec<_> = self
            .content
            .lines()
            .map(str::trim_end)
            .filter(|s| !s.is_empty() && *s != "...(truncated)...")
            .collect();
        lines.dedup();
        lines
    }
}

fn permission_sheet<'a>(lines: impl Iterator<Item = &'a str>) -> bool {
    let (mut keychain, mut action) = (false, false);
    for line in lines {
        keychain |= line.contains("钥匙串")
            || line.contains("鑰匙圈")
            || line.to_ascii_lowercase().contains("keychain");
        action |= matches!(
            line.trim(),
            "始终允许" | "永遠允許" | "Always Allow" | "允许" | "允許" | "Allow"
        ) || line.contains("Database Key");
    }
    keychain && action
}

pub(crate) fn pane_header<'a>(
    boxes: &'a [OcrBox],
    layout: Option<&ChatLayout>,
) -> Option<(&'a OcrBox, &'a str)> {
    // System permission sheets overlap the main pane. Require both a system
    // label and an action so a discussion about Keychain is still readable.
    if permission_sheet(boxes.iter().map(|b| b.text.as_str())) {
        return None;
    }
    // Look for a short top row spanning two columns, then verify that
    // multiple rows stay inside the left rail. Chat layouts require a
    // known sidebar control too, since they also affect indexed text.
    let [left, right] = layout.map_or([0.2, 0.55], |l| l.header_x.map(|v| v as f32));
    let top_limit = layout.map_or(0.12, |l| l.header_max_y as f32);
    let sidebar_control = |b: &OcrBox| {
        layout.is_some_and(|l| {
            let text = b
                .text
                .trim()
                .trim_start_matches(|c: char| !c.is_alphanumeric());
            // Vision often reads the magnifying glass as a Q.
            let text = text.strip_prefix('Q').unwrap_or(text).trim_start();
            l.sidebar_labels.iter().any(|label| {
                text.to_ascii_lowercase()
                    .starts_with(&label.trim().to_ascii_lowercase())
            })
        })
    };
    let top = boxes
        .iter()
        .filter(|b| {
            b.y < top_limit
                && b.x < right
                && match layout {
                    Some(_) => sidebar_control(b),
                    None => {
                        b.x < 0.30 && b.text.chars().filter(|c| c.is_alphanumeric()).count() >= 2
                    }
                }
        })
        .min_by(|a, b| a.y.total_cmp(&b.y))?;
    let candidates = boxes.iter().filter(|b| {
        (left..=right).contains(&b.x)
            && (layout.is_none() || (b.y < top_limit && !sidebar_control(b)))
            && b.x > top.x + top.w + 0.04
            && (b.y - top.y).abs() < top.h.max(b.h) + if layout.is_some() { 0.04 } else { 0. }
            && b.text.chars().filter(|c| c.is_alphanumeric()).count() >= 2
    });
    let leftmost = candidates.clone().min_by(|a, b| a.x.total_cmp(&b.x))?;
    // A subtitle can start a pixel to the left of the real chat title.
    let header = if layout.is_some() {
        candidates
            .filter(|b| b.x <= leftmost.x + 0.01)
            .min_by(|a, b| a.y.total_cmp(&b.y))?
    } else {
        leftmost
    };
    let edge = header.x;
    let below = header.y + header.h;
    let mut rail = 0;
    let mut rail_top = 1f32;
    let mut rail_bottom = 0f32;
    for b in boxes.iter().filter(|b| b.y >= below && b.x + 0.01 < edge) {
        // Text crossing the proposed divider suggests a single wide column.
        if b.x + b.w > edge + 0.01 {
            return None;
        }
        rail_top = rail_top.min(b.y);
        rail_bottom = rail_bottom.max(b.y);
        rail += 1;
    }
    if rail < 2 || (layout.is_some() && rail_bottom - rail_top < 0.02) {
        return None;
    }
    let title = header.text.trim();
    // A changing numeric badge should not split one heading into several.
    let title = title
        .rfind(['(', '（'])
        .and_then(|i| {
            let suffix = &title[i..];
            let end = suffix.find([')', '）'])?;
            if suffix[end..].chars().count() > 2 {
                return None;
            }
            let digits = suffix[..end].trim_start_matches(['(', '（']).trim();
            (!digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
                .then(|| title[..i].trim())
        })
        .unwrap_or(title);
    if title.is_empty() {
        return None;
    }

    Some((header, title))
}

fn main_pane(boxes: &[OcrBox]) -> Option<(String, Vec<String>)> {
    let (header, title) = pane_header(boxes, None)?;
    let mut body: Vec<_> = boxes
        .iter()
        .filter(|b| {
            let t = b.text.trim();
            b.x + 0.01 >= header.x
                && b.y >= header.y + header.h
                && b.confidence >= 0.5
                && !t.is_empty()
                && !(t.contains([':', '：'])
                    && t.chars()
                        .all(|c| c.is_ascii_digit() || matches!(c, ':' | '：' | '.' | ' ')))
        })
        .collect();
    body.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
    let mut lines: Vec<_> = body.iter().map(|b| b.text.trim().to_owned()).collect();
    lines.dedup();
    (!lines.is_empty()).then(|| (title.to_owned(), lines))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(text: &str, x: f32, y: f32) -> OcrBox {
        OcrBox {
            text: text.into(),
            x,
            y,
            w: 0.08,
            h: 0.025,
            confidence: 1.0,
        }
    }

    fn pane(title: &str, message: &str, left: f32) -> Vec<OcrBox> {
        vec![
            block("Q 搜索", 0.07, 0.04),
            block("十", left - 0.09, 0.04),
            block(title, left, 0.04),
            block("Unread chat", 0.12, 0.24),
            block("11:40", 0.69, 0.21),
            block(message, left + 0.05, 0.32),
            block("发件人", left + 0.03, 0.27),
            block("另一会话摘要", 0.13, 0.35),
        ]
    }

    #[test]
    fn pane_follows_the_header_and_excludes_sidebar_times_and_dialogs() {
        for left in [0.30, 0.49] {
            let mut boxes = pane("例会群（125）口", "钥匙串怎么用？", left);
            assert_eq!(
                main_pane(&boxes),
                Some((
                    "例会群".into(),
                    vec!["发件人".into(), "钥匙串怎么用？".into()]
                ))
            );
            boxes.push(block("始终允许", 0.6, 0.4));
            assert!(main_pane(&boxes).is_none());
            assert!(main_pane(&boxes[2..8]).is_none());
        }
    }

    #[test]
    fn a_document_rail_needs_no_search_label_and_a_single_column_is_preserved() {
        let mut boxes = pane("Release notes", "Testing complete", 0.34);
        boxes[0].text = "Folders".into();
        assert_eq!(main_pane(&boxes).unwrap().0, "Release notes");
        boxes[3].w = 0.65;
        assert!(main_pane(&boxes).is_none());
    }

    #[test]
    fn legacy_chat_view_only_removes_confirmed_sidebar_text() -> Result<()> {
        let mut db = CapyDb::in_memory(Path::new(":memory:"))?;
        let original = "工作群(12)\nQ 搜索\nUnread chat\n订单确认\n另一会话摘要";
        let session = NewSession {
            source_type: "screen".into(),
            app_bundle_id: "com.tencent.xinWeChat".into(),
            app_name: "微信".into(),
            window_title: Some("微信".into()),
            url: None,
            context_anchor: None,
            content: original.into(),
            token_estimate: 10,
            started_at: 1,
            ended_at: 1,
        };
        let frame = NewFrame {
            video_chunk_path: String::new(),
            frame_offset_ms: 0,
            captured_at: 1,
            ocr_boxes_zstd: Some(compress_ocr_boxes(&pane("工作群(12)", "订单确认", 0.35))?),
        };
        let id = db.insert_session_with_frames(&session, &[frame])?;
        let detail = db.read_session_detail(id)?.unwrap();
        assert_eq!(
            db.chat_session_text(&detail).as_deref(),
            Some("工作群(12)\n订单确认")
        );
        assert_eq!(
            db.read_session_detail(id)?.unwrap().session.content,
            original
        );
        db.anchors.wechat.enabled = false;
        assert!(db.chat_session_text(&detail).is_none());
        Ok(())
    }

    #[test]
    fn split_a_single_window_by_heading_and_skip_unreadable_frames() -> Result<()> {
        let mut db = CapyDb::in_memory(Path::new(":memory:"))?;
        let mut frames = Vec::new();
        for (ts, title, message) in [
            (1, "工作群(12)", "周五"),
            (2, "小组群", "早上"),
            (3, "小组群", "下午"),
        ] {
            frames.push(NewFrame {
                video_chunk_path: String::new(),
                frame_offset_ms: 0,
                ocr_boxes_zstd: Some(compress_ocr_boxes(&pane(title, message, 0.35))?),
                captured_at: ts,
            });
        }
        frames.push(NewFrame {
            video_chunk_path: String::new(),
            frame_offset_ms: 0,
            ocr_boxes_zstd: Some(vec![1, 2, 3]),
            captured_at: 4,
        });
        let session = NewSession {
            source_type: "screen".into(),
            app_bundle_id: "example.reader".into(),
            app_name: "Reader".into(),
            window_title: Some("Reader".into()),
            url: None,
            context_anchor: None,
            content: "merged text".into(),
            token_estimate: 10,
            started_at: 1,
            ended_at: 4,
        };
        let id = db.insert_session_with_frames(&session, &frames)?;
        let panes = db.pane_previews(id)?;
        assert_eq!(panes.len(), 2);
        assert_eq!(panes[0].title, "小组群");
        assert_eq!(panes[0].lines, ["发件人", "下午"]);
        assert_eq!(panes[1].title, "工作群");
        assert_eq!(panes[1].lines, ["发件人", "周五"]);
        assert!(db.pane_previews(id + 1)?.is_empty());
        Ok(())
    }
}
