use super::*;
impl CapyDb {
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
        let since_ts = now_ts - (lookback_days.max(1) as i64) * 86_400;
        self.resume_context_since(topic, since_ts, window_minutes, now_ts)
    }

    pub fn resume_context_since(
        &self,
        topic: &str,
        since_ts: i64,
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
                conflicts: Vec::new(),
                key_urls: Vec::new(),
                involved_apps: Vec::new(),
                context_anchors: Vec::new(),
            });
        }

        let cleaned_topic = trimmed.replace('\0', "");
        anyhow::ensure!(!cleaned_topic.trim().is_empty(), "Invalid topic");
        let like_pat = format!("%{}%", escape_like(&cleaned_topic));
        let mut candidates = Vec::new();
        let mut seen_ids = BTreeSet::new();

        // Start with matching topics, not a newest-first walk of all sessions.
        {
            let mut topic_stmt = self.conn.prepare(
                "SELECT s.id, s.source_type, s.app_bundle_id, s.app_name, s.window_title, s.url,
                        s.context_anchor, s.content, s.token_estimate, s.started_at, s.ended_at
                 FROM sessions s
                 WHERE s.ended_at >= ?1 AND s.id IN (
                     SELECT st.session_id FROM topics t
                     CROSS JOIN session_topics st ON st.topic_id = t.id
                     WHERE t.title LIKE ?2 ESCAPE '\\'
                 )
                 ORDER BY s.ended_at DESC
                 LIMIT 5",
            )?;
            let iter = topic_stmt.query_map(params![since_ts, like_pat], map_session_row)?;
            for m in iter {
                let row = m?;
                if seen_ids.insert(row.id) {
                    candidates.push(row);
                }
            }
        }

        // For short topics the topic links take precedence over substring hits.
        if candidates.is_empty() || (candidates.len() < 5 && cleaned_topic.chars().count() >= 3) {
            let matches = search_index::candidates(
                &self.conn,
                &cleaned_topic,
                since_ts,
                None,
                5,
                search_index::Order::End,
            )?;
            for row in matches {
                if seen_ids.insert(row.id) {
                    candidates.push(row);
                }
            }
            candidates.sort_by_key(|s| std::cmp::Reverse(s.ended_at));
            candidates.truncate(5);
        }

        // Fallback to hybrid fuzzy/synonym recall if exact topic didn't match
        if candidates.is_empty() {
            let fuzzy_hits = self.search_sessions(&cleaned_topic, Some(since_ts), None, 6, 120)?;
            for hit in fuzzy_hits {
                if let Some(detail) = self.read_session_detail(hit.session_id)? {
                    candidates.push(detail.session);
                }
            }
            candidates.sort_by_key(|s| std::cmp::Reverse(s.ended_at));
        }

        self.build_resume_bundle(
            trimmed,
            trimmed,
            candidates,
            Some(window_minutes),
            since_ts..=now_ts,
            false,
        )
    }

    pub(super) fn build_resume_bundle(
        &self,
        trimmed: &str,
        topic: &str,
        mut candidates: Vec<SessionRecord>,
        window_minutes: Option<u32>,
        range: std::ops::RangeInclusive<i64>,
        scoped: bool,
    ) -> Result<ResumeBundle> {
        let (since_ts, now_ts) = range.into_inner();
        candidates.retain(|s| s.ended_at <= now_ts && (scoped || handoff::eligible_chat(s)));
        if candidates.is_empty() {
            return Ok(ResumeBundle {
                topic: trimmed.to_string(),
                found: false,
                anchor_window_start: None,
                anchor_window_end: None,
                primary_sessions: Vec::new(),
                companion_sessions: Vec::new(),
                conflicts: Vec::new(),
                key_urls: Vec::new(),
                involved_apps: Vec::new(),
                context_anchors: Vec::new(),
            });
        }

        // A recent substring in a different project (e.g. "caféine" for
        // "CAFÉ") must not displace a whole word from the same work period.
        // Preserve ordinary recency for unsegmented text and explicit sources.
        if !scoped
            && candidates.len() > 1
            && topic.chars().any(|c| c.is_lowercase() || c.is_uppercase())
        {
            let word = topic.to_lowercase();
            let whole = |s: &SessionRecord| {
                [
                    Some(s.content.as_str()),
                    s.window_title.as_deref(),
                    s.context_anchor.as_deref(),
                    s.url.as_deref(),
                ]
                .into_iter()
                .flatten()
                .any(|field| handoff::has_project_name(&field.to_lowercase(), &word))
            };
            let first = &candidates[0];
            if !whole(first) {
                if let Some(i) = candidates.iter().position(|s| {
                    first.ended_at.saturating_sub(s.ended_at) <= 1800
                        && handoff::project_mismatch(first, s)
                        && whole(s)
                }) {
                    candidates[..=i].rotate_right(1);
                }
            }
        }

        // Take the latest matching session, plus up to 2 immediately preceding matching sessions within 30 minutes
        let latest = candidates.remove(0);
        let mut primary = vec![latest.clone()];
        for cand in candidates {
            if primary.len() >= 3 {
                break;
            }
            if (latest.started_at - cand.ended_at).abs() <= 1800
                && !primary.iter().any(|p| handoff::project_mismatch(p, &cand))
            {
                primary.push(cand);
            }
        }
        primary.sort_by_key(|s| s.started_at);

        let anchor_start = primary.first().unwrap().started_at;
        let anchor_end = primary.iter().map(|s| s.ended_at).max().unwrap();
        let margin_secs = i64::from(window_minutes.unwrap_or(10)) * 60;
        let regular_start = (anchor_start - margin_secs).max(since_ts);
        let prior_project = latest
            .context_anchor
            .as_deref()
            .filter(|a| scoped && window_minutes.is_none() && handoff::project(a).is_some());
        let win_start = if prior_project.is_some() {
            (anchor_start - 30 * 60).max(since_ts)
        } else {
            regular_start
        };
        let win_end = (anchor_end + margin_secs).min(now_ts);

        let primary_ids: BTreeSet<i64> = primary.iter().map(|s| s.id).collect();

        // Bound the end-time index scan even for old checkpoints. The indexed
        // maximum duration preserves long sessions straddling the right edge.
        let mut comp_stmt = self.conn.prepare(
            "SELECT id, source_type, app_bundle_id, app_name, window_title, url,
                    context_anchor, content, token_estimate, started_at, ended_at
             FROM sessions
             WHERE ended_at >= ?1 AND started_at <= ?2
             AND (ended_at >= ?4 OR context_anchor = ?5)
             AND ended_at <= min(?3, ?2 + (SELECT max(ended_at - started_at) FROM sessions))
             ORDER BY ended_at DESC, id DESC
             LIMIT 80",
        )?;
        let comp_rows = comp_stmt.query_map(
            params![win_start, win_end, now_ts, regular_start, prior_project],
            map_session_row,
        )?;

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

        // Derive cross-window links from the same excerpts that the
        // receiving assistant sees, including a topic hit in a long record.
        for p in &mut primary {
            if p.content.chars().nth(2400).is_some() {
                p.content = format!(
                    "...(truncated)...\n{}",
                    handoff::matched_excerpt(&p.content, topic, 2400)
                );
            }
        }

        let mut companion_sessions = Vec::new();
        let links = handoff::Links::new(topic, &primary, &self.synonym_groups, scoped);
        let mut related = Vec::new();
        for r in comp_rows {
            let mut s = r?;
            if primary_ids.contains(&s.id) {
                continue;
            }
            if scoped {
                links.normalize_verdicts(primary.last().unwrap(), &mut s);
            }
            s.content = links.excerpt(&s, topic);
            if let Some(link) = links.classify(&s, &latest, scoped) {
                related.push((s, link));
            }
        }
        let (selected, conflicts) = handoff::select(related, scoped.then_some(latest.ended_at));
        for s in selected {
            let warning = [&latest, &s]
                .iter()
                .any(|row| {
                    row.context_anchor
                        .as_deref()
                        .is_some_and(|a| a.starts_with("ocr-project:"))
                })
                .then(|| {
                    "Project hint from OCR. Verify the workspace before relying on this match."
                        .to_owned()
                });
            apps_set.insert(s.app_name.clone());
            if let Some(u) = s.url.as_ref().filter(|u| !u.is_empty()) {
                key_urls_set.insert(u.clone());
            }
            if let Some(a) = s.context_anchor.as_ref().filter(|a| !a.is_empty()) {
                anchors_set.insert(a.clone());
            }
            companion_sessions.push(CompanionExcerpt {
                session_id: s.id,
                source_type: s.source_type,
                app_name: s.app_name,
                window_title: s.window_title,
                url: s.url,
                started_at: s.started_at,
                ended_at: s.ended_at,
                excerpt: s.content,
                warning,
            });
        }
        companion_sessions.reverse();

        Ok(ResumeBundle {
            topic: trimmed.to_string(),
            found: true,
            anchor_window_start: Some(win_start),
            anchor_window_end: Some(win_end),
            primary_sessions: primary,
            companion_sessions,
            conflicts,
            key_urls: key_urls_set.into_iter().collect(),
            involved_apps: apps_set.into_iter().collect(),
            context_anchors: anchors_set.into_iter().collect(),
        })
    }

    /// Parameterless "just looked at" focal recall:
    /// Scans `time_range_secs` (default 15m; auto-widens to 30m if empty when unset),
    /// excludes the asking host client window (anti-echo) and `< 3s` switch fragments,
    /// selects Top 1-2 focal sessions by recency + dwell + content density, and attaches
    /// 0-3 compact companion window summaries within `+- window_minutes`.
    pub fn resume_recent_focus(
        &self,
        time_range_secs: Option<i64>,
        window_minutes: u32,
        exclude_client: Option<&str>,
        now_ts: i64,
    ) -> Result<ResumeBundle> {
        let initial_secs = time_range_secs.unwrap_or(15 * 60).max(60);
        let windows: &[i64] = if time_range_secs.is_some() {
            &[initial_secs]
        } else {
            &[15 * 60, 30 * 60]
        };

        let mut chosen_since = now_ts.saturating_sub(initial_secs);
        let mut pool: Vec<SessionRecord> = Vec::new();
        for &secs in windows {
            let since = now_ts.saturating_sub(secs);
            chosen_since = since;
            let mut stmt = self.conn.prepare(
                "SELECT id, source_type, app_bundle_id, app_name, window_title, url,
                        context_anchor, content, token_estimate, started_at, ended_at
                 FROM sessions
                 WHERE ended_at >= ?1 AND ended_at <= ?2
                 ORDER BY ended_at DESC, id DESC
                 LIMIT 60",
            )?;
            let rows = stmt
                .query_map(params![since, now_ts], map_session_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?;

            let filtered: Vec<SessionRecord> = rows
                .into_iter()
                .filter(|s| !is_caller_echo(s, exclude_client))
                .filter(|s| {
                    let dur = (s.ended_at - s.started_at).max(0);
                    let non_ws = s.content.chars().filter(|c| !c.is_whitespace()).count();
                    dur >= 3 && non_ws >= 12
                })
                .collect();
            if !filtered.is_empty() {
                pool = filtered;
                break;
            }
        }

        if pool.is_empty() {
            return Ok(ResumeBundle {
                topic: "recent focus".to_string(),
                found: false,
                anchor_window_start: Some(chosen_since),
                anchor_window_end: Some(now_ts),
                primary_sessions: Vec::new(),
                companion_sessions: Vec::new(),
                conflicts: Vec::new(),
                key_urls: Vec::new(),
                involved_apps: Vec::new(),
                context_anchors: Vec::new(),
            });
        }

        // Score candidates by recency + dwell duration + effective content density
        let mut scored: Vec<(f64, SessionRecord)> = pool
            .into_iter()
            .map(|s| {
                let age = (now_ts - s.ended_at).max(0) as f64;
                let recency = 1.0 / (1.0 + age / 180.0);
                let dwell_secs = (s.ended_at - s.started_at).max(1) as f64;
                let dwell = ((1.0 + dwell_secs).ln() / 4.5).min(1.2);
                let non_ws = s
                    .content
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .count()
                    .min(1200) as f64;
                let density = (non_ws / 400.0).min(1.5);
                let score = recency * 3.0 + dwell + density;
                (score, s)
            })
            .collect();
        scored.sort_by(|a, b| {
            b.0.total_cmp(&a.0)
                .then_with(|| b.1.ended_at.cmp(&a.1.ended_at))
        });

        let (top_score, first) = scored.remove(0);
        let mut primary = vec![first];

        // Optional 2nd focal session if distinct window/app and strong signal
        for (score, cand) in scored {
            if primary.len() >= 2 {
                break;
            }
            let distinct = !primary.iter().any(|p| {
                p.app_bundle_id == cand.app_bundle_id
                    && p.window_title == cand.window_title
                    && p.url == cand.url
            });
            let non_ws = cand.content.chars().filter(|c| !c.is_whitespace()).count();
            if distinct && score >= top_score * 0.65 && non_ws >= 40 {
                primary.push(cand);
            }
        }
        primary.sort_by_key(|s| s.started_at);

        let anchor_start = primary.first().unwrap().started_at;
        let anchor_end = primary.iter().map(|s| s.ended_at).max().unwrap();
        let margin_secs = i64::from(window_minutes.clamp(1, 120)) * 60;
        let win_start = (anchor_start - margin_secs).max(0);
        let win_end = (anchor_end + margin_secs).min(now_ts);
        let primary_ids: BTreeSet<i64> = primary.iter().map(|s| s.id).collect();

        // Keep each primary excerpt compact so total response stays within ~2-4k tokens
        for p in &mut primary {
            if p.content.chars().nth(1200).is_some() {
                p.content = format!(
                    "...(truncated)...\n{}",
                    extract_tail_chars(&p.content, 1200)
                );
            }
        }

        let mut comp_stmt = self.conn.prepare(
            "SELECT id, source_type, app_bundle_id, app_name, window_title, url,
                    context_anchor, content, token_estimate, started_at, ended_at
             FROM sessions
             WHERE ended_at >= ?1 AND started_at <= ?2 AND ended_at <= ?3
             ORDER BY ended_at DESC, id DESC
             LIMIT 30",
        )?;
        let comp_rows = comp_stmt
            .query_map(params![win_start, win_end, now_ts], map_session_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut key_urls_set = BTreeSet::new();
        let mut apps_set = BTreeSet::new();
        let mut anchors_set = BTreeSet::new();
        let mut seen_windows: BTreeSet<(String, Option<String>)> = BTreeSet::new();

        for p in &primary {
            apps_set.insert(p.app_name.clone());
            seen_windows.insert((p.app_bundle_id.clone(), p.window_title.clone()));
            if let Some(u) = p.url.as_ref().filter(|u| !u.is_empty()) {
                key_urls_set.insert(u.clone());
            }
            if let Some(a) = p.context_anchor.as_ref().filter(|a| !a.is_empty()) {
                anchors_set.insert(a.clone());
            }
        }

        let mut companion_sessions = Vec::new();
        for s in comp_rows {
            if companion_sessions.len() >= 3 {
                break;
            }
            if primary_ids.contains(&s.id) || is_caller_echo(&s, exclude_client) {
                continue;
            }
            if (s.ended_at - s.started_at) < 3 {
                continue;
            }
            if !seen_windows.insert((s.app_bundle_id.clone(), s.window_title.clone())) {
                continue;
            }
            let excerpt = compact_preview(&s.content, 160);
            if excerpt.is_empty() {
                continue;
            }
            apps_set.insert(s.app_name.clone());
            if let Some(u) = s.url.as_ref().filter(|u| !u.is_empty()) {
                key_urls_set.insert(u.clone());
            }
            if let Some(a) = s.context_anchor.as_ref().filter(|a| !a.is_empty()) {
                anchors_set.insert(a.clone());
            }
            companion_sessions.push(CompanionExcerpt {
                session_id: s.id,
                source_type: s.source_type,
                app_name: s.app_name,
                window_title: s.window_title,
                url: s.url,
                started_at: s.started_at,
                ended_at: s.ended_at,
                excerpt,
                warning: None,
            });
        }

        Ok(ResumeBundle {
            topic: "recent focus".to_string(),
            found: true,
            anchor_window_start: Some(win_start),
            anchor_window_end: Some(win_end),
            primary_sessions: primary,
            companion_sessions,
            conflicts: Vec::new(),
            key_urls: key_urls_set.into_iter().collect(),
            involved_apps: apps_set.into_iter().collect(),
            context_anchors: anchors_set.into_iter().collect(),
        })
    }
}

/// Detect whether `session` belongs to the MCP host client that is currently asking,
/// to prevent self-referential echo in parameterless `resume_context()`.
fn is_caller_echo(session: &SessionRecord, exclude_client: Option<&str>) -> bool {
    let Some(raw_client) = exclude_client.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let lower = raw_client.to_ascii_lowercase();
    if lower == "mcp client" {
        return false;
    }

    // Extract canonical host tokens (e.g. "codex-mcp-client" -> "codex", "claude-code" -> "claude code")
    let stripped = lower
        .trim_end_matches("-mcp-client")
        .trim_end_matches("_mcp_client")
        .trim_end_matches("-mcp")
        .trim_end_matches("-client")
        .trim();
    if stripped.len() < 3 {
        return false;
    }

    let app_lower = session.app_name.to_ascii_lowercase();
    let bundle_lower = session.app_bundle_id.to_ascii_lowercase();
    let title_lower = session
        .window_title
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();

    let norm = |s: &str| -> String {
        s.chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
            .collect()
    };
    let client_key = norm(stripped);
    let app_key = norm(&app_lower);
    let bundle_key = norm(&bundle_lower);

    if client_key.len() >= 3
        && (app_key == client_key
            || bundle_key.contains(&client_key)
            || (app_key.len() >= 3 && client_key.contains(&app_key)))
    {
        return true;
    }

    // Terminal-hosted coding agents (Claude Code, Codex CLI, Gemini CLI, etc.)
    let is_terminal = matches!(
        app_lower.as_str(),
        "terminal" | "iterm2" | "warp" | "ghostty" | "wezterm" | "kitty"
    );
    if is_terminal {
        let title_key = norm(&title_lower);
        if title_key.contains(&client_key) {
            return true;
        }
        if client_key.contains("claude") && title_lower.contains("claude") {
            return true;
        }
        if client_key.contains("codex") && title_lower.contains("codex") {
            return true;
        }
    }

    false
}
