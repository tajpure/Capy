use super::*;
impl From<SessionRecord> for ShuttleSessionExport {
    fn from(row: SessionRecord) -> Self {
        Self {
            id: row.id,
            search_terms: Vec::new(),
            source_type: row.source_type,
            app_bundle_id: row.app_bundle_id,
            app_name: row.app_name,
            window_title: row.window_title.unwrap_or_default(),
            url: row.url.filter(|s| !s.is_empty()),
            context_anchor: row.context_anchor.filter(|s| !s.is_empty()),
            content: row.content,
            token_estimate: row.token_estimate,
            started_at: row.started_at,
            ended_at: row.ended_at,
            frames: Vec::new(),
        }
    }
}
impl CapyDb {
    /// Return up to `limit` distinct local dates (`YYYY-MM-DD`) that have recorded sessions, newest first.
    pub fn list_available_dates(&self, limit: usize) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT date(started_at, 'unixepoch', 'localtime') AS d
             FROM sessions
             ORDER BY d DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit.max(1) as i64], |r| r.get::<_, String>(0))?;
        let mut dates = Vec::new();
        for r in rows {
            dates.push(r?);
        }
        Ok(dates)
    }

    /// Export sessions and their frames for a local date (`YYYY-MM-DD`) for `CapyShuttle.app`.
    pub fn list_shuttle_sessions(
        &self,
        date_str: &str,
        query: Option<&str>,
    ) -> Result<Vec<ShuttleSessionExport>> {
        // Keep the timeline chronological and day-scoped. Send the same ordered
        // terms to Shuttle for OCR verification, including the literal first.
        let mut terms = Vec::new();
        if let Some(q) = query.map(str::trim).filter(|q| !q.is_empty()) {
            terms.push(q.to_owned());
            // Preserve literal searches for e.g. "frame 52" and file names.
            terms.extend(
                decompose_query_terms(q)
                    .into_iter()
                    .filter(|term| term != q && !term.is_ascii() && term.chars().count() == 2),
            );
        }
        let patterns = if terms.is_empty() {
            None
        } else {
            let patterns: Vec<_> = terms
                .iter()
                .map(|t| format!("%{}%", escape_like(t)))
                .collect();
            Some(serde_json::to_string(&patterns)?)
        };
        let mut stmt = self.conn.prepare(
            r"SELECT id, source_type, app_bundle_id, app_name, window_title, url,
                    context_anchor, content, token_estimate, started_at, ended_at
             FROM sessions
             WHERE date(started_at,'unixepoch','localtime')=?1
               AND (?2 IS NULL OR EXISTS (
                   SELECT 1 FROM json_each(?2) p
                   WHERE content LIKE p.value ESCAPE '\' OR window_title LIKE p.value ESCAPE '\'
                      OR url LIKE p.value ESCAPE '\' OR app_name LIKE p.value ESCAPE '\'
                      OR context_anchor LIKE p.value ESCAPE '\'))
             ORDER BY started_at,id",
        )?;
        let mut sessions = stmt
            .query_map(params![date_str, patterns], map_session_row)?
            .map(|row| row.map(ShuttleSessionExport::from))
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let ids: Vec<_> = sessions.iter().map(|s| s.id).collect();
        let mut frames = self.export_frames(&ids, |id, session_id, f| ShuttleFrameExport {
            id,
            session_id,
            image_path: f.original_image_path,
            captured_at: f.captured_at,
            ocr_boxes_zstd_b64: f.ocr_boxes_zstd_b64,
        })?;
        for session in &mut sessions {
            session.search_terms.clone_from(&terms);
            session.frames = frames.remove(&session.id).unwrap_or_default();
        }
        Ok(sessions)
    }
}
