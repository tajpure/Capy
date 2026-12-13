use super::archive::{read_asset, Snapshot};
use super::*;
use std::collections::{HashMap, HashSet};

/// Roll back newly materialized files if a later record or the DB commit fails.
#[derive(Default)]
struct Created(Vec<PathBuf>);
impl Drop for Created {
    fn drop(&mut self) {
        for path in &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

pub(super) enum Assets<'a> {
    Bundle(PathBuf),
    Archive(&'a Connection),
}

enum MediaKind<'a> {
    Image(Option<&'a media::MediaKeys>),
}

struct Files<'a> {
    source: Assets<'a>,
    dry: bool,
    created: Created,
    restored: HashMap<(PathBuf, String), String>,
}

impl Files<'_> {
    fn materialize(
        &mut self,
        kind: MediaKind<'_>,
        root: &Path,
        ts: i64,
        key: &str,
        count: &mut usize,
    ) -> Result<Option<String>> {
        let identity = (root.to_owned(), key.to_string());
        if let Some(existing) = self.restored.get(&identity) {
            return Ok(Some(existing.clone()));
        }
        let source = match &self.source {
            Assets::Bundle(base) => {
                let Some(path) = safe_join_relative_path(base, key)
                    .filter(|p| p.is_file() && p.starts_with(base.join("images")))
                else {
                    return Ok(None);
                };
                Some(path)
            }
            Assets::Archive(_) => None,
        };
        let day = Local
            .timestamp_opt(ts, 0)
            .single()
            .context("Invalid media timestamp")?
            .format("%Y-%m-%d")
            .to_string();
        let dir = root.join(day);
        let name = sanitize_filename(
            Path::new(key)
                .file_name()
                .and_then(|s| s.to_str())
                .context("Invalid media name")?,
        );
        anyhow::ensure!(!name.is_empty(), "Missing media name");
        let path = if self.dry {
            dir.join(&name)
        } else {
            private_directory(root)?;
            private_directory(&dir)?;
            let data = match (&self.source, source) {
                (Assets::Bundle(_), Some(src)) => media::read_bounded(&src)?,
                (Assets::Archive(conn), _) => read_asset(conn, key)?,
                _ => unreachable!(),
            };
            let path = dir.join(format!(
                "{}_{}_{}_{}",
                std::process::id(),
                Local::now().timestamp_micros(),
                self.created.0.len(),
                name
            ));
            match kind {
                MediaKind::Image(key) => images::write_frame(key, &path, &data)?,
            }
            self.created.0.push(path.clone());
            path
        };
        *count += 1;
        let path = path.to_string_lossy().into_owned();
        self.restored.insert(identity, path.clone());
        Ok(Some(path))
    }
}

impl CapyDb {
    pub fn import_backup(
        &mut self,
        source: &Path,
        chunks_dir: &Path,
        opts: &ImportOptions,
    ) -> Result<ImportReport> {
        let (file, base) = resolve_import_source(source)?;
        let raw =
            fs::read_to_string(&file).with_context(|| format!("Cannot read {}", file.display()))?;
        let sessions = parse_backup_sessions(&raw, &file)?;
        let base = if base.as_os_str().is_empty() {
            PathBuf::from(".")
        } else {
            base
        };
        self.merge_records(
            source,
            chunks_dir,
            opts,
            &sessions,
            None,
            Assets::Bundle(base.canonicalize()?),
        )
    }

    pub(super) fn merge_records(
        &mut self,
        source: &Path,
        chunks: &Path,
        opts: &ImportOptions,
        sessions: &[ExportSession],
        snapshot: Option<&Snapshot>,
        assets: Assets<'_>,
    ) -> Result<ImportReport> {
        let mut files = Files {
            source: assets,
            dry: opts.dry_run,
            created: Created::default(),
            restored: HashMap::new(),
        };
        let mut report = ImportReport {
            source_path: source.display().to_string(),
            dry_run: opts.dry_run,
            total_in_backup: sessions.len(),
            imported_sessions: 0,
            skipped_duplicates: 0,
            imported_frames: 0,
            images_restored: 0,
            images_missing: 0,
            config_restored: false,
        };
        let tx = if opts.dry_run {
            self.conn.transaction()?
        } else {
            self.conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?
        };
        // A verified full backup has unique keys. Preserve references when
        // restoring into an empty history. A merge must not reuse live IDs.
        let preserve_ids = snapshot.is_some()
            && !opts.allow_duplicates
            && sessions.iter().all(|s| (1..i64::MAX).contains(&s.id))
            && !tx.query_row("SELECT EXISTS(SELECT 1 FROM sessions)", [], |row| {
                row.get::<_, bool>(0)
            })?;
        let mut ids = HashMap::new();
        let mut matched = HashSet::new();
        for s in sessions {
            let mut existing = None;
            if !opts.allow_duplicates {
                let mut stmt=tx.prepare_cached("SELECT id FROM sessions WHERE started_at=? AND ended_at=? AND app_bundle_id=? AND content=? AND source_type=? AND window_title IS ? AND url IS ? AND context_anchor IS ? ORDER BY id")?;
                let rows = stmt.query_map(
                    params![
                        s.started_at,
                        s.ended_at,
                        s.app_bundle_id,
                        s.content,
                        s.source_type,
                        s.window_title,
                        s.url,
                        s.context_anchor
                    ],
                    |r| r.get::<_, i64>(0),
                )?;
                for row in rows {
                    let sid = row?;
                    if snapshot.is_none() || !matched.contains(&sid) {
                        existing = Some(sid);
                        break;
                    }
                }
            }
            let sid = if let Some(id) = existing {
                report.skipped_duplicates += 1;
                id
            } else {
                report.imported_sessions += 1;
                if opts.dry_run {
                    -(report.imported_sessions as i64)
                } else {
                    tx.execute("INSERT INTO sessions(id,source_type,app_bundle_id,app_name,window_title,url,context_anchor,content,token_estimate,started_at,ended_at)
                       VALUES(?,?,?,?,?,?,?,?,?,?,?)",params![preserve_ids.then_some(s.id),s.source_type,s.app_bundle_id,s.app_name,s.window_title,s.url,s.context_anchor,s.content,s.token_estimate,s.started_at,s.ended_at])?;
                    let id = tx.last_insert_rowid();
                    if snapshot.is_none() {
                        if let Some(anchor) = s
                            .context_anchor
                            .as_deref()
                            .map(str::trim)
                            .filter(|a| !a.is_empty() && !a.starts_with("app:"))
                        {
                            tx.execute("INSERT INTO topics(title,updated_at) VALUES(?,?) ON CONFLICT(title) DO UPDATE SET updated_at=max(updated_at,excluded.updated_at)",params![anchor,s.ended_at])?;
                            tx.execute("INSERT INTO session_topics SELECT ?,id,'rule' FROM topics WHERE title=?",params![id,anchor])?;
                        }
                    }
                    id
                }
            };
            ids.insert(s.id, sid);
            matched.insert(sid);
        }
        // Match occurrences individually so two frames from the same second are preserved.
        let mut used = HashSet::new();
        let linked = sessions
            .iter()
            .flat_map(|s| s.frames.iter().map(|f| (Some(ids[&s.id]), f)));
        let unlinked = snapshot
            .into_iter()
            .flat_map(|v| v.orphan_frames.iter().map(|f| (None, f)));
        for (sid, f) in linked.chain(unlinked) {
            let blob = f
                .ocr_boxes_zstd_b64
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(decode_base64)
                .transpose()?;
            if let Some(bytes) = &blob {
                decompress_ocr_boxes(bytes)?;
            }
            let mut stmt=tx.prepare_cached("SELECT id,video_chunk_path,ocr_boxes_zstd IS NOT NULL FROM frames WHERE session_id IS ? AND captured_at=? AND frame_offset_ms=? ORDER BY id")?;
            let mut rows = stmt.query(params![sid, f.captured_at, f.frame_offset_ms])?;
            let mut old = None;
            while let Some(row) = rows.next()? {
                let id = row.get::<_, i64>(0)?;
                if used.insert(id) {
                    old = Some((id, row.get::<_, String>(1)?, row.get::<_, bool>(2)?));
                    break;
                }
            }
            let mut image = None;
            let needs_image = match &old {
                Some((_, path, _)) => !cleanup::owned_file(Path::new(path), chunks)?,
                None => true,
            };
            // Legacy absolute source paths are informational only, never imported.
            if !opts.skip_images && needs_image {
                if let Some(rel) = &f.image_rel_path {
                    let kind = MediaKind::Image(self.media_keys.as_ref());
                    image = files.materialize(
                        kind,
                        chunks,
                        f.captured_at,
                        rel,
                        &mut report.images_restored,
                    )?;
                    if image.is_none() {
                        report.images_missing += 1;
                    }
                }
            }
            if let Some((id, _, has_boxes)) = old {
                if image.is_none() && (blob.is_none() || has_boxes) {
                    continue;
                }
                if !opts.dry_run {
                    tx.execute("UPDATE frames SET video_chunk_path=coalesce(?,video_chunk_path),ocr_boxes_zstd=coalesce(ocr_boxes_zstd,?) WHERE id=?",params![image,blob,id])?;
                }
            } else if image.is_some() || blob.is_some() {
                if !opts.dry_run {
                    tx.execute("INSERT INTO frames(session_id,video_chunk_path,frame_offset_ms,ocr_boxes_zstd,captured_at) VALUES(?,?,?,?,?)",
                        params![sid,image.unwrap_or_default(),f.frame_offset_ms,blob,f.captured_at])?;
                    used.insert(tx.last_insert_rowid());
                }
            } else {
                continue;
            }
            report.imported_frames += 1;
        }
        if let Some(snap) = snapshot {
            if !opts.dry_run {
                for t in &snap.topics {
                    tx.execute("INSERT INTO topics(title,summary,status,updated_at) VALUES(?,?,?,?) ON CONFLICT(title) DO UPDATE SET summary=excluded.summary,status=excluded.status,updated_at=excluded.updated_at WHERE excluded.updated_at>topics.updated_at",
                        params![t.title,t.summary,t.status,t.updated])?;
                }
                for (session, title, assign) in &snap.links {
                    tx.execute("INSERT OR IGNORE INTO session_topics SELECT ?,id,? FROM topics WHERE title=?",params![ids[session],assign,title])?;
                }
            }
        }
        if !opts.dry_run {
            search_index::flush(&tx)?;
            tx.commit()?;
            files.created.0.clear();
            enforce_db_file_perms(&self.db_path);
        }
        Ok(report)
    }
}

fn resolve_import_source(source: &Path) -> Result<(PathBuf, PathBuf)> {
    if !source.exists() {
        return Err(anyhow!("Backup path does not exist: {}", source.display()));
    }
    if source.is_dir() {
        let json_cand = source.join("backup.json");
        if json_cand.is_file() {
            return Ok((json_cand, source.to_path_buf()));
        }
        let jsonl_cand = source.join("backup.jsonl");
        if jsonl_cand.is_file() {
            return Ok((jsonl_cand, source.to_path_buf()));
        }
        return Err(anyhow!(
            "No backup.json or backup.jsonl found inside directory {}",
            source.display()
        ));
    }
    let base_dir = source
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    Ok((source.to_path_buf(), base_dir))
}

fn parse_backup_sessions(raw: &str, file_path: &Path) -> Result<Vec<ExportSession>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }

    let is_jsonl = file_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("jsonl"))
        .unwrap_or(false);

    if !is_jsonl {
        if let Ok(manifest) = serde_json::from_str::<BackupManifest>(trimmed) {
            anyhow::ensure!(
                manifest.format_version == 1,
                "Unsupported export format version"
            );
            anyhow::ensure!(
                manifest.sessions.len() == manifest.session_count
                    && manifest
                        .sessions
                        .iter()
                        .map(|s| s.frames.len())
                        .sum::<usize>()
                        == manifest.frame_count,
                "Export record counts do not match manifest"
            );
            return Ok(manifest.sessions);
        }
        if let Ok(list) = serde_json::from_str::<Vec<ExportSession>>(trimmed) {
            return Ok(list);
        }
    }

    // Fallback or explicit JSONL parsing (one ExportSession JSON object per non-empty line)
    let mut sessions = Vec::new();
    for (idx, line) in trimmed.lines().enumerate() {
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        let session: ExportSession = serde_json::from_str(l).with_context(|| {
            format!(
                "Failed to parse backup record at line {} of {}",
                idx + 1,
                file_path.display()
            )
        })?;
        sessions.push(session);
    }
    Ok(sessions)
}

/// Safely resolve a relative path inside `base_dir_canon`, rejecting absolute paths and `..` traversal.
fn safe_join_relative_path(base_dir_canon: &Path, rel: &str) -> Option<PathBuf> {
    let rel_path = Path::new(rel);
    if rel_path.is_absolute() {
        return None;
    }
    for comp in rel_path.components() {
        if matches!(
            comp,
            std::path::Component::ParentDir
                | std::path::Component::RootDir
                | std::path::Component::Prefix(_)
        ) {
            return None;
        }
    }
    let joined = base_dir_canon.join(rel_path);
    let canon = fs::canonicalize(&joined).ok()?;
    if canon.starts_with(base_dir_canon) {
        Some(canon)
    } else {
        None
    }
}
