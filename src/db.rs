use crate::bridge::OcrBox;
use anyhow::{Context, Result};
use chrono::{Local, NaiveDate, TimeZone};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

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
    pub audio_files: Vec<String>,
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResumeBundle {
    pub topic: String,
    pub found: bool,
    pub anchor_window_start: Option<i64>,
    pub anchor_window_end: Option<i64>,
    pub primary_sessions: Vec<SessionRecord>,
    pub companion_sessions: Vec<CompanionExcerpt>,
    pub key_urls: Vec<String>,
    pub involved_apps: Vec<String>,
    pub context_anchors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PurgeReport {
    pub deleted_frame_rows: usize,
    pub deleted_frame_files: usize,
    pub deleted_audio_rows: usize,
    pub deleted_audio_files: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BurnReport {
    pub deleted_sessions: usize,
    pub deleted_frame_rows: usize,
    pub deleted_frame_files: usize,
    pub deleted_audio_rows: usize,
    pub deleted_audio_files: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbStats {
    pub total_sessions: i64,
    pub today_sessions: i64,
    pub today_tokens: i64,
    pub active_frames: i64,
    pub active_audio_chunks: i64,
    pub db_size_bytes: u64,
    pub media_cache_bytes: u64,
}

pub struct CapyDb {
    conn: Connection,
    db_path: PathBuf,
}

impl CapyDb {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("Failed to create parent dir for DB {}", path.display()))?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("Failed to open SQLite database at {}", path.display()))?;

        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )
        .context("Failed to configure SQLite pragmas")?;

        let db = Self {
            conn,
            db_path: path.to_path_buf(),
        };
        db.init_schema()?;
        Ok(db)
    }

    fn init_schema(&self) -> Result<()> {
        self.conn
            .execute_batch(
                "-- 1. Permanent immutable sessions table (Direction A single source of truth)
                CREATE TABLE IF NOT EXISTS sessions (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    source_type TEXT NOT NULL DEFAULT 'screen',
                    app_bundle_id TEXT NOT NULL,
                    app_name TEXT NOT NULL,
                    window_title TEXT,
                    url TEXT,
                    context_anchor TEXT,
                    content TEXT NOT NULL,
                    token_estimate INTEGER NOT NULL,
                    started_at INTEGER NOT NULL,
                    ended_at INTEGER NOT NULL
                );

                -- 2. Full-text search virtual table (trigram tokenizer for CJK + English substrings)
                CREATE VIRTUAL TABLE IF NOT EXISTS sessions_fts USING fts5(
                    content,
                    window_title,
                    url,
                    content='sessions',
                    content_rowid='id',
                    tokenize='trigram'
                );

                -- Keep FTS5 index atomically synced with sessions inserts, updates, and burns
                CREATE TRIGGER IF NOT EXISTS sessions_ai AFTER INSERT ON sessions BEGIN
                    INSERT INTO sessions_fts(rowid, content, window_title, url)
                    VALUES (new.id, new.content, new.window_title, new.url);
                END;

                CREATE TRIGGER IF NOT EXISTS sessions_ad AFTER DELETE ON sessions BEGIN
                    INSERT INTO sessions_fts(sessions_fts, rowid, content, window_title, url)
                    VALUES ('delete', old.id, old.content, old.window_title, old.url);
                END;

                CREATE TRIGGER IF NOT EXISTS sessions_au AFTER UPDATE ON sessions BEGIN
                    INSERT INTO sessions_fts(sessions_fts, rowid, content, window_title, url)
                    VALUES ('delete', old.id, old.content, old.window_title, old.url);
                    INSERT INTO sessions_fts(rowid, content, window_title, url)
                    VALUES (new.id, new.content, new.window_title, new.url);
                END;

                -- 3. Short-term visual frames & zstd-compressed OCR bounding boxes (7-day auto-wipe)
                CREATE TABLE IF NOT EXISTS frames (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    session_id INTEGER REFERENCES sessions(id) ON DELETE SET NULL,
                    video_chunk_path TEXT NOT NULL,
                    frame_offset_ms INTEGER NOT NULL,
                    ocr_boxes_zstd BLOB,
                    captured_at INTEGER NOT NULL
                );

                -- 4. Short-term opt-in audio chunks (7-day auto-wipe)
                CREATE TABLE IF NOT EXISTS audio_chunks (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    session_id INTEGER REFERENCES sessions(id) ON DELETE SET NULL,
                    audio_file_path TEXT NOT NULL,
                    duration_ms INTEGER NOT NULL,
                    recorded_at INTEGER NOT NULL
                );

                -- 5. Derived desktop topics layer (Direction B read-only derived view)
                CREATE TABLE IF NOT EXISTS topics (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    title TEXT NOT NULL UNIQUE,
                    summary TEXT,
                    status TEXT NOT NULL DEFAULT 'active',
                    updated_at INTEGER NOT NULL
                );

                CREATE TABLE IF NOT EXISTS session_topics (
                    session_id INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                    topic_id INTEGER NOT NULL REFERENCES topics(id) ON DELETE CASCADE,
                    assign_source TEXT NOT NULL,
                    PRIMARY KEY (session_id, topic_id)
                );

                CREATE INDEX IF NOT EXISTS idx_sessions_time ON sessions(started_at, ended_at);
                CREATE INDEX IF NOT EXISTS idx_frames_captured ON frames(captured_at);
                CREATE INDEX IF NOT EXISTS idx_audio_recorded ON audio_chunks(recorded_at);
                CREATE INDEX IF NOT EXISTS idx_session_topics_topic ON session_topics(topic_id);",
            )
            .context("Failed to initialize Capy SQLite + FTS5 schema")?;
        Ok(())
    }

    pub fn insert_session_with_frames(
        &mut self,
        session: &NewSession,
        frames: &[NewFrame],
    ) -> Result<i64> {
        let tx = self.conn.transaction()?;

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
        let session_id = tx.last_insert_rowid();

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

        tx.commit()?;
        Ok(session_id)
    }

    pub fn insert_audio_chunk(
        &self,
        session_id: Option<i64>,
        audio_file_path: &str,
        duration_ms: i64,
        recorded_at: i64,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO audio_chunks (session_id, audio_file_path, duration_ms, recorded_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![session_id, audio_file_path, duration_ms, recorded_at],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Search sessions using FTS5 trigram for >= 3 characters, with automatic indexed LIKE
    /// fallback for 1-2 character CJK/short queries (e.g. "报价", "合同").
    pub fn search_sessions(
        &self,
        query: &str,
        since_ts: Option<i64>,
        app_filter: Option<&str>,
        limit: usize,
        snippet_chars: usize,
    ) -> Result<Vec<SearchHit>> {
        let trimmed = query.trim();
        let char_len = trimmed.chars().count();
        let since_val = since_ts.unwrap_or(0);
        let app_pat = app_filter
            .map(|a| a.trim().to_lowercase())
            .filter(|a| !a.is_empty());
        let cap_limit = limit.clamp(1, 200) as i64;

        let mut rows_out: Vec<SessionRecord> = Vec::new();

        if char_len == 0 {
            let mut stmt = self.conn.prepare(
                "SELECT id, source_type, app_bundle_id, app_name, window_title, url,
                        context_anchor, content, token_estimate, started_at, ended_at
                 FROM sessions
                 WHERE ended_at >= ?1
                   AND (?2 IS NULL OR lower(app_name) LIKE ?2 OR lower(app_bundle_id) LIKE ?2)
                 ORDER BY started_at DESC
                 LIMIT ?3",
            )?;
            let app_like = app_pat.map(|p| format!("%{}%", p));
            let mapped = stmt.query_map(params![since_val, app_like, cap_limit], map_session_row)?;
            for r in mapped {
                rows_out.push(r?);
            }
        } else if char_len >= 3 {
            // Safe FTS5 phrase query escaping internal double quotes
            let fts_expr = format!("\"{}\"", trimmed.replace('"', "\"\""));
            let mut stmt = self.conn.prepare(
                "SELECT s.id, s.source_type, s.app_bundle_id, s.app_name, s.window_title, s.url,
                        s.context_anchor, s.content, s.token_estimate, s.started_at, s.ended_at
                 FROM sessions_fts f
                 JOIN sessions s ON s.id = f.rowid
                 WHERE sessions_fts MATCH ?1
                   AND s.ended_at >= ?2
                   AND (?3 IS NULL OR lower(s.app_name) LIKE ?3 OR lower(s.app_bundle_id) LIKE ?3)
                 ORDER BY s.started_at DESC
                 LIMIT ?4",
            )?;
            let app_like = app_pat.clone().map(|p| format!("%{}%", p));
            let mapped =
                stmt.query_map(params![fts_expr, since_val, app_like, cap_limit], map_session_row)?;
            for r in mapped {
                rows_out.push(r?);
            }
        } else {
            // 1-2 character Chinese / short token fallback using time-bounded LIKE scan
            let like_pat = format!("%{}%", escape_like(trimmed));
            let app_like = app_pat.map(|p| format!("%{}%", p));
            let mut stmt = self.conn.prepare(
                "SELECT id, source_type, app_bundle_id, app_name, window_title, url,
                        context_anchor, content, token_estimate, started_at, ended_at
                 FROM sessions
                 WHERE ended_at >= ?1
                   AND (?2 IS NULL OR lower(app_name) LIKE ?2 OR lower(app_bundle_id) LIKE ?2)
                   AND (
                       content LIKE ?3 ESCAPE '\\'
                       OR COALESCE(window_title, '') LIKE ?3 ESCAPE '\\'
                       OR COALESCE(url, '') LIKE ?3 ESCAPE '\\'
                   )
                 ORDER BY started_at DESC
                 LIMIT ?4",
            )?;
            let mapped =
                stmt.query_map(params![since_val, app_like, like_pat, cap_limit], map_session_row)?;
            for r in mapped {
                rows_out.push(r?);
            }
        }

        let hits = rows_out
            .into_iter()
            .map(|s| {
                let snippet = extract_snippet(&s.content, trimmed, snippet_chars);
                SearchHit {
                    session_id: s.id,
                    source_type: s.source_type,
                    app_bundle_id: s.app_bundle_id,
                    app_name: s.app_name,
                    window_title: s.window_title,
                    url: s.url,
                    context_anchor: s.context_anchor,
                    snippet,
                    token_estimate: s.token_estimate,
                    started_at: s.started_at,
                    ended_at: s.ended_at,
                }
            })
            .collect();

        Ok(hits)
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
             ORDER BY captured_at ASC",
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

        let mut audio_stmt = self.conn.prepare(
            "SELECT audio_file_path FROM audio_chunks WHERE session_id = ?1 ORDER BY recorded_at ASC",
        )?;
        let audio_iter = audio_stmt.query_map(params![session_id], |r| r.get::<_, String>(0))?;
        let mut audio_files = Vec::new();
        for a in audio_iter {
            audio_files.push(a?);
        }

        Ok(Some(SessionDetail {
            session,
            frames,
            audio_files,
        }))
    }

    pub fn get_timeline_overview(&self, date_str: &str) -> Result<TimelineOverview> {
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

        let mut stmt = self.conn.prepare(
            "SELECT id, source_type, app_bundle_id, app_name, window_title, url,
                    context_anchor, content, token_estimate, started_at, ended_at
             FROM sessions
             WHERE ended_at >= ?1 AND started_at < ?2
             ORDER BY started_at ASC",
        )?;
        let rows = stmt.query_map(params![day_start, day_end], map_session_row)?;

        let mut raw_sessions = Vec::new();
        for r in rows {
            raw_sessions.push(r?);
        }

        let total_sessions = raw_sessions.len();
        let mut items: Vec<TimelineItem> = Vec::new();
        let mut total_active_secs = 0_i64;
        let mut total_tokens = 0_i64;

        for s in raw_sessions {
            let clamped_start = s.started_at.max(day_start);
            let clamped_end = s.ended_at.min(day_end).max(clamped_start);
            let dur = (clamped_end - clamped_start).max(1);
            total_active_secs += dur;
            total_tokens += s.token_estimate;

            let can_merge = if let Some(last) = items.last() {
                last.app_name == s.app_name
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
                });
            }
        }

        Ok(TimelineOverview {
            date: parsed_date.format("%Y-%m-%d").to_string(),
            total_sessions,
            total_active_secs,
            total_tokens,
            items,
        })
    }

    /// Context Resume: locate the last active tail sessions for `topic` within `lookback_days`,
    /// then laterally stitch cross-app companion sessions (web pages, chat confirmations, audio transcripts)
    /// within `+- window_minutes`.
    pub fn resume_context(
        &self,
        topic: &str,
        lookback_days: u32,
        window_minutes: u32,
        now_ts: i64,
    ) -> Result<ResumeBundle> {
        let trimmed = topic.trim();
        if trimmed.is_empty() {
            return Ok(ResumeBundle {
                topic: String::new(),
                found: false,
                anchor_window_start: None,
                anchor_window_end: None,
                primary_sessions: Vec::new(),
                companion_sessions: Vec::new(),
                key_urls: Vec::new(),
                involved_apps: Vec::new(),
                context_anchors: Vec::new(),
            });
        }

        let since_ts = now_ts - (lookback_days.max(1) as i64) * 86_400;
        let like_pat = format!("%{}%", escape_like(trimmed));

        // Match across context_anchor, derived topic title, window_title, url, and content
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT s.id, s.source_type, s.app_bundle_id, s.app_name, s.window_title, s.url,
                    s.context_anchor, s.content, s.token_estimate, s.started_at, s.ended_at
             FROM sessions s
             LEFT JOIN session_topics st ON st.session_id = s.id
             LEFT JOIN topics t ON t.id = st.topic_id
             WHERE s.ended_at >= ?1
               AND (
                   COALESCE(s.context_anchor, '') LIKE ?2 ESCAPE '\\'
                   OR COALESCE(t.title, '') LIKE ?2 ESCAPE '\\'
                   OR COALESCE(s.window_title, '') LIKE ?2 ESCAPE '\\'
                   OR COALESCE(s.url, '') LIKE ?2 ESCAPE '\\'
                   OR s.content LIKE ?2 ESCAPE '\\'
               )
             ORDER BY s.ended_at DESC
             LIMIT 5",
        )?;

        let matched_iter = stmt.query_map(params![since_ts, like_pat], map_session_row)?;
        let mut candidates = Vec::new();
        for m in matched_iter {
            candidates.push(m?);
        }

        if candidates.is_empty() {
            return Ok(ResumeBundle {
                topic: trimmed.to_string(),
                found: false,
                anchor_window_start: None,
                anchor_window_end: None,
                primary_sessions: Vec::new(),
                companion_sessions: Vec::new(),
                key_urls: Vec::new(),
                involved_apps: Vec::new(),
                context_anchors: Vec::new(),
            });
        }

        // Take the latest session, plus the immediately preceding matching session if within 30 minutes
        let latest = candidates.remove(0);
        let mut primary = vec![latest.clone()];
        if let Some(second) = candidates.into_iter().next() {
            if (latest.started_at - second.ended_at).abs() <= 1800 {
                primary.push(second);
            }
        }
        primary.sort_by_key(|s| s.started_at);

        let anchor_start = primary.first().unwrap().started_at;
        let anchor_end = primary.last().unwrap().ended_at;
        let margin_secs = (window_minutes as i64) * 60;
        let win_start = anchor_start - margin_secs;
        let win_end = anchor_end + margin_secs;

        let primary_ids: BTreeSet<i64> = primary.iter().map(|s| s.id).collect();

        // Fetch lateral companion sessions across all apps within [win_start, win_end]
        let mut comp_stmt = self.conn.prepare(
            "SELECT id, source_type, app_bundle_id, app_name, window_title, url,
                    context_anchor, content, token_estimate, started_at, ended_at
             FROM sessions
             WHERE ended_at >= ?1 AND started_at <= ?2
             ORDER BY started_at ASC
             LIMIT 25",
        )?;
        let comp_rows = comp_stmt.query_map(params![win_start, win_end], map_session_row)?;

        let mut key_urls_set = BTreeSet::new();
        let mut apps_set = BTreeSet::new();
        let mut anchors_set = BTreeSet::new();

        for p in &primary {
            apps_set.insert(p.app_name.clone());
            if let Some(u) = p.url.as_ref().filter(|u| !u.is_empty()) {
                key_urls_set.insert(u.clone());
            }
            if let Some(a) = p.context_anchor.as_ref().filter(|a| !a.is_empty()) {
                anchors_set.insert(a.clone());
            }
        }

        let mut companion_sessions = Vec::new();
        for r in comp_rows {
            let s = r?;
            apps_set.insert(s.app_name.clone());
            if let Some(u) = s.url.as_ref().filter(|u| !u.is_empty()) {
                key_urls_set.insert(u.clone());
            }
            if let Some(a) = s.context_anchor.as_ref().filter(|a| !a.is_empty()) {
                anchors_set.insert(a.clone());
            }
            if primary_ids.contains(&s.id) {
                continue;
            }
            let excerpt = extract_tail_chars(&s.content, 260);
            companion_sessions.push(CompanionExcerpt {
                session_id: s.id,
                source_type: s.source_type,
                app_name: s.app_name,
                window_title: s.window_title,
                url: s.url,
                started_at: s.started_at,
                ended_at: s.ended_at,
                excerpt,
            });
        }

        // Trim primary content tails if huge so MCP stays token-disciplined (~3k max)
        for p in &mut primary {
            if p.content.chars().count() > 2400 {
                p.content = format!("...(前略)...\n{}", extract_tail_chars(&p.content, 2400));
            }
        }

        Ok(ResumeBundle {
            topic: trimmed.to_string(),
            found: true,
            anchor_window_start: Some(win_start),
            anchor_window_end: Some(win_end),
            primary_sessions: primary,
            companion_sessions,
            key_urls: key_urls_set.into_iter().collect(),
            involved_apps: apps_set.into_iter().collect(),
            context_anchors: anchors_set.into_iter().collect(),
        })
    }

    /// 7-day dashcam loop wipe: physically deletes frame snapshots, zstd OCR coordinates,
    /// and raw audio files older than `retention_days`, leaving permanent `sessions` text untouched.
    pub fn purge_expired_media(&mut self, retention_days: u32, now_ts: i64) -> Result<PurgeReport> {
        let cutoff_ts = if retention_days == 0 {
            i64::MAX
        } else {
            now_ts - (retention_days as i64) * 86_400
        };

        let mut frame_paths: Vec<String> = Vec::new();
        {
            let mut stmt = self
                .conn
                .prepare("SELECT DISTINCT video_chunk_path FROM frames WHERE captured_at < ?1")?;
            let rows = stmt.query_map(params![cutoff_ts], |r| r.get::<_, String>(0))?;
            for r in rows {
                frame_paths.push(r?);
            }
        }

        let mut audio_paths: Vec<String> = Vec::new();
        {
            let mut stmt = self
                .conn
                .prepare("SELECT DISTINCT audio_file_path FROM audio_chunks WHERE recorded_at < ?1")?;
            let rows = stmt.query_map(params![cutoff_ts], |r| r.get::<_, String>(0))?;
            for r in rows {
                audio_paths.push(r?);
            }
        }

        let deleted_frame_rows = self
            .conn
            .execute("DELETE FROM frames WHERE captured_at < ?1", params![cutoff_ts])?;
        let deleted_audio_rows = self.conn.execute(
            "DELETE FROM audio_chunks WHERE recorded_at < ?1",
            params![cutoff_ts],
        )?;

        let mut deleted_frame_files = 0;
        for p in frame_paths {
            let path = Path::new(&p);
            if path.exists() && fs::remove_file(path).is_ok() {
                deleted_frame_files += 1;
                if let Some(parent) = path.parent() {
                    let _ = fs::remove_dir(parent); // Removes date dir only if empty
                }
            }
        }

        let mut deleted_audio_files = 0;
        for p in audio_paths {
            let path = Path::new(&p);
            if path.exists() && fs::remove_file(path).is_ok() {
                deleted_audio_files += 1;
                if let Some(parent) = path.parent() {
                    let _ = fs::remove_dir(parent);
                }
            }
        }

        if deleted_frame_rows > 0 || deleted_audio_rows > 0 {
            let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);");
        }

        Ok(PurgeReport {
            deleted_frame_rows,
            deleted_frame_files,
            deleted_audio_rows,
            deleted_audio_files,
        })
    }

    /// `capy burn`: Immediately wipe both permanent text sessions and short-term visual/audio files
    /// recorded at or after `since_ts`.
    pub fn burn_since(&mut self, since_ts: i64) -> Result<BurnReport> {
        let mut frame_paths: Vec<String> = Vec::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT DISTINCT video_chunk_path FROM frames
                 WHERE captured_at >= ?1
                    OR session_id IN (SELECT id FROM sessions WHERE ended_at >= ?1)",
            )?;
            let rows = stmt.query_map(params![since_ts], |r| r.get::<_, String>(0))?;
            for r in rows {
                frame_paths.push(r?);
            }
        }

        let mut audio_paths: Vec<String> = Vec::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT DISTINCT audio_file_path FROM audio_chunks
                 WHERE recorded_at >= ?1
                    OR session_id IN (SELECT id FROM sessions WHERE ended_at >= ?1)",
            )?;
            let rows = stmt.query_map(params![since_ts], |r| r.get::<_, String>(0))?;
            for r in rows {
                audio_paths.push(r?);
            }
        }

        let tx = self.conn.transaction()?;
        let deleted_frame_rows = tx.execute(
            "DELETE FROM frames
             WHERE captured_at >= ?1
                OR session_id IN (SELECT id FROM sessions WHERE ended_at >= ?1)",
            params![since_ts],
        )?;
        let deleted_audio_rows = tx.execute(
            "DELETE FROM audio_chunks
             WHERE recorded_at >= ?1
                OR session_id IN (SELECT id FROM sessions WHERE ended_at >= ?1)",
            params![since_ts],
        )?;
        let deleted_sessions = tx.execute(
            "DELETE FROM sessions WHERE ended_at >= ?1",
            params![since_ts],
        )?;
        tx.commit()?;

        // Flush WAL so burned content does not linger in -wal file on disk
        let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");

        let mut deleted_frame_files = 0;
        for p in frame_paths {
            let path = Path::new(&p);
            if path.exists() && fs::remove_file(path).is_ok() {
                deleted_frame_files += 1;
                if let Some(parent) = path.parent() {
                    let _ = fs::remove_dir(parent);
                }
            }
        }

        let mut deleted_audio_files = 0;
        for p in audio_paths {
            let path = Path::new(&p);
            if path.exists() && fs::remove_file(path).is_ok() {
                deleted_audio_files += 1;
                if let Some(parent) = path.parent() {
                    let _ = fs::remove_dir(parent);
                }
            }
        }

        Ok(BurnReport {
            deleted_sessions,
            deleted_frame_rows,
            deleted_frame_files,
            deleted_audio_rows,
            deleted_audio_files,
        })
    }

    pub fn checkpoint_wal_passive(&self) {
        let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);");
    }

    pub fn get_stats(&self, today_start_ts: i64, chunks_dir: &Path, audio_dir: &Path) -> Result<DbStats> {
        let total_sessions: i64 =
            self.conn
                .query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))?;
        let (today_sessions, today_tokens): (i64, i64) = self.conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(token_estimate), 0)
             FROM sessions
             WHERE started_at >= ?1",
            params![today_start_ts],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let active_frames: i64 =
            self.conn
                .query_row("SELECT COUNT(*) FROM frames", [], |r| r.get(0))?;
        let active_audio_chunks: i64 =
            self.conn
                .query_row("SELECT COUNT(*) FROM audio_chunks", [], |r| r.get(0))?;

        let db_size_bytes = fs::metadata(&self.db_path).map(|m| m.len()).unwrap_or(0);
        let media_cache_bytes = dir_size_bytes(chunks_dir) + dir_size_bytes(audio_dir);

        Ok(DbStats {
            total_sessions,
            today_sessions,
            today_tokens,
            active_frames,
            active_audio_chunks,
            db_size_bytes,
            media_cache_bytes,
        })
    }
}

pub fn compress_ocr_boxes(boxes: &[OcrBox]) -> Result<Vec<u8>> {
    let json_bytes = serde_json::to_vec(boxes)?;
    let compressed = zstd::encode_all(json_bytes.as_slice(), 3)?;
    Ok(compressed)
}

pub fn decompress_ocr_boxes(blob: &[u8]) -> Result<Vec<OcrBox>> {
    let raw = zstd::decode_all(blob)?;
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

pub fn extract_snippet(content: &str, query: &str, max_chars: usize) -> String {
    let flat = content.replace('\n', " ");
    let chars: Vec<char> = flat.chars().collect();
    if chars.len() <= max_chars {
        return flat;
    }

    if !query.is_empty() {
        let lower_flat = flat.to_lowercase();
        let lower_q = query.to_lowercase();
        if let Some(byte_pos) = lower_flat.find(&lower_q) {
            let match_char_idx = lower_flat[..byte_pos].chars().count();
            let q_char_len = lower_q.chars().count();
            let half = max_chars.saturating_sub(q_char_len) / 2;
            let start = match_char_idx.saturating_sub(half);
            let end = (start + max_chars).min(chars.len());
            let start_adj = end.saturating_sub(max_chars);

            let mut snippet: String = chars[start_adj..end].iter().collect();
            if start_adj > 0 {
                snippet = format!("...{}", snippet);
            }
            if end < chars.len() {
                snippet.push_str("...");
            }
            return snippet;
        }
    }

    let head: String = chars[..max_chars].iter().collect();
    format!("{}...", head)
}

fn extract_tail_chars(content: &str, max_chars: usize) -> String {
    let chars: Vec<char> = content.chars().collect();
    if chars.len() <= max_chars {
        return content.to_string();
    }
    let tail: String = chars[chars.len() - max_chars..].iter().collect();
    format!("...{}", tail)
}

fn format_local_hm(ts: i64) -> String {
    if let Some(dt) = Local.timestamp_opt(ts, 0).single() {
        dt.format("%H:%M:%S").to_string()
    } else {
        ts.to_string()
    }
}

fn dir_size_bytes(dir: &Path) -> u64 {
    if !dir.exists() {
        return 0;
    }
    let mut total = 0_u64;
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                total += dir_size_bytes(&p);
            } else if let Ok(meta) = entry.metadata() {
                total += meta.len();
            }
        }
    }
    total
}
