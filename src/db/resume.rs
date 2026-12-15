use super::*;

#[derive(Clone, Copy)]
pub(super) enum Scope<'a> {
    Topic,
    App,
    AgentApp,
    Recent {
        client: Option<&'a str>,
        kind: Option<TargetKind>,
    },
}

/// Coarse evidence about the requested object, never authorization to act.
#[derive(Clone, Copy)]
pub(crate) enum TargetKind {
    Decision,
    Error,
    Article,
    WorkChat,
}

fn suspension(text: &str) -> bool {
    [
        "撤回",
        "暂缓",
        "搁置",
        "先别",
        "暂停实施",
        "暂不",
        "推迟",
        "on hold",
        "postpone",
        "put aside",
        "withdraw",
        "hold off",
    ]
    .iter()
    .any(|term| text.contains(term))
}

impl TargetKind {
    fn matches(self, s: &SessionRecord) -> bool {
        let text = s.content.to_ascii_lowercase();
        match self {
            Self::WorkChat => handoff::is_chat(s) && handoff::eligible_chat(s),
            Self::Decision => {
                // Keep corrections and withdrawals visible even when they
                // omit the name of the proposal being discussed.
                (handoff::assistant(s) || handoff::is_chat(s) || s.url.is_none())
                    && (suspension(&text)
                        || [
                            "方案", "决定", "最终", "确认", "采用", "decision", "decided",
                            "agreed", "approved", "plan:",
                        ]
                        .iter()
                        .any(|term| text.contains(term))
                        || text
                            .split(|c: char| !c.is_alphanumeric())
                            .any(|word| word == "final"))
            }
            // A tutorial can quote the exact same HTTP response as a failed
            // request. Prefer the diagnostic itself to an editorial page.
            Self::Error => !is_article(s, &text) && text.lines().any(diagnostic_line),
            Self::Article => is_article(s, &text),
        }
    }
}

fn is_article(s: &SessionRecord, text: &str) -> bool {
    if handoff::assistant(s)
        || handoff::is_chat(s)
        || !s
            .url
            .as_deref()
            .is_some_and(|url| url.starts_with("https://") || url.starts_with("http://"))
    {
        return false;
    }

    let title = s.window_title.as_deref().unwrap_or("").to_ascii_lowercase();
    let markers = [
        "文章",
        "专栏",
        "博客",
        "阅读时间",
        "article",
        "blog",
        "min read",
    ];
    // Avoid treating a navigation link to the blog as an article.
    let editorial =
        |line: &str| !line.contains('|') && markers.iter().any(|term| line.contains(term));
    editorial(&title)
        || text.lines().any(editorial)
        || (text.chars().nth(80).is_some()
            && text.lines().take(5).any(|line| {
                let line = line.trim_start();
                line.starts_with("by ") || line.starts_with("作者")
            }))
}

fn diagnostic_line(line: &str) -> bool {
    if ["错误", "报错", "失败", "异常"]
        .iter()
        .any(|word| line.contains(word))
        && ![
            "没有错误",
            "无错误",
            "未报错",
            "无异常",
            "没有报错",
            "未发现异常",
        ]
        .iter()
        .any(|word| line.contains(word))
    {
        return true;
    }
    if [
        "exception:",
        "traceback (",
        "panic:",
        "error:",
        "failed to ",
        "permission denied",
        "not found",
    ]
    .iter()
    .any(|term| line.contains(term))
    {
        return true;
    }

    let mut previous = "";
    for raw in line.split_whitespace() {
        let word = raw.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        if (matches!(word, "error" | "failed") || word.ends_with("exception"))
            && !matches!(previous, "no" | "0" | "without")
        {
            return true;
        }
        if (previous == "http" || previous.starts_with("http/"))
            && word.parse::<u16>().is_ok_and(|n| (400..600).contains(&n))
        {
            return true;
        }
        previous = word;
    }
    false
}

fn same_thread(a: &SessionRecord, b: &SessionRecord) -> bool {
    a.id == b.id
        || (a.app_bundle_id == b.app_bundle_id
            && a.window_title == b.window_title
            && a.url == b.url
            && a.context_anchor == b.context_anchor
            && (a.url.is_some()
                || a.window_title
                    .as_deref()
                    .is_some_and(|t| !t.trim().is_empty())))
}

// A reused native title or assistant home page is not a conversation ID.
fn has_conversation_id(s: &SessionRecord) -> bool {
    let Some(url) = &s.url else { return false };
    let path = url.split(['?', '#']).next().unwrap_or_default();
    [
        "https://chatgpt.com/c/",
        "https://chat.openai.com/c/",
        "https://claude.ai/chat/",
        "https://gemini.google.com/app/",
    ]
    .iter()
    .any(|prefix| {
        path.strip_prefix(prefix)
            .is_some_and(|id| !id.trim_matches('/').is_empty())
    })
}

// A short visit can still be a competing task when the projects disagree
// or two different conversations were active in quick succession.
fn competing(a: &SessionRecord, b: &SessionRecord, allow_short: bool) -> bool {
    let gap = a.ended_at.abs_diff(b.ended_at);
    if gap > 600 || same_thread(a, b) {
        return false;
    }
    let assistants = handoff::assistant(a) && handoff::assistant(b);
    let mismatch = handoff::project_mismatch(a, b);
    if !(assistants || a.app_bundle_id == b.app_bundle_id && mismatch) {
        return false;
    }
    let min_dwell = if allow_short && (mismatch || gap <= 90) {
        3
    } else {
        15
    };
    [a, b]
        .iter()
        .all(|s| s.ended_at - s.started_at >= min_dwell && has_text(s))
}

fn has_text(s: &SessionRecord) -> bool {
    s.content
        .chars()
        .filter(|c| !c.is_whitespace())
        .nth(11)
        .is_some()
}

fn competing_pair(
    rows: &[SessionRecord],
    recent: bool,
    allow_short: bool,
    now: i64,
) -> Option<[&SessionRecord; 2]> {
    let (first, rest) = rows.split_first()?;
    if let Some(other) = rest.iter().find(|s| competing(first, s, allow_short)) {
        return Some([first, other]);
    }
    // A dense page can outrank both discussions. Check only fresh assistant
    // threads here, never let older pairs veto a targeted lookup.
    if recent {
        let discussions: Vec<_> = rest
            .iter()
            .filter(|s| now.saturating_sub(s.ended_at) <= 120 && handoff::assistant(s))
            .collect();
        for (i, &a) in discussions.iter().enumerate() {
            if let Some(&b) = discussions[i + 1..].iter().find(|b| competing(a, b, true)) {
                return Some([a, b]);
            }
        }
    }
    None
}

fn focus_score(s: &SessionRecord, now: i64, latest: bool, caller_start: Option<i64>) -> f64 {
    let age = now.saturating_sub(s.ended_at) as f64;
    let recency = 1.0 / (1.0 + age / 180.0);
    // Bound the advantage of a long page over a short reply. Only the
    // last eligible screen can support a transition into this client.
    let dwell = ((1.0 + (s.ended_at - s.started_at) as f64).ln() / 4.5).min(0.8);
    let density = s
        .content
        .chars()
        .filter(|c| !c.is_whitespace())
        .take(200)
        .count() as f64
        / 400.0;
    let mut score = recency * 3.0 + dwell + density;
    if latest && s.source_type == "screen" {
        if handoff::assistant(s) {
            score += recency * 0.65;
        }
        if caller_start.is_some_and(|start| (0..=30).contains(&start.saturating_sub(s.ended_at))) {
            score += recency * 0.5;
        }
    }
    score
}

impl ResumeBundle {
    pub fn requires_confirmation(&self) -> bool {
        !self.candidates.is_empty() || !self.conflicts.is_empty()
    }

    pub fn status(&self) -> &'static str {
        if self.requires_confirmation() {
            "ambiguous"
        } else if self.found {
            "resolved"
        } else {
            "not_found"
        }
    }
}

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
            return Ok(ResumeBundle::default());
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
            Scope::Topic,
        )
    }

    pub(super) fn build_resume_bundle(
        &self,
        trimmed: &str,
        topic: &str,
        candidates: Vec<SessionRecord>,
        window_minutes: Option<u32>,
        range: std::ops::RangeInclusive<i64>,
        scope: Scope<'_>,
    ) -> Result<ResumeBundle> {
        let (since_ts, now_ts) = range.into_inner();
        let scoped = !matches!(scope, Scope::Topic);
        let recent = matches!(scope, Scope::Recent { .. });
        let mut bounded = Vec::new();
        for mut s in candidates {
            if s.ended_at <= now_ts
                && (matches!(scope, Scope::App)
                    || (matches!(scope, Scope::AgentApp) && !topic.is_empty())
                    || handoff::eligible_chat(&s))
                && self.restrict_since(&mut s, since_ts, topic)?
            {
                bounded.push(s);
            }
        }
        let mut candidates = bounded;
        handoff::prefer_exact_project(&mut candidates, topic, |s| s);
        if candidates.is_empty() {
            return Ok(ResumeBundle {
                topic: trimmed.into(),
                anchor_window_start: Some(since_ts),
                anchor_window_end: Some(now_ts),
                ..Default::default()
            });
        }
        // Different recent errors or articles can be equally plausible even
        // when neither window identifies a repository or an AI conversation.
        let mut pair = competing_pair(&candidates, recent, topic.is_empty(), now_ts);
        if let Scope::Recent { kind: Some(_), .. } = scope {
            let first = &candidates[0];
            if let Some(other) = candidates[1..]
                .iter()
                .find(|s| !same_thread(first, s) && first.ended_at.abs_diff(s.ended_at) <= 90)
            {
                pair = Some([first, other]);
            }
        }
        // A chat app can contain several independent work rooms. Never use
        // the last active room as a tie-breaker for a generic group request.
        if !matches!(scope, Scope::App) && topic.is_empty() && handoff::is_chat(&candidates[0]) {
            let first = &candidates[0];
            if let Some(other) = candidates[1..].iter().find(|s| {
                handoff::is_chat(s)
                    && !same_thread(first, s)
                    && first.ended_at.abs_diff(s.ended_at) <= 900
            }) {
                pair = Some([first, other]);
            }
        }
        if let Some(pair) = pair {
            return Ok(ResumeBundle {
                topic: trimmed.into(),
                found: true,
                candidates: pair
                    .map(|s| ResumeCandidate {
                        session_id: s.id,
                        app: crate::redact::redact_secrets(&s.app_name),
                        started_at: s.started_at,
                    })
                    .into(),
                ..Default::default()
            });
        }
        // A hold already answers whether to proceed. Do not invite a
        // follow-up read of the superseded proposal, even by reference.
        let hold = (recent || matches!(scope, Scope::AgentApp))
            && handoff::assistant(&candidates[0])
            && suspension(&candidates[0].content.to_ascii_lowercase());
        if recent || hold {
            candidates.truncate(1);
        } else if scoped {
            let first = candidates.remove(0);
            candidates.retain(|s| same_thread(&first, s));
            candidates.insert(0, first);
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
                && !(handoff::assistant(&latest)
                    && handoff::assistant(&cand)
                    && !same_thread(&latest, &cand))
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
        let limit = if recent { 1200 } else { 2400 };
        let mut truncated_session_ids = Vec::new();
        for p in &mut primary {
            if p.content.chars().nth(limit).is_some() {
                truncated_session_ids.push(p.id);
                p.content = format!(
                    "...(truncated)...\n{}",
                    handoff::matched_excerpt(&p.content, topic, limit)
                );
            }
        }

        let mut companion_sessions = Vec::new();
        let links = handoff::Links::new(topic, &primary, &self.synonym_groups, scoped);
        let mut related = Vec::new();
        let mut previous_session = None;
        let document_topic = topic.to_lowercase();
        let named_chat = matches!(scope, Scope::AgentApp) && handoff::is_chat(&latest);
        for r in comp_rows {
            let mut s = r?;
            if primary_ids.contains(&s.id) {
                continue;
            }
            if let Scope::Recent { client, .. } = scope {
                if is_caller_echo(&s, client) || s.ended_at - s.started_at < 3 {
                    continue;
                }
            }
            if handoff::assistant(&latest) && handoff::assistant(&s) {
                if !same_thread(&latest, &s) {
                    continue;
                }
                if recent || hold {
                    // The latest reply may refer to a prior proposal. Supply
                    // one in-range reference without appending an old draft.
                    if !hold
                        && previous_session.is_none()
                        && has_conversation_id(&latest)
                        && s.started_at >= since_ts
                        && s.ended_at <= latest.started_at
                        && handoff::eligible_chat(&s)
                        && has_text(&s)
                    {
                        previous_session = Some(s.id);
                    }
                    continue;
                }
            }
            if !self.restrict_since(&mut s, since_ts, "")? {
                continue;
            }
            // A shared fragment of a compound topic is not evidence
            // that two distinct web documents belong to the same task.
            if !topic.is_empty()
                && latest.url.is_some()
                && s.url.is_some()
                && latest.url != s.url
                && !handoff::assistant(&latest)
                && !handoff::assistant(&s)
                && ![
                    s.window_title.as_deref(),
                    s.url.as_deref(),
                    Some(s.content.as_str()),
                ]
                .into_iter()
                .flatten()
                .any(|field| field.to_lowercase().contains(&document_topic))
            {
                continue;
            }
            if scoped {
                links.normalize_verdicts(primary.last().unwrap(), &mut s);
            }
            s.content = links.excerpt(&s, topic);
            if let Some(link) = links.classify(&s, &latest, scoped) {
                // A keyword shared with another app does not authorize
                // attaching that app's text to a named chat handoff.
                if named_chat && !link.has_project_or_file() {
                    continue;
                }
                related.push((s, link));
            }
        }
        let (selected, conflicts) = handoff::select(related, scoped.then_some(latest.ended_at));
        if !conflicts.is_empty() {
            previous_session = None;
        }
        for mut s in selected.into_iter().take(if recent { 3 } else { 5 }) {
            if recent {
                s.content = compact_preview(&s.content, 160);
            }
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
            truncated_session_ids,
            possible_hold: hold,
            previous_session,
            companion_sessions,
            conflicts,
            candidates: Vec::new(),
            key_urls: key_urls_set.into_iter().collect(),
            involved_apps: apps_set.into_iter().collect(),
            context_anchors: anchors_set.into_iter().collect(),
            lookback_secs: None,
            auto_expanded: false,
        })
    }

    /// Session text can aggregate observations older than the requested
    /// interval. For a straddling session use only an in-range observation.
    fn restrict_since(&self, s: &mut SessionRecord, since: i64, topic: &str) -> Result<bool> {
        if s.started_at >= since {
            return Ok(true);
        }
        let frame: Option<(i64, i64)> = self
            .conn
            .query_row(
                "SELECT id, captured_at FROM frames
                 WHERE session_id=?1 AND captured_at BETWEEN ?2 AND ?3
                 AND ocr_boxes_zstd IS NOT NULL ORDER BY captured_at DESC, id DESC LIMIT 1",
                params![s.id, since, s.ended_at],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((id, at)) = frame else {
            return Ok(false);
        };
        let Ok(boxes) = self.frame_ocr(s.id, id) else {
            return Ok(false);
        };
        s.content = boxes
            .into_iter()
            .map(|b| b.text)
            .collect::<Vec<_>>()
            .join("\n");
        s.started_at = at;
        s.token_estimate = crate::pipeline::estimate_tokens(&s.content);
        Ok(!s.content.trim().is_empty()
            && (topic.is_empty() || s.content.to_lowercase().contains(&topic.to_lowercase())))
    }

    /// Rank eligible recent work, then apply the same evidence and conflict
    /// checks as a targeted handoff. Widen only when no eligible work exists.
    pub fn resume_recent_focus(
        &self,
        time_range_secs: Option<i64>,
        window_minutes: u32,
        exclude_client: Option<&str>,
        now_ts: i64,
    ) -> Result<ResumeBundle> {
        self.resume_recent_focus_with_kind(
            None,
            time_range_secs,
            window_minutes,
            exclude_client,
            now_ts,
        )
    }

    pub(crate) fn resume_recent_focus_with_kind(
        &self,
        kind: Option<TargetKind>,
        time_range_secs: Option<i64>,
        window_minutes: u32,
        exclude_client: Option<&str>,
        now_ts: i64,
    ) -> Result<ResumeBundle> {
        let initial_secs = time_range_secs.unwrap_or(15 * 60).max(1);
        let windows: &[i64] = if time_range_secs.is_some() {
            &[initial_secs]
        } else {
            &[15 * 60, 30 * 60]
        };

        let mut chosen_secs = initial_secs;
        let mut chosen_since = now_ts.saturating_sub(initial_secs);
        let mut pool: Vec<SessionRecord> = Vec::new();
        let mut caller_start = None;
        for &secs in windows {
            let since = now_ts.saturating_sub(secs);
            chosen_secs = secs;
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

            caller_start = None;
            for mut s in rows {
                if is_caller_echo(&s, exclude_client) {
                    // Keep only the timestamp of the adjoining host visit.
                    if pool.is_empty() && s.source_type == "screen" {
                        caller_start = Some(s.started_at);
                    }
                    continue;
                }
                if !handoff::eligible_chat(&s)
                    || s.ended_at - s.started_at < 3
                    || !self.restrict_since(&mut s, since, "")?
                    || !has_text(&s)
                {
                    continue;
                }
                // Newest first. A prior draft in the same conversation must
                // neither outrank a revision nor reappear as another choice.
                if handoff::assistant(&s) && pool.iter().any(|newer| same_thread(newer, &s)) {
                    continue;
                }
                pool.push(s);
            }
            if !pool.is_empty() {
                break;
            }
        }

        // Stable descending order preserves the time/id tie break from SQL.
        let mut scored: Vec<_> = pool
            .into_iter()
            .enumerate()
            // Filter after deduplication and enumeration. A missing match must
            // not revive a superseded draft, widen time or invent a transition.
            .filter(|(_, s)| kind.is_none_or(|k| k.matches(s)))
            .map(|(i, s)| (focus_score(&s, now_ts, i == 0, caller_start), s))
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));

        let mut bundle = self.build_resume_bundle(
            "recent focus",
            "",
            scored.into_iter().map(|(_, s)| s).collect(),
            Some(window_minutes.clamp(1, 120)),
            chosen_since..=now_ts,
            Scope::Recent {
                client: exclude_client,
                kind,
            },
        )?;
        bundle.lookback_secs = Some(chosen_secs);
        bundle.auto_expanded = time_range_secs.is_none() && chosen_secs > initial_secs;
        Ok(bundle)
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
