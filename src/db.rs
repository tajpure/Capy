use crate::bridge::OcrBox;
use crate::config::{set_private_dir_perms, set_private_file_perms};
use anyhow::{anyhow, Context, Result};
use chrono::{Local, NaiveDate, TimeZone};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Hard upper bound on decompressed OCR boxes JSON payload (8 MiB) to prevent Zstd decompression bombs.
const MAX_OCR_DECOMPRESS_BYTES: usize = 8 * 1024 * 1024;
/// Hard cap on decomposed search terms per query to prevent Query Amplification DoS.
const MAX_DECOMPOSED_TERMS: usize = 10;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewSession {
    pub source_type: String,
    pub app_bundle_id: String,
    pub app_name: String,
    pub window_title: Option<String>,
    pub url: Option<String>,
    pub context_anchor: Option<String>,
    pub content: String,
    pub token_estimate: i64,
    pub started_at: i64,
    pub ended_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewFrame {
    pub video_chunk_path: String,
    pub frame_offset_ms: i64,
    pub ocr_boxes_zstd: Option<Vec<u8>>,
    pub captured_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRecord {
    pub id: i64,
    pub source_type: String,
    pub app_bundle_id: String,
    pub app_name: String,
    pub window_title: Option<String>,
    pub url: Option<String>,
    pub context_anchor: Option<String>,
    pub content: String,
    pub token_estimate: i64,
    pub started_at: i64,
    pub ended_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub session_id: i64,
    pub source_type: String,
    pub app_bundle_id: String,
    pub app_name: String,
    pub window_title: Option<String>,
    pub url: Option<String>,
    pub context_anchor: Option<String>,
    pub snippet: String,
    pub token_estimate: i64,
    pub started_at: i64,
    pub ended_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimelineItem {
    pub start_ts: i64,
    pub end_ts: i64,
    pub start_local: String,
    pub end_local: String,
    pub duration_secs: i64,
    pub source_type: String,
    pub app_name: String,
    pub window_title: Option<String>,
    pub url: Option<String>,
    pub context_anchor: Option<String>,
    pub total_tokens: i64,
    pub session_ids: Vec<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct TimelineQuery<'a> {
    pub date: Option<&'a str>,
    pub since_ts: Option<i64>,
    pub app: Option<&'a str>,
    pub merge_adjacent: bool,
    pub recent_first: bool,
    pub limit: Option<usize>,
    pub include_preview: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimelineOverview {
    pub date: String,
    pub total_sessions: usize,
    pub total_active_secs: i64,
    pub total_tokens: i64,
    pub items: Vec<TimelineItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FrameMeta {
    pub id: i64,
    pub video_chunk_path: String,
    pub frame_offset_ms: i64,
    pub captured_at: i64,
    pub has_ocr_boxes: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionDetail {
    pub session: SessionRecord,
    pub frames: Vec<FrameMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompanionExcerpt {
    pub session_id: i64,
    pub source_type: String,
    pub app_name: String,
    pub window_title: Option<String>,
    pub url: Option<String>,
    pub started_at: i64,
    pub ended_at: i64,
    pub excerpt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

/// Unresolved terminal runs are references only, never selected evidence.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResumeConflict {
    pub file: String,
    pub session_ids: Vec<i64>,
}

impl std::fmt::Display for ResumeConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Conflicting runs for {}. Project unverified. No result selected. Check",
            self.file
        )?;
        for id in &self.session_ids {
            write!(f, " #{id}")?;
        }
        Ok(())
    }
}

/// A reference for disambiguation, never an excerpt from a competing task.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResumeCandidate {
    pub session_id: i64,
    pub app: String,
    pub started_at: i64,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct ResumeBundle {
    /// Older evidence in the same conversation. Its body was not returned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_session: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<ResumeCandidate>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<ResumeConflict>,
    pub topic: String,
    pub found: bool,
    pub anchor_window_start: Option<i64>,
    pub anchor_window_end: Option<i64>,
    pub primary_sessions: Vec<SessionRecord>,
    /// Primary records shortened by the resume excerpt budget, after time filtering.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub truncated_session_ids: Vec<i64>,
    /// A suspension cue in the selected discussion. Verify against the text.
    #[serde(default)]
    pub possible_hold: bool,
    pub companion_sessions: Vec<CompanionExcerpt>,
    pub key_urls: Vec<String>,
    pub involved_apps: Vec<String>,
    pub context_anchors: Vec<String>,
    /// Actual lookback window applied (in seconds), when bounded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lookback_secs: Option<i64>,
    /// Whether an implicit recent-focus window automatically widened (e.g. 15m -> 30m).
    #[serde(default)]
    pub auto_expanded: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PurgeReport {
    pub deleted_frame_rows: usize,
    pub deleted_frame_files: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BurnReport {
    pub deleted_sessions: usize,
    pub deleted_frame_rows: usize,
    pub deleted_frame_files: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbStats {
    pub total_sessions: i64,
    pub today_sessions: i64,
    pub today_chars: i64,
    pub today_tokens: i64,
    pub active_frames: i64,
    pub db_size_bytes: u64,
    pub db_wal_bytes: u64,
    pub visual_cache_bytes: u64,
    pub today_visual_cache_bytes: u64,
    pub media_cache_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShuttleFrameExport {
    pub id: i64,
    pub session_id: i64,
    pub image_path: String,
    pub captured_at: i64,
    pub ocr_boxes_zstd_b64: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShuttleSessionExport {
    pub id: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub search_terms: Vec<String>,
    pub source_type: String,
    pub app_bundle_id: String,
    pub app_name: String,
    pub window_title: String,
    pub url: Option<String>,
    pub context_anchor: Option<String>,
    pub content: String,
    pub token_estimate: i64,
    pub started_at: i64,
    pub ended_at: i64,
    pub frames: Vec<ShuttleFrameExport>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Json,
    Jsonl,
    Markdown,
}

impl ExportFormat {
    pub fn as_str(&self) -> &'static str {
        match self {
            ExportFormat::Json => "json",
            ExportFormat::Jsonl => "jsonl",
            ExportFormat::Markdown => "markdown",
        }
    }

    pub fn file_ext(&self) -> &'static str {
        match self {
            ExportFormat::Json => "json",
            ExportFormat::Jsonl => "jsonl",
            ExportFormat::Markdown => "md",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ExportFilter {
    /// Include sessions with `ended_at >= since_ts`
    pub since_ts: Option<i64>,
    /// Include sessions with `started_at < until_ts`
    pub until_ts: Option<i64>,
    /// Case-insensitive substring match against `app_name` or `app_bundle_id`
    pub app_filter: Option<String>,
    /// Case-insensitive substring match against `content`, `window_title`, `url`, `context_anchor`
    pub query: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportFrame {
    pub captured_at: i64,
    pub frame_offset_ms: i64,
    #[serde(default)]
    #[serde(skip_serializing)]
    pub original_image_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_rel_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ocr_boxes_zstd_b64: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportSession {
    pub id: i64,
    pub source_type: String,
    pub app_bundle_id: String,
    pub app_name: String,
    pub window_title: Option<String>,
    pub url: Option<String>,
    pub context_anchor: Option<String>,
    pub content: String,
    pub token_estimate: i64,
    pub started_at: i64,
    pub ended_at: i64,
    #[serde(default)]
    pub frames: Vec<ExportFrame>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupManifest {
    pub format_version: u32,
    pub exported_at: i64,
    pub app_version: String,
    pub includes_images: bool,
    pub session_count: usize,
    pub frame_count: usize,
    pub sessions: Vec<ExportSession>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportReport {
    pub format: String,
    pub output_path: Option<String>,
    pub with_images: bool,
    pub sessions_exported: usize,
    pub frames_exported: usize,
    pub images_copied: usize,
    pub images_missing: usize,
    pub bytes_written: u64,
}

#[derive(Debug, Clone, Default)]
pub struct ImportOptions {
    pub skip_images: bool,
    pub allow_duplicates: bool,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportReport {
    pub source_path: String,
    pub dry_run: bool,
    pub total_in_backup: usize,
    pub imported_sessions: usize,
    pub skipped_duplicates: usize,
    pub imported_frames: usize,
    pub images_restored: usize,
    pub config_restored: bool,
    pub images_missing: usize,
}

#[derive(Debug, Clone, Default)]
pub struct CleanFilter {
    /// Delete records older than this timestamp (`ended_at < ts` / `captured_at < ts`)
    pub older_than_ts: Option<i64>,
    /// Delete records at or after this timestamp (`ended_at >= ts` / `captured_at >= ts`)
    pub since_ts: Option<i64>,
    /// Delete records starting before this timestamp (`started_at < ts` / `captured_at < ts`)
    pub until_ts: Option<i64>,
    /// Case-insensitive substring filter against `app_name` or `app_bundle_id`
    pub app_filter: Option<String>,
    /// Case-insensitive substring filter against `content`, `window_title`, `url`, `context_anchor`
    pub query: Option<String>,
    /// Specific session IDs to delete
    pub session_ids: Vec<i64>,
    /// Only remove visual frames while preserving permanent `sessions` text
    pub media_only: bool,
    /// Wipe all sessions, topics, and frames
    pub all: bool,
}

impl CleanFilter {
    pub fn has_selective_criteria(&self) -> bool {
        self.older_than_ts.is_some()
            || self.since_ts.is_some()
            || self.until_ts.is_some()
            || self
                .app_filter
                .as_deref()
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false)
            || self
                .query
                .as_deref()
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false)
            || !self.session_ids.is_empty()
    }

    pub fn has_session_only_criteria(&self) -> bool {
        self.app_filter
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
            || self
                .query
                .as_deref()
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false)
            || !self.session_ids.is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleanReport {
    pub dry_run: bool,
    pub media_only: bool,
    pub all: bool,
    pub deleted_sessions: usize,
    pub deleted_frame_rows: usize,
    pub deleted_frame_files: usize,
    pub deleted_orphan_topics: usize,
    pub freed_media_bytes: u64,
}

pub struct CapyDb {
    media_keys: Option<media::MediaKeys>,
    conn: Connection,
    db_path: PathBuf,
    synonym_groups: Vec<Vec<String>>,
    anchors: crate::config::AnchorRulesConfig,
}

use crate::codec::{decode_base64, encode_base64};
impl CapyDb {
    pub fn insert_session_with_frames(
        &mut self,
        session: &NewSession,
        frames: &[NewFrame],
    ) -> Result<i64> {
        self.write_capture(None, session, frames)
    }

    /// Persist a daemon capture batch, automatically merging into the immediately preceding
    /// session for the exact same window if the user briefly switched away for `< 5s` and returned.
    pub(crate) fn merge_or_write_capture(
        &mut self,
        existing: Option<i64>,
        session: &NewSession,
        frames: &[NewFrame],
    ) -> Result<i64> {
        const BRIEF_SWITCH_MERGE_SECS: i64 = 5;
        if existing.is_none() && session.source_type == "screen" {
            let candidate: Option<(i64, String, i64, i64)> = self
                .conn
                .query_row(
                    "SELECT id, content, started_at, ended_at
                     FROM sessions
                     WHERE source_type = 'screen'
                       AND app_bundle_id = ?1
                       AND window_title IS ?2
                       AND url IS ?3
                       AND context_anchor IS ?4
                       AND ended_at >= ?5
                       AND ended_at <= ?6
                     ORDER BY ended_at DESC, id DESC
                     LIMIT 1",
                    params![
                        session.app_bundle_id,
                        session.window_title,
                        session.url,
                        session.context_anchor,
                        session.started_at.saturating_sub(BRIEF_SWITCH_MERGE_SECS),
                        session.started_at,
                    ],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;

            if let Some((prev_id, prev_content, prev_start, prev_end)) = candidate {
                let merged_end = session.ended_at.max(prev_end);
                let merged_dur = merged_end.saturating_sub(prev_start);
                let merged_content = if prev_content.is_empty() {
                    session.content.clone()
                } else if session.content.is_empty() {
                    prev_content
                } else {
                    format!("{prev_content}\n{}", session.content)
                };
                if merged_dur <= crate::pipeline::L4_MAX_DURATION_SECS
                    && merged_content.chars().count() <= crate::pipeline::L4_MAX_CHARS + 1000
                {
                    let merged = NewSession {
                        started_at: prev_start,
                        ended_at: merged_end,
                        token_estimate: crate::pipeline::estimate_tokens(&merged_content),
                        content: merged_content,
                        ..session.clone()
                    };
                    return self.write_capture(Some(prev_id), &merged, frames);
                }
            }
        }
        self.write_capture(existing, session, frames)
    }

    /// Update only an extant active row. A concurrent deletion must never
    /// resurrect previously committed text. FTS triggers run in the same tx.
    pub(crate) fn write_capture(
        &mut self,
        existing: Option<i64>,
        session: &NewSession,
        frames: &[NewFrame],
    ) -> Result<i64> {
        let tx = self.conn.transaction()?;
        let session_id =
            if let Some(id) = existing {
                let changed = tx.execute(
                "UPDATE sessions SET content=?1, token_estimate=?2, ended_at=?3, context_anchor=?4
                 WHERE id=?5 AND started_at=?6 AND app_bundle_id=?7 AND source_type='screen'",
                params![session.content,session.token_estimate,session.ended_at,
                        session.context_anchor,id,session.started_at,session.app_bundle_id],
            )?;
                anyhow::ensure!(changed == 1, "Active capture was removed during checkpoint");
                id
            } else {
                tx.execute(
                    "INSERT INTO sessions (
                    source_type, app_bundle_id, app_name, window_title, url,
                    context_anchor, content, token_estimate, started_at, ended_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    params![
                        session.source_type,
                        session.app_bundle_id,
                        session.app_name,
                        session.window_title,
                        session.url,
                        session.context_anchor,
                        session.content,
                        session.token_estimate,
                        session.started_at,
                        session.ended_at,
                    ],
                )?;
                tx.last_insert_rowid()
            };

        for f in frames {
            tx.execute(
                "INSERT INTO frames (
                    session_id, video_chunk_path, frame_offset_ms, ocr_boxes_zstd, captured_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    session_id,
                    f.video_chunk_path,
                    f.frame_offset_ms,
                    f.ocr_boxes_zstd,
                    f.captured_at,
                ],
            )?;
        }

        // Level-1 zero-compute deterministic rule linking into derived `topics` table
        // without touching the immutable `sessions` record.
        if let Some(anchor) = session.context_anchor.as_deref() {
            let trimmed = anchor.trim();
            if !trimmed.is_empty() && !trimmed.starts_with("app:") {
                tx.execute(
                    "INSERT INTO topics (title, status, updated_at)
                     VALUES (?1, 'active', ?2)
                     ON CONFLICT(title) DO UPDATE SET updated_at = excluded.updated_at",
                    params![trimmed, session.ended_at],
                )?;
                let topic_id: i64 = tx.query_row(
                    "SELECT id FROM topics WHERE title = ?1",
                    params![trimmed],
                    |r| r.get(0),
                )?;
                tx.execute(
                    "INSERT OR IGNORE INTO session_topics (session_id, topic_id, assign_source)
                     VALUES (?1, ?2, 'rule')",
                    params![session_id, topic_id],
                )?;
            }
        }

        search_index::flush(&tx)?;
        tx.commit()?;
        Ok(session_id)
    }

    /// Fetch only the requested frame, checking ownership again at read time.
    pub(crate) fn frame_ocr(&self, session_id: i64, frame_id: i64) -> Result<Vec<OcrBox>> {
        let blob: Vec<u8> = self.conn.query_row(
            "SELECT ocr_boxes_zstd FROM frames WHERE session_id = ?1 AND id = ?2
             AND length(ocr_boxes_zstd) BETWEEN 1 AND ?3",
            params![session_id, frame_id, MAX_OCR_DECOMPRESS_BYTES],
            |row| row.get(0),
        )?;
        decompress_ocr_boxes(&blob)
    }

    pub fn read_session_detail(&self, session_id: i64) -> Result<Option<SessionDetail>> {
        let session = self
            .conn
            .query_row(
                "SELECT id, source_type, app_bundle_id, app_name, window_title, url,
                        context_anchor, content, token_estimate, started_at, ended_at
                 FROM sessions
                 WHERE id = ?1",
                params![session_id],
                map_session_row,
            )
            .optional()?;

        let Some(session) = session else {
            return Ok(None);
        };

        let mut frame_stmt = self.conn.prepare(
            "SELECT id, video_chunk_path, frame_offset_ms, ocr_boxes_zstd IS NOT NULL, captured_at
             FROM frames
             WHERE session_id = ?1
             ORDER BY captured_at ASC, id ASC",
        )?;
        let frames_iter = frame_stmt.query_map(params![session_id], |r| {
            Ok(FrameMeta {
                id: r.get(0)?,
                video_chunk_path: r.get(1)?,
                frame_offset_ms: r.get(2)?,
                has_ocr_boxes: r.get(3)?,
                captured_at: r.get(4)?,
            })
        })?;
        let mut frames = Vec::new();
        for f in frames_iter {
            frames.push(f?);
        }

        Ok(Some(SessionDetail { session, frames }))
    }

    pub fn get_timeline_overview(&self, date_str: &str) -> Result<TimelineOverview> {
        self.timeline(date_str, true)
    }

    pub(crate) fn timeline(
        &self,
        date_str: &str,
        merge_adjacent: bool,
    ) -> Result<TimelineOverview> {
        self.query_timeline(
            &TimelineQuery {
                date: Some(date_str),
                merge_adjacent,
                ..Default::default()
            },
            Local::now().timestamp(),
        )
    }

    /// Unified timeline/session listing query with optional date, relative time window,
    /// app filter, adjacent merging (`view=summary`), sort order, limit, and short previews.
    pub fn query_timeline(&self, q: &TimelineQuery<'_>, now_ts: i64) -> Result<TimelineOverview> {
        let (label, win_start, win_end) = if let Some(date_str) =
            q.date.filter(|s| !s.trim().is_empty())
        {
            let parsed_date = NaiveDate::parse_from_str(date_str.trim(), "%Y-%m-%d")
                .with_context(|| format!("Invalid date '{}' (expected YYYY-MM-DD)", date_str))?;

            let start_naive = parsed_date
                .and_hms_opt(0, 0, 0)
                .expect("valid midnight timestamp");
            let next_naive = start_naive + chrono::Duration::days(1);

            let day_start = Local
                .from_local_datetime(&start_naive)
                .earliest()
                .ok_or_else(|| anyhow::anyhow!("Ambiguous local start date"))?
                .timestamp();
            let day_end = Local
                .from_local_datetime(&next_naive)
                .earliest()
                .ok_or_else(|| anyhow::anyhow!("Ambiguous local end date"))?
                .timestamp();
            (
                parsed_date.format("%Y-%m-%d").to_string(),
                day_start,
                day_end,
            )
        } else {
            let since = q.since_ts.unwrap_or(0);
            let label = if q.since_ts.is_some() {
                format!("since {}", format_local_hm(since))
            } else {
                "all".to_string()
            };
            (label, since, now_ts.saturating_add(1))
        };

        let content_expr = if q.include_preview {
            "substr(content, 1, 600) AS content"
        } else {
            "'' AS content"
        };

        let app_filter = q.app.map(str::trim).filter(|s| !s.is_empty());
        let app_like = app_filter.map(|a| format!("%{}%", escape_like(&a.to_ascii_lowercase())));

        let predicate = search_app_predicate(app_like.as_deref());
        let sql = format!(
            "SELECT id, source_type, app_bundle_id, app_name, window_title, url,
                    context_anchor, {content_expr}, token_estimate, started_at, ended_at
             FROM sessions s
             WHERE ended_at >= ?1 AND {predicate} AND started_at < ?3
             ORDER BY started_at ASC, id ASC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let raw_sessions = stmt
            .query_map(params![win_start, app_like, win_end], map_session_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let total_sessions = raw_sessions.len();
        let mut items: Vec<TimelineItem> = Vec::new();
        let mut total_active_secs = 0_i64;
        let mut total_tokens = 0_i64;

        for s in raw_sessions {
            let clamped_start = if q.date.is_some() {
                s.started_at.max(win_start)
            } else {
                s.started_at
            };
            let clamped_end = if q.date.is_some() {
                s.ended_at.min(win_end).max(clamped_start)
            } else {
                s.ended_at.max(clamped_start)
            };
            let dur = (clamped_end - clamped_start).max(1);
            total_active_secs += dur;
            total_tokens += s.token_estimate;

            let can_merge = if let Some(last) = items.last() {
                q.merge_adjacent
                    && last.app_name == s.app_name
                    && last.window_title == s.window_title
                    && last.source_type == s.source_type
                    && (clamped_start - last.end_ts) <= 120
            } else {
                false
            };

            if can_merge {
                let last = items.last_mut().unwrap();
                last.end_ts = last.end_ts.max(clamped_end);
                last.end_local = format_local_hm(last.end_ts);
                last.duration_secs = (last.end_ts - last.start_ts).max(1);
                last.total_tokens += s.token_estimate;
                if last.url.is_none() && s.url.is_some() {
                    last.url = s.url;
                }
                last.session_ids.push(s.id);
            } else {
                let preview = if q.include_preview {
                    let compact = compact_preview(&s.content, 140);
                    (!compact.is_empty()).then_some(compact)
                } else {
                    None
                };
                items.push(TimelineItem {
                    start_ts: clamped_start,
                    end_ts: clamped_end,
                    start_local: format_local_hm(clamped_start),
                    end_local: format_local_hm(clamped_end),
                    duration_secs: dur,
                    source_type: s.source_type,
                    app_name: s.app_name,
                    window_title: s.window_title,
                    url: s.url,
                    context_anchor: s.context_anchor,
                    total_tokens: s.token_estimate,
                    session_ids: vec![s.id],
                    preview,
                });
            }
        }

        if q.recent_first {
            items.reverse();
        }
        if let Some(limit) = q.limit {
            items.truncate(limit);
        }

        Ok(TimelineOverview {
            date: label,
            total_sessions,
            total_active_secs,
            total_tokens,
            items,
        })
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn last_captured_at(&self) -> Option<i64> {
        self.conn
            .query_row("SELECT max(ended_at) FROM sessions", [], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    pub fn checkpoint_wal_passive(&self) {
        let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);");
    }

    pub fn session_range(&self) -> Result<Option<(String, String)>> {
        Ok(self.conn.query_row(
            "SELECT datetime(min(started_at),'unixepoch','localtime'), datetime(max(ended_at),'unixepoch','localtime')
             FROM sessions HAVING count(*) > 0", [], |r| Ok((r.get(0)?, r.get(1)?)),
        ).optional()?)
    }

    pub fn get_stats(&self, today_start_ts: i64, chunks_dir: &Path) -> Result<DbStats> {
        let total_sessions: i64 =
            self.conn
                .query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))?;
        let (today_sessions, today_tokens, today_chars): (i64, i64, i64) = self.conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(token_estimate), 0), COALESCE(SUM(LENGTH(content)), 0)
             FROM sessions
             WHERE started_at >= ?1",
            params![today_start_ts],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let active_frames: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM frames", [], |r| r.get(0))?;

        let db_size_bytes = fs::metadata(&self.db_path).map(|m| m.len()).unwrap_or(0);
        let db_wal_bytes = sqlite_sidecar_bytes(&self.db_path);
        let visual_cache_bytes = dir_size_bytes(chunks_dir);
        let today_folder = Local
            .timestamp_opt(today_start_ts, 0)
            .single()
            .map(|dt| dt.format("%Y-%m-%d").to_string())
            .unwrap_or_else(|| Local::now().format("%Y-%m-%d").to_string());
        let today_visual_cache_bytes = dir_size_bytes(&chunks_dir.join(today_folder));
        let media_cache_bytes = visual_cache_bytes;

        Ok(DbStats {
            total_sessions,
            today_sessions,
            today_chars,
            today_tokens,
            active_frames,
            db_size_bytes,
            db_wal_bytes,
            visual_cache_bytes,
            today_visual_cache_bytes,
            media_cache_bytes,
        })
    }
}

mod schema;
pub use schema::{db_key_account, delete_db_key, enforce_db_file_perms, is_plaintext_sqlite_file};
mod search;
use search::collect_expanded_synonyms;
pub use search::{decompose_query_terms, extract_snippet};
pub mod archive;
mod cleanup;
mod export;
mod handoff;
mod images;
mod media;
mod preview;
mod restore;
mod resume;
pub(crate) use resume::TargetKind;
mod search_index;
#[cfg(test)]
mod search_index_tests;
mod shuttle;
pub(crate) use preview::pane_header;
pub use preview::PanePreview;

fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    cleaned.trim_matches('.').to_string()
}

fn private_directory(path: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    anyhow::ensure!(
        !path.is_symlink(),
        "Refusing symlink directory {}",
        path.display()
    );
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    Ok(())
}

fn create_private(path: &Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

fn write_new_file(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut file = create_private(path)
        .with_context(|| format!("Cannot create {} (use a new destination)", path.display()))?;
    if let Err(err) = file.write_all(bytes).and_then(|_| file.sync_all()) {
        let _ = fs::remove_file(path);
        return Err(err.into());
    }
    Ok(())
}

pub fn compress_ocr_boxes(boxes: &[OcrBox]) -> Result<Vec<u8>> {
    let json_bytes = serde_json::to_vec(boxes)?;
    let compressed = zstd::encode_all(json_bytes.as_slice(), 3)?;
    Ok(compressed)
}

pub fn decompress_ocr_boxes(blob: &[u8]) -> Result<Vec<OcrBox>> {
    let decoder = zstd::stream::Decoder::new(blob)?;
    let mut limited = decoder.take((MAX_OCR_DECOMPRESS_BYTES + 1) as u64);
    let mut raw = Vec::new();
    limited.read_to_end(&mut raw)?;
    if raw.len() > MAX_OCR_DECOMPRESS_BYTES {
        return Err(anyhow!(
            "Decompressed OCR boxes payload exceeds {} bytes safety limit",
            MAX_OCR_DECOMPRESS_BYTES
        ));
    }
    let boxes: Vec<OcrBox> = serde_json::from_slice(&raw)?;
    Ok(boxes)
}

fn map_session_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionRecord> {
    Ok(SessionRecord {
        id: row.get(0)?,
        source_type: row.get(1)?,
        app_bundle_id: row.get(2)?,
        app_name: row.get(3)?,
        window_title: row.get(4)?,
        url: row.get(5)?,
        context_anchor: row.get(6)?,
        content: row.get(7)?,
        token_estimate: row.get(8)?,
        started_at: row.get(9)?,
        ended_at: row.get(10)?,
    })
}

// Share the same localized names across indexed, fuzzy and timeline reads.
// Match aliases exactly to avoid including similarly named unrelated apps.
// The caller binds an escaped LIKE pattern to ?2 and aliases sessions as s.
fn search_app_predicate(pattern: Option<&str>) -> &'static str {
    match pattern {
        Some("%飞书%" | "%feishu%") => "(?2 IS NOT NULL AND lower(s.app_name) IN ('feishu','飞书'))",
        Some("%微信%" | "%wechat%") => "(?2 IS NOT NULL AND (lower(s.app_name) IN ('wechat','微信') OR lower(s.app_bundle_id)='com.tencent.xinwechat'))",
        _ => r"(?2 IS NULL OR lower(s.app_name) LIKE ?2 ESCAPE '\' OR lower(s.app_bundle_id) LIKE ?2 ESCAPE '\')",
    }
}

fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch == '%' || ch == '_' || ch == '\\' {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn extract_tail_chars(content: &str, max_chars: usize) -> String {
    let chars: Vec<char> = content.chars().collect();
    if chars.len() <= max_chars {
        return content.to_string();
    }
    let tail: String = chars[chars.len() - max_chars..].iter().collect();
    format!("...{}", tail)
}

fn compact_preview(content: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    let mut prev_space = true;
    for ch in content.chars() {
        if ch.is_control() || ch.is_whitespace() {
            if !prev_space && count < max_chars {
                out.push(' ');
                count += 1;
                prev_space = true;
            }
            continue;
        }
        if count >= max_chars {
            out.push_str("...");
            break;
        }
        out.push(ch);
        count += 1;
        prev_space = false;
    }
    out.trim().to_string()
}

fn format_local_hm(ts: i64) -> String {
    if let Some(dt) = Local.timestamp_opt(ts, 0).single() {
        dt.format("%H:%M:%S").to_string()
    } else {
        ts.to_string()
    }
}

fn sqlite_sidecar_bytes(db_path: &Path) -> u64 {
    let mut base = db_path.as_os_str().to_os_string();
    base.push("-wal");
    let wal_bytes = fs::metadata(PathBuf::from(&base))
        .map(|m| m.len())
        .unwrap_or(0);

    let mut shm = db_path.as_os_str().to_os_string();
    shm.push("-shm");
    let shm_bytes = fs::metadata(PathBuf::from(&shm))
        .map(|m| m.len())
        .unwrap_or(0);

    wal_bytes + shm_bytes
}

pub fn dir_size_bytes(dir: &Path) -> u64 {
    if dir.is_symlink() || !dir.exists() {
        return 0;
    }
    let mut total = 0_u64;
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_symlink() {
                continue;
            }
            if p.is_dir() {
                total += dir_size_bytes(&p);
            } else if let Ok(meta) = entry.metadata() {
                total += meta.len();
            }
        }
    }
    total
}
