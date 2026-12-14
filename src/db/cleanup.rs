use super::*;
use anyhow::ensure;
use std::collections::BTreeMap;

pub(super) fn owned_file(path: &Path, root: &Path) -> Result<bool> {
    ensure!(
        !root.is_symlink(),
        "Refusing symlink media root {}",
        root.display()
    );
    if path.as_os_str().is_empty()
        || !path.try_exists()?
        || path.is_symlink()
        || !root.try_exists()?
    {
        return Ok(false);
    }
    Ok(path.is_file() && path.canonicalize()?.starts_with(root.canonicalize()?))
}

// Full resets also remove files left behind by a crash, but never follow links.
fn collect_files(dir: &Path, files: &mut BTreeMap<PathBuf, u64>) -> Result<()> {
    ensure!(
        !dir.is_symlink(),
        "Refusing symlink media root {}",
        dir.display()
    );
    if !dir.try_exists()? {
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            collect_files(&entry.path(), files)?;
        } else {
            files.insert(entry.path(), entry.metadata()?.len());
        }
    }
    Ok(())
}

struct Media {
    table: &'static str,
    column: &'static str,
    time: &'static str,
}
const FRAMES: Media = Media {
    table: "frames",
    column: "video_chunk_path",
    time: "captured_at",
};

impl Media {
    fn plan(
        &self,
        tx: &Connection,
        root: &Path,
        all: bool,
    ) -> Result<(usize, BTreeMap<PathBuf, u64>)> {
        let Self { table, column, .. } = self;
        let rows = tx.query_row(&format!("SELECT count(*) FROM drop_{table}"), [], |r| {
            r.get(0)
        })?;
        let mut files = BTreeMap::new();
        if all {
            collect_files(root, &mut files)?;
        } else if rows > 0 {
            // Exclude paths still used by a retained row, including during preview.
            let mut stmt = tx.prepare(&format!(
                "SELECT {column} FROM {table} WHERE id IN drop_{table}
                EXCEPT SELECT {column} FROM {table} WHERE id NOT IN drop_{table}"
            ))?;
            for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
                let path = PathBuf::from(row?);
                if owned_file(&path, root)? {
                    files.insert(path.clone(), fs::metadata(path)?.len());
                }
            }
        }
        Ok((rows, files))
    }
}

fn cutoff(days: u32, now: i64) -> i64 {
    if days == 0 {
        i64::MAX
    } else {
        now.saturating_sub(i64::from(days) * 86400)
    }
}

impl CapyDb {
    pub fn purge_expired_media(&mut self, days: u32, now: i64) -> Result<PurgeReport> {
        self.apply_retention(days, 0, 0, now)
    }

    // A storage cap may evict media only. Text expiry requires a separate opt-in.
    pub fn apply_retention(
        &mut self,
        image_days: u32,
        text_days: u32,
        limit: u64,
        now: i64,
    ) -> Result<PurgeReport> {
        let filter = CleanFilter {
            older_than_ts: (text_days > 0).then(|| cutoff(text_days, now)),
            media_only: text_days == 0,
            ..Default::default()
        };
        let report = self.cleanup(
            &filter,
            &self.db_path.with_file_name("chunks"),
            false,
            Some((cutoff(image_days, now), limit)),
        )?;
        Ok(PurgeReport {
            deleted_frame_rows: report.deleted_frame_rows,
            deleted_frame_files: report.deleted_frame_files,
        })
    }

    pub fn burn_since(&mut self, since_ts: i64) -> Result<BurnReport> {
        let report = self.clean(
            &CleanFilter {
                since_ts: Some(since_ts),
                ..Default::default()
            },
            &self.db_path.with_file_name("chunks"),
            false,
        )?;
        Ok(BurnReport {
            deleted_sessions: report.deleted_sessions,
            deleted_frame_rows: report.deleted_frame_rows,
            deleted_frame_files: report.deleted_frame_files,
        })
    }

    pub fn clean(&mut self, f: &CleanFilter, chunks: &Path, dry_run: bool) -> Result<CleanReport> {
        for value in [&f.app_filter, &f.query].into_iter().flatten() {
            ensure!(!value.trim().is_empty(), "Empty cleanup filter");
        }
        ensure!(
            !f.all || (!f.media_only && !f.has_selective_criteria()),
            "--all cannot be combined with other cleanup filters"
        );
        ensure!(
            f.all || f.media_only || f.has_selective_criteria(),
            "No cleanup criteria specified"
        );
        self.cleanup(f, chunks, dry_run, None)
    }

    fn cleanup(
        &mut self,
        f: &CleanFilter,
        chunks: &Path,
        dry_run: bool,
        expiry: Option<(i64, u64)>,
    ) -> Result<CleanReport> {
        ensure!(
            chunks == self.db_path.with_file_name("chunks"),
            "Unexpected media directory"
        );
        let all_media = expiry.is_none() && (f.all || !f.has_selective_criteria());
        let tx = if dry_run {
            self.conn.transaction()?
        } else {
            self.conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?
        };
        tx.execute_batch(
            "CREATE TEMP TABLE drop_sessions(id INTEGER PRIMARY KEY);
            CREATE TEMP TABLE drop_frames(id INTEGER PRIMARY KEY);
            CREATE TEMP TABLE drop_topics(id INTEGER PRIMARY KEY);
            CREATE TEMP TABLE requested(id INTEGER PRIMARY KEY);",
        )?;
        if expiry.is_none() || !f.media_only {
            for id in &f.session_ids {
                tx.execute("INSERT OR IGNORE INTO requested VALUES (?)", [id])?;
            }
            let like = |v: &Option<String>| {
                v.as_ref()
                    .map(|s| format!("%{}%", escape_like(&s.trim().to_lowercase())))
            };
            tx.execute(r"INSERT INTO drop_sessions SELECT id FROM sessions
              WHERE (?1 IS NULL OR ended_at < ?1) AND (?2 IS NULL OR ended_at >= ?2)
              AND (?3 IS NULL OR started_at < ?3)
              AND (?4 IS NULL OR lower(app_name) LIKE ?4 ESCAPE '\' OR lower(app_bundle_id) LIKE ?4 ESCAPE '\')
              AND (?5 IS NULL OR lower(content) LIKE ?5 ESCAPE '\' OR lower(window_title) LIKE ?5 ESCAPE '\'
              OR lower(url) LIKE ?5 ESCAPE '\' OR lower(context_anchor) LIKE ?5 ESCAPE '\')
              AND (?6 OR id IN requested)",
                params![
                    f.older_than_ts.filter(|_| !f.media_only),
                    f.since_ts.filter(|_| !f.media_only),
                    f.until_ts.filter(|_| !f.media_only),
                    like(&f.app_filter),
                    like(&f.query),
                    f.session_ids.is_empty(),
                ],
            )?;
        }
        {
            let Media { table, time, .. } = &FRAMES;
            if let Some((images, _)) = expiry {
                tx.execute(&format!("INSERT INTO drop_{table} SELECT id FROM {table} WHERE {time} < ?1 OR session_id IN drop_sessions"), [images])?;
            } else {
                // A media-only time range applies to each file, even when its
                // session crosses the boundary. Deleting a session, however,
                // always removes its attachments. Unlinked files have no app.
                tx.execute(
                    &format!(
                        "INSERT INTO drop_{table} SELECT id FROM {table}
                         WHERE (?1 AND session_id IN drop_sessions)
                            OR (((?2 AND session_id IN drop_sessions) OR (?3 AND session_id IS NULL))
                                AND (?4 IS NULL OR {time} < ?4)
                                AND (?5 IS NULL OR {time} >= ?5)
                                AND (?6 IS NULL OR {time} < ?6))"
                    ),
                    params![
                        !f.media_only,
                        f.media_only,
                        !f.has_session_only_criteria(),
                        f.older_than_ts,
                        f.since_ts,
                        f.until_ts,
                    ],
                )?;
            }
        }
        if let Some((_, limit)) = expiry.filter(|v| v.1 > 0) {
            trim_cache(&tx, chunks, limit)?;
        }
        let (deleted_frame_rows, images) = FRAMES.plan(&tx, chunks, all_media)?;
        let deleted_sessions: usize = if f.media_only {
            0
        } else {
            tx.query_row("SELECT count(*) FROM drop_sessions", [], |r| r.get(0))?
        };
        let deleted_orphan_topics = if f.all {
            tx.execute("INSERT INTO drop_topics SELECT id FROM topics", [])?
        } else if deleted_sessions > 0 {
            tx.execute("INSERT INTO drop_topics SELECT topic_id FROM session_topics WHERE session_id IN drop_sessions
                EXCEPT SELECT topic_id FROM session_topics WHERE session_id NOT IN drop_sessions",[])?
        } else {
            0
        };
        let report = CleanReport {
            dry_run,
            media_only: f.media_only,
            all: f.all,
            deleted_sessions,
            deleted_frame_rows,
            deleted_frame_files: images.len(),
            deleted_orphan_topics,
            freed_media_bytes: images.values().sum(),
        };
        if dry_run
            || (deleted_sessions + deleted_frame_rows + deleted_orphan_topics + images.len() == 0
                && !f.all)
        {
            return Ok(report);
        }
        tx.execute_batch("DELETE FROM frames WHERE id IN drop_frames;")?;
        if !f.media_only {
            tx.execute_batch("DELETE FROM sessions WHERE id IN drop_sessions; DELETE FROM topics WHERE id IN drop_topics;")?;
            if deleted_sessions > 0 || f.all {
                search_index::rebuild(&tx)?;
                tx.execute_batch(
                    "INSERT INTO sessions_fts(sessions_fts) VALUES ('rebuild');
                    INSERT INTO anchors_fts(anchors_fts) VALUES ('rebuild');",
                )?;
            }
        }
        tx.execute_batch("DROP TABLE drop_frames; DROP TABLE drop_topics; DROP TABLE drop_sessions; DROP TABLE requested;")?;
        tx.commit()?;
        let mut errors = Vec::new();
        for path in images.keys() {
            if let Err(e) = fs::remove_file(path) {
                errors.push(format!("{}: {e}", path.display()));
            } else if let Some(parent) = path.parent().filter(|p| *p != chunks) {
                let _ = fs::remove_dir(parent);
            }
        }
        if expiry.is_none() || deleted_sessions > 0 {
            if let Err(e) = self.conn.execute_batch("VACUUM;") {
                errors.push(format!("VACUUM: {e}"));
            }
            match self
                .conn
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                    r.get::<_, i64>(0)
                }) {
                Ok(0) => (),
                Ok(_) => errors.push("WAL checkpoint busy".into()),
                Err(e) => errors.push(e.to_string()),
            }
            enforce_db_file_perms(&self.db_path);
        }
        ensure!(
            errors.is_empty(),
            "Database changes committed, cleanup incomplete: {}",
            errors.join(", ")
        );
        Ok(report)
    }
}

fn trim_cache(tx: &Connection, chunks: &Path, limit: u64) -> Result<()> {
    let mut files = Vec::new();
    let mut total = 0u64;
    let Media {
        table,
        column,
        time,
    } = FRAMES;
    let mut stmt = tx.prepare(&format!(
        "SELECT {column},max({time}) FROM {table} WHERE id NOT IN drop_{table} GROUP BY {column}"
    ))?;
    for row in stmt.query_map([], |r| {
        Ok((PathBuf::from(r.get::<_, String>(0)?), r.get::<_, i64>(1)?))
    })? {
        let (path, ts) = row?;
        if owned_file(&path, chunks)? {
            let size = fs::metadata(&path)?.len();
            total += size;
            files.push((ts, path, size));
        }
    }
    files.sort_by_key(|f| f.0);
    for (_, path, size) in files {
        if total <= limit {
            break;
        }
        tx.execute(
            &format!("INSERT OR IGNORE INTO drop_{table} SELECT id FROM {table} WHERE {column}=?"),
            [path.to_string_lossy()],
        )?;
        total -= size;
    }
    Ok(())
}

impl CapyDb {
    /// Purge all saved sessions (and their frames/media) matching privacy deny patterns.
    /// `kind` is one of `"app"`, `"title"`, or `"url"`.
    pub fn purge_matching_deny(
        &mut self,
        kind: &str,
        patterns: &[String],
        chunks_dir: &Path,
    ) -> Result<CleanReport> {
        let active: Vec<String> = patterns
            .iter()
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect();
        if active.is_empty() {
            return Ok(CleanReport {
                dry_run: false,
                media_only: false,
                all: false,
                deleted_sessions: 0,
                deleted_frame_rows: 0,
                deleted_frame_files: 0,
                deleted_orphan_topics: 0,
                freed_media_bytes: 0,
            });
        }

        let mut stmt = self
            .conn
            .prepare("SELECT id, app_name, app_bundle_id, window_title, url FROM sessions")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
            ))
        })?;

        let mut matched_ids = Vec::new();
        for row in rows {
            let (id, app_name, app_bundle_id, window_title, url) = row?;
            let hit = match kind {
                "app" => active.iter().any(|pat| {
                    crate::privacy::wildcard_match_ci(pat, &app_name)
                        || crate::privacy::wildcard_match_ci(pat, &app_bundle_id)
                }),
                "title" => window_title.as_deref().is_some_and(|title| {
                    active
                        .iter()
                        .any(|pat| crate::privacy::wildcard_match_ci(pat, title))
                }),
                "url" => url.as_deref().is_some_and(|u| {
                    let lower_u = u.to_ascii_lowercase();
                    active
                        .iter()
                        .any(|kw| lower_u.contains(&kw.to_ascii_lowercase()))
                }),
                _ => false,
            };
            if hit {
                matched_ids.push(id);
            }
        }
        drop(stmt);

        if matched_ids.is_empty() {
            return Ok(CleanReport {
                dry_run: false,
                media_only: false,
                all: false,
                deleted_sessions: 0,
                deleted_frame_rows: 0,
                deleted_frame_files: 0,
                deleted_orphan_topics: 0,
                freed_media_bytes: 0,
            });
        }

        self.clean(
            &CleanFilter {
                session_ids: matched_ids,
                ..Default::default()
            },
            chunks_dir,
            false,
        )
    }

    /// Cold-tier compaction for sessions older than `cold_after_days`:
    /// - Removes `< 5s` low-value switch fragments (`source_type='screen'`, `< 120` chars)
    /// - Compacts long cold bodies (`> 600` chars) into lightweight head+tail summaries
    /// - Clears heavy `ocr_boxes_zstd` blobs on cold frames while preserving full-year searchable metadata
    pub fn compact_cold_tier(
        &mut self,
        cold_after_days: u32,
        now_ts: i64,
    ) -> Result<ColdTierReport> {
        if cold_after_days == 0 {
            return Ok(ColdTierReport::default());
        }
        let cutoff_ts = now_ts.saturating_sub(i64::from(cold_after_days) * 86_400);
        let tx = self.conn.transaction()?;

        // 1. Drop tiny cold switch fragments (never drop pinned sessions)
        let dropped_fragments = tx.execute(
            "DELETE FROM sessions
             WHERE source_type = 'screen'
               AND ended_at < ?1
               AND (ended_at - started_at) < 5
               AND length(content) < 120",
            params![cutoff_ts],
        )?;

        // 2. Compact long cold session content into lightweight summary (~500 chars)
        let long_rows: Vec<(i64, String)> = {
            let mut stmt = tx.prepare(
                "SELECT id, content FROM sessions
                 WHERE source_type = 'screen'
                   AND ended_at < ?1
                   AND length(content) > 600",
            )?;
            let mapped = stmt.query_map(params![cutoff_ts], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let mut out = Vec::new();
            for r in mapped {
                out.push(r?);
            }
            out
        };

        let mut compacted_sessions = 0usize;
        for (id, content) in long_rows {
            if content.contains("\n...[cold-archived]...\n") {
                continue;
            }
            let summary = compact_cold_summary(&content, 240, 220);
            let tokens = crate::pipeline::estimate_tokens(&summary);
            tx.execute(
                "UPDATE sessions SET content = ?1, token_estimate = ?2 WHERE id = ?3",
                params![summary, tokens, id],
            )?;
            compacted_sessions += 1;
        }

        // 3. Clear heavy compressed OCR box blobs on cold frames
        let cleared_ocr_blobs = tx.execute(
            "UPDATE frames SET ocr_boxes_zstd = NULL
             WHERE captured_at < ?1 AND ocr_boxes_zstd IS NOT NULL",
            params![cutoff_ts],
        )?;

        if dropped_fragments > 0 || compacted_sessions > 0 {
            search_index::flush(&tx)?;
        }
        tx.commit()?;

        Ok(ColdTierReport {
            dropped_fragments,
            compacted_sessions,
            cleared_ocr_blobs,
        })
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ColdTierReport {
    pub dropped_fragments: usize,
    pub compacted_sessions: usize,
    pub cleared_ocr_blobs: usize,
}

fn compact_cold_summary(content: &str, head_chars: usize, tail_chars: usize) -> String {
    let chars: Vec<char> = content.chars().collect();
    if chars.len() <= head_chars + tail_chars + 30 {
        return content.to_string();
    }
    let head: String = chars[..head_chars].iter().collect();
    let tail: String = chars[chars.len() - tail_chars..].iter().collect();
    format!(
        "{}\n...[cold-archived]...\n{}",
        head.trim_end(),
        tail.trim_start()
    )
}
