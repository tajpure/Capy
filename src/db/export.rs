use super::*;
impl From<SessionRecord> for ExportSession {
    fn from(row: SessionRecord) -> Self {
        Self {
            id: row.id,
            source_type: row.source_type,
            app_bundle_id: row.app_bundle_id,
            app_name: row.app_name,
            window_title: row.window_title,
            url: row.url,
            context_anchor: row.context_anchor,
            content: row.content,
            token_estimate: row.token_estimate,
            started_at: row.started_at,
            ended_at: row.ended_at,
            frames: Vec::new(),
        }
    }
}
impl CapyDb {
    // Both public export formats hydrate the same bounded, ordered batches.
    pub(super) fn export_frames<T>(
        &self,
        ids: &[i64],
        map: impl Fn(i64, i64, ExportFrame) -> T,
    ) -> Result<std::collections::HashMap<i64, Vec<T>>> {
        let mut grouped = std::collections::HashMap::new();
        for chunk in ids.chunks(400) {
            let slots = std::iter::repeat_n("?", chunk.len())
                .collect::<Vec<_>>()
                .join(",");
            let mut query=self.conn.prepare(&format!(
                "SELECT id, session_id, video_chunk_path, frame_offset_ms, ocr_boxes_zstd, captured_at
                 FROM frames WHERE session_id IN ({slots}) ORDER BY captured_at,id"))?;
            let mut rows = query.query(rusqlite::params_from_iter(chunk))?;
            while let Some(row) = rows.next()? {
                let sid = row.get(1)?;
                let frame = ExportFrame {
                    original_image_path: row.get(2)?,
                    frame_offset_ms: row.get(3)?,
                    ocr_boxes_zstd_b64: row
                        .get::<_, Option<Vec<u8>>>(4)?
                        .filter(|b| !b.is_empty())
                        .map(|b| encode_base64(&b)),
                    captured_at: row.get(5)?,
                    image_rel_path: None,
                };
                grouped
                    .entry(sid)
                    .or_insert_with(Vec::new)
                    .push(map(row.get(0)?, sid, frame));
            }
        }
        Ok(grouped)
    }
    /// Query sessions matching `ExportFilter`, optionally hydrating associated `frames`.
    pub fn query_export_sessions(
        &self,
        filter: &ExportFilter,
        include_frames: bool,
    ) -> Result<Vec<ExportSession>> {
        let app_like = filter
            .app_filter
            .as_deref()
            .map(|a| a.trim().to_lowercase())
            .filter(|a| !a.is_empty())
            .map(|p| format!("%{}%", escape_like(&p)));
        let query_like = filter
            .query
            .as_deref()
            .map(|q| q.trim().to_lowercase())
            .filter(|q| !q.is_empty())
            .map(|p| format!("%{}%", escape_like(&p)));

        let mut stmt = self.conn.prepare(
            "SELECT id, source_type, app_bundle_id, app_name, window_title, url,
                    context_anchor, content, token_estimate, started_at, ended_at
             FROM sessions
             WHERE (?1 IS NULL OR ended_at >= ?1)
               AND (?2 IS NULL OR started_at < ?2)
               AND (?3 IS NULL OR lower(app_name) LIKE ?3 ESCAPE '\\' OR lower(app_bundle_id) LIKE ?3 ESCAPE '\\')
               AND (?4 IS NULL
                    OR lower(content) LIKE ?4 ESCAPE '\\'
                    OR lower(COALESCE(window_title, '')) LIKE ?4 ESCAPE '\\'
                    OR lower(COALESCE(url, '')) LIKE ?4 ESCAPE '\\'
                    OR lower(COALESCE(context_anchor, '')) LIKE ?4 ESCAPE '\\')
             ORDER BY started_at ASC, id ASC",
        )?;

        let mut sessions = stmt
            .query_map(
                params![filter.since_ts, filter.until_ts, app_like, query_like],
                map_session_row,
            )?
            .map(|row| row.map(ExportSession::from))
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if include_frames {
            let ids: Vec<_> = sessions.iter().map(|s| s.id).collect();
            let mut frames = self.export_frames(&ids, |_, _, frame| frame)?;
            for session in &mut sessions {
                session.frames = frames.remove(&session.id).unwrap_or_default();
            }
        }
        Ok(sessions)
    }

    /// Export structured text backup (JSON / JSONL / Markdown), optionally bundling associated
    /// `.heic` / image frames into `<output_dir>/images/YYYY-MM-DD/...`.
    /// When `output_path` is `None` and `with_images == false`, returns the rendered text payload
    /// in the second tuple element for stdout printing.
    pub fn export_backup(
        &self,
        filter: &ExportFilter,
        format: ExportFormat,
        output_path: Option<&Path>,
        with_images: bool,
    ) -> Result<(ExportReport, Option<String>)> {
        if with_images && output_path.is_none() {
            return Err(anyhow!(
                "Exporting with images requires a target directory path (--output <DIR>)"
            ));
        }

        let mut sessions = self.query_export_sessions(filter, with_images)?;
        let mut images_copied = 0usize;
        let mut images_missing = 0usize;

        let target_file: Option<PathBuf> = if with_images {
            let out_dir = output_path.unwrap();
            if out_dir.exists() && !out_dir.is_dir() {
                return Err(anyhow!(
                    "When --with-images is set, --output ({}) must be a directory",
                    out_dir.display()
                ));
            }
            private_directory(out_dir).with_context(|| {
                format!("Failed to create backup directory {}", out_dir.display())
            })?;

            let chunks = self.db_path.with_file_name("chunks");
            if chunks.try_exists()? {
                anyhow::ensure!(
                    !out_dir.canonicalize()?.starts_with(chunks.canonicalize()?),
                    "Do not export plaintext images into the encrypted screenshot cache"
                );
            }
            let images_root = out_dir.join("images");
            private_directory(&images_root).with_context(|| {
                format!(
                    "Failed to create images directory {}",
                    images_root.display()
                )
            })?;

            let mut copied_map: std::collections::HashMap<PathBuf, String> =
                std::collections::HashMap::new();

            for session in &mut sessions {
                for frame in &mut session.frames {
                    if frame.original_image_path.trim().is_empty() {
                        continue;
                    }
                    let src = Path::new(&frame.original_image_path);
                    if !cleanup::owned_file(src, &self.db_path.with_file_name("chunks"))? {
                        images_missing += 1;
                        continue;
                    }
                    let src_key = fs::canonicalize(src).unwrap_or_else(|_| src.to_path_buf());
                    if let Some(existing_rel) = copied_map.get(&src_key) {
                        frame.image_rel_path = Some(existing_rel.clone());
                        continue;
                    }

                    let date_dir_name = Local
                        .timestamp_opt(frame.captured_at, 0)
                        .single()
                        .map(|dt| dt.format("%Y-%m-%d").to_string())
                        .unwrap_or_else(|| "unknown-date".to_string());
                    let day_dir = images_root.join(&date_dir_name);
                    private_directory(&day_dir)?;

                    let base_name = src
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(sanitize_filename)
                        .filter(|n| !n.is_empty())
                        .unwrap_or_else(|| format!("frame_{}.heic", frame.captured_at));

                    let dest_path =
                        write_bytes_unique(&self.read_snapshot(src)?, &day_dir, &base_name)?;
                    set_private_file_perms(&dest_path);
                    let final_name = dest_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(&base_name);
                    let rel = format!("images/{}/{}", date_dir_name, final_name);
                    copied_map.insert(src_key, rel.clone());
                    frame.image_rel_path = Some(rel);
                    images_copied += 1;
                }
            }

            Some(out_dir.join(format!("backup.{}", format.file_ext())))
        } else {
            output_path.map(|p| {
                if p.is_dir() {
                    p.join(format!("backup.{}", format.file_ext()))
                } else {
                    p.to_path_buf()
                }
            })
        };

        let frame_count: usize = sessions.iter().map(|s| s.frames.len()).sum();
        let exported_at = Local::now().timestamp();

        let payload = match format {
            ExportFormat::Json => {
                let manifest = BackupManifest {
                    format_version: 1,
                    exported_at,
                    app_version: env!("CARGO_PKG_VERSION").to_string(),
                    includes_images: with_images,
                    session_count: sessions.len(),
                    frame_count,
                    sessions: sessions.clone(),
                };
                serde_json::to_string_pretty(&manifest)?
            }
            ExportFormat::Jsonl => {
                let mut lines = Vec::with_capacity(sessions.len());
                for s in &sessions {
                    lines.push(serde_json::to_string(s)?);
                }
                let mut joined = lines.join("\n");
                if !joined.is_empty() {
                    joined.push('\n');
                }
                joined
            }
            ExportFormat::Markdown => render_markdown_export(&sessions, exported_at, with_images),
        };

        let bytes_written = payload.len() as u64;
        if let Some(ref file_path) = target_file {
            if let Some(parent) = file_path.parent() {
                if !parent.as_os_str().is_empty() {
                    fs::create_dir_all(parent)?;
                }
            }
            write_new_file(file_path, payload.as_bytes())?;

            let report_path = if with_images {
                output_path.map(|p| p.display().to_string())
            } else {
                Some(file_path.display().to_string())
            };

            Ok((
                ExportReport {
                    format: format.as_str().to_string(),
                    output_path: report_path,
                    with_images,
                    sessions_exported: sessions.len(),
                    frames_exported: frame_count,
                    images_copied,
                    images_missing,
                    bytes_written,
                },
                None,
            ))
        } else {
            Ok((
                ExportReport {
                    format: format.as_str().to_string(),
                    output_path: None,
                    with_images: false,
                    sessions_exported: sessions.len(),
                    frames_exported: frame_count,
                    images_copied: 0,
                    images_missing: 0,
                    bytes_written,
                },
                Some(payload),
            ))
        }
    }
}
fn render_markdown_export(
    sessions: &[ExportSession],
    exported_at: i64,
    with_images: bool,
) -> String {
    let mut out = String::new();
    let exported_str = Local
        .timestamp_opt(exported_at, 0)
        .single()
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_else(|| exported_at.to_string());
    out.push_str("# Capy Memory Export\n\n");
    out.push_str(&format!(
        "- Exported at: {}\n- Sessions: {}\n- Includes images: {}\n\n",
        exported_str,
        sessions.len(),
        if with_images { "yes" } else { "no" }
    ));

    let mut current_date = String::new();
    for s in sessions {
        let date_str = Local
            .timestamp_opt(s.started_at, 0)
            .single()
            .map(|dt| dt.format("%Y-%m-%d").to_string())
            .unwrap_or_else(|| "Unknown Date".to_string());
        if date_str != current_date {
            out.push_str(&format!("## {}\n\n", date_str));
            current_date = date_str;
        }

        let start_hm = format_local_hm(s.started_at);
        let end_hm = format_local_hm(s.ended_at);
        let title_suffix = s
            .window_title
            .as_deref()
            .filter(|t| !t.trim().is_empty())
            .map(|t| format!(" — {}", t.trim()))
            .unwrap_or_default();
        out.push_str(&format!(
            "### [{}–{}] {}{} (Session #{})\n\n",
            start_hm, end_hm, s.app_name, title_suffix, s.id
        ));

        let mut meta = vec![format!("source: `{}`", s.source_type)];
        if let Some(ref url) = s.url {
            if !url.trim().is_empty() {
                meta.push(format!("url: {}", url.trim()));
            }
        }
        if let Some(ref anchor) = s.context_anchor {
            if !anchor.trim().is_empty() {
                meta.push(format!("anchor: `{}`", anchor.trim()));
            }
        }
        out.push_str(&format!("- {}\n\n", meta.join(" · ")));

        if !s.content.trim().is_empty() {
            out.push_str(s.content.trim());
            out.push_str("\n\n");
        }

        if with_images {
            let linked_imgs: Vec<&str> = s
                .frames
                .iter()
                .filter_map(|f| f.image_rel_path.as_deref())
                .collect();
            if !linked_imgs.is_empty() {
                out.push_str("**Snapshots:**\n\n");
                for rel in linked_imgs {
                    out.push_str(&format!("![snapshot]({})\n", rel));
                }
                out.push('\n');
            }
        }

        out.push_str("---\n\n");
    }
    out
}

fn write_bytes_unique(bytes: &[u8], dest_dir: &Path, base_name: &str) -> Result<PathBuf> {
    use std::io::Write;
    for index in 0.. {
        let path = if index == 0 {
            dest_dir.join(base_name)
        } else {
            dest_dir.join(format!("{index}_{base_name}"))
        };
        match create_private(&path) {
            Ok(mut out) => {
                if let Err(err) = out.write_all(bytes) {
                    let _ = fs::remove_file(&path);
                    return Err(err.into());
                }
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    unreachable!()
}
