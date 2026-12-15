//! Select a source app by foreground metadata, never by a mention in OCR.
use super::*;

const WECHAT_BUNDLE: &str = "com.tencent.xinwechat";

// Keep app detection and explicit --from lookups on the same aliases.
fn source_aliases(name: &str) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match name {
        "wechat" | "微信" => (WECHAT_BUNDLE, "", ""),
        "飞书" => ("feishu", "", ""),
        "feishu" => ("飞书", "", ""),
        "claude" => ("claude code", "https://claude.ai/%", "claude code"),
        "claude-code" | "claude code" => ("claude code", "", "claude code"),
        "claude-desktop" => ("claude", "", ""),
        "chatgpt" => ("", "https://chatgpt.com/%", ""),
        "codex" => ("com.openai.codex", "", "codex"),
        _ => return None,
    })
}

impl CapyDb {
    /// Only infer an app from a complete name or bundle ID, never a substring.
    pub fn is_resume_app(&self, query: &str, lookback_days: u32, now_ts: i64) -> Result<bool> {
        if source_aliases(&query.to_ascii_lowercase()).is_some() {
            return Ok(true);
        }
        let since = now_ts - i64::from(lookback_days.max(1)) * 86400;
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions
             WHERE ended_at BETWEEN ?1 AND ?2 AND source_type='screen'
               AND (app_name=?3 COLLATE NOCASE OR app_bundle_id=?3 COLLATE NOCASE))",
            params![since, now_ts, query],
            |row| row.get(0),
        )?)
    }

    /// An explicit window is a hard bound. With None, only an exact project
    /// match can extend the default ten-minute window backwards.
    pub fn resume_from(
        &self,
        source: &str,
        topic: &str,
        lookback_days: u32,
        window_minutes: impl Into<Option<u32>>,
        now_ts: i64,
    ) -> Result<ResumeBundle> {
        let since = now_ts - i64::from(lookback_days.max(1)) * 86400;
        self.resume_from_since(source, topic, since, window_minutes, now_ts)
    }

    pub fn resume_from_since(
        &self,
        source: &str,
        topic: &str,
        since: i64,
        window_minutes: impl Into<Option<u32>>,
        now_ts: i64,
    ) -> Result<ResumeBundle> {
        self.resume_app_scope(
            source,
            topic,
            since,
            window_minutes.into(),
            now_ts,
            resume::Scope::App,
        )
    }

    pub(crate) fn resume_from_mcp(
        &self,
        source: &str,
        topic: &str,
        since: i64,
        window_minutes: Option<u32>,
        now_ts: i64,
    ) -> Result<ResumeBundle> {
        self.resume_app_scope(
            source,
            topic,
            since,
            window_minutes,
            now_ts,
            resume::Scope::AgentApp,
        )
    }

    fn resume_app_scope(
        &self,
        source: &str,
        topic: &str,
        since: i64,
        window_minutes: Option<u32>,
        now_ts: i64,
        scope: resume::Scope<'_>,
    ) -> Result<ResumeBundle> {
        let source = source.trim();
        let topic = topic.trim();
        anyhow::ensure!(
            !source.is_empty() && !source.contains('\0'),
            "Specify a source app"
        );
        anyhow::ensure!(!topic.contains('\0'), "Invalid topic");
        let name = source.to_ascii_lowercase();
        let (alias, browser, terminal) = source_aliases(&name).unwrap_or_default();
        // The source constraint is applied BEFORE the row limit. A later chat asking
        // about the previous assistant should never become its own checkpoint.
        // Preserve the exact source/alias, time, and literal checks before
        // LIMIT. Short terms and read-only pre-upgrade DBs use the old scan.
        // Match SQLite lower(), which folds only ASCII. Full Unicode lowering
        // here alone would reject even an exact hit such as "İZMİR".
        let folded = topic.to_ascii_lowercase();
        let probe = if folded.chars().count() >= 3 && search_index::has_anchor_index(&self.conn)? {
            Some(search_index::source_probe(&folded))
        } else {
            None
        };
        let candidates = if probe.is_some() {
            "AND id IN (SELECT rowid FROM sessions_fts WHERE sessions_fts MATCH ?9
                        UNION ALL SELECT rowid FROM anchors_fts WHERE anchors_fts MATCH ?9)"
        } else {
            ""
        };
        // Remove known 1–2 second switches before LIMIT so a burst of
        // accidental switches cannot displace a sustained visit.
        let dwell = if topic.is_empty() {
            "AND (ended_at=started_at OR ended_at-started_at>=3)"
        } else {
            ""
        };
        let sql = format!(
            "SELECT id, source_type, app_bundle_id, app_name, window_title, url,
                    context_anchor, content, token_estimate, started_at, ended_at
             FROM sessions
             WHERE ended_at BETWEEN ?1 AND ?2 AND source_type='screen'
               AND (lower(app_name)=?3 OR lower(app_bundle_id)=?3
                 OR (?8 AND lower(app_name) IN ('wechat','微信'))
                 OR (?4<>'' AND (lower(app_name)=?4 OR lower(app_bundle_id)=?4))
                 OR (?5<>'' AND url LIKE ?5)
                 OR (?6<>'' AND lower(app_name) IN ('terminal','iterm2','warp','ghostty','wezterm','kitty')
                     AND instr(lower(window_title),?6)>0))
               AND (?7='' OR instr(lower(window_title),?7)>0 OR instr(lower(content),?7)>0
                    OR instr(lower(context_anchor),?7)>0 OR instr(lower(url),?7)>0)
             {dwell} {candidates} ORDER BY ended_at DESC, id DESC LIMIT 8"
        );
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let base = params![
            since,
            now_ts,
            name,
            alias,
            browser,
            terminal,
            folded,
            alias == WECHAT_BUNDLE
        ];
        let mut args = base.to_vec();
        if let Some(ref value) = probe {
            args.push(value);
        }
        let mut rows = stmt
            .query_map(args.as_slice(), map_session_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        // A single capture has no measured dwell time. Keep snapshot-only
        // histories searchable, but prefer a sustained visit over a switch.
        if topic.is_empty() {
            let measured = rows.iter().any(|s| s.ended_at - s.started_at >= 3);
            rows.retain(|s| {
                s.ended_at - s.started_at >= 3 || (!measured && s.ended_at == s.started_at)
            });
        }
        let label = if topic.is_empty() {
            format!("Latest from {source}")
        } else {
            format!("{topic} · {source}")
        };
        self.build_resume_bundle(&label, topic, rows, window_minutes, since..=now_ts, scope)
    }
}

/// Only bring in excerpts linked to this task. Proximity alone is not evidence.
pub(super) struct Links {
    terms: BTreeSet<String>,
    anchors: BTreeSet<String>,
    files: BTreeSet<String>,
    generic_files: BTreeSet<String>,
}

impl Links {
    pub(super) fn new(
        topic: &str,
        primary: &[SessionRecord],
        synonyms: &[Vec<String>],
        scoped: bool,
    ) -> Self {
        let mut terms = BTreeSet::new();
        if !topic.is_empty() {
            terms.insert(topic.to_lowercase());
            if !scoped {
                let parts = decompose_query_terms(topic);
                for part in collect_expanded_synonyms(synonyms, &parts)
                    .into_iter()
                    .chain(parts)
                {
                    if part.chars().count() >= 3 || !part.is_ascii() {
                        terms.insert(part.to_lowercase());
                    }
                }
            }
        }
        let mut anchors = BTreeSet::new();
        let mut files = BTreeSet::new();
        let mut generic_files = BTreeSet::new();
        for p in primary {
            if let Some(anchor) = &p.context_anchor {
                if project(anchor).is_some() {
                    anchors.insert(anchor.clone());
                }
            }
            // Retain distinctive filenames even when a terminal has no project title.
            for word in p.content.split(file_separator) {
                let word = word.trim_end_matches('.');
                if let Some((stem, ext)) = word.rsplit_once('.') {
                    if stem.len() >= 4
                        && matches!(
                            ext,
                            "rs" | "swift"
                                | "py"
                                | "js"
                                | "ts"
                                | "tsx"
                                | "java"
                                | "go"
                                | "rb"
                                | "sql"
                                | "cpp"
                                | "kt"
                                | "vue"
                                | "css"
                        )
                    {
                        if matches!(
                            stem.to_ascii_lowercase().as_str(),
                            "main" | "index" | "readme" | "package"
                        ) {
                            generic_files.insert(word.to_lowercase());
                        } else {
                            files.insert(word.to_lowercase());
                        }
                    }
                }
            }
        }
        Self {
            terms,
            anchors,
            files,
            generic_files,
        }
    }

    // Vision sometimes reads a period as a bullet. Only normalize the
    // displayed copy when both project labels match and the source actually
    // names this file. Never fuzzy-match the stem, extension or outcome.
    pub(super) fn normalize_verdicts(&self, source: &SessionRecord, s: &mut SessionRecord) {
        if !terminal(s)
            || s.url.is_some()
            || is_chat(s)
            || !s
                .context_anchor
                .as_deref()
                .is_some_and(|a| a.starts_with("ocr-project:"))
            || s.context_anchor != source.context_anchor
            || !s.content.contains('•')
        {
            return;
        }
        let mut output = String::with_capacity(s.content.len());
        for line in s.content.split_inclusive('\n') {
            if !line.contains('•') || verdict(line).is_none() {
                output.push_str(line);
                continue;
            }
            for part in line.split_inclusive(|c| c != '•' && file_separator(c)) {
                let token = part.trim_end_matches(file_separator).trim_end_matches('.');
                if let Some((stem, ext)) = token.split_once('•') {
                    let key = format!("{stem}.{ext}").to_lowercase();
                    if self.files.contains(&key) || self.generic_files.contains(&key) {
                        // Use the spelling from the request, preserving case-sensitive stems.
                        if let Some(file) = source
                            .content
                            .split(file_separator)
                            .map(|word| word.trim_end_matches('.'))
                            .find(|word| {
                                word.rsplit_once('.').is_some_and(|(name, suffix)| {
                                    name == stem && suffix.eq_ignore_ascii_case(ext)
                                })
                            })
                        {
                            output.push_str(file);
                            output.push_str(&part[token.len()..]);
                            continue;
                        }
                    }
                }
                output.push_str(part);
            }
        }
        s.content = output;
    }

    // Only technical output gets the wider filename search. Keep chat
    // eligibility and short-reply matching limited to the original tail.
    pub(super) fn excerpt(&self, s: &SessionRecord, topic: &str) -> String {
        if !terminal(s)
            || is_chat(s)
            || s.url.is_some()
            || s.content.chars().nth(260).is_none()
            || (self.files.is_empty() && self.generic_files.is_empty() && topic.is_empty())
        {
            return extract_tail_chars(&s.content, 260);
        }
        let content = &s.content;
        let matches_file = |w: &&str| {
            let key = w.to_lowercase();
            self.files.contains(&key) || self.generic_files.contains(&key)
        };
        // Keep a diagnostic even if a long stream of unrelated successes
        // pushes it off screen. Keep the final state in the second half.
        for line in content.lines().rev() {
            if verdict(line) == Some(false) {
                if let Some(file) = line
                    .split(file_separator)
                    .map(|w| w.trim_end_matches('.'))
                    .find(matches_file)
                {
                    let offset = content.rfind(line).unwrap() + line.find(file).unwrap();
                    return excerpt_at(content, offset, file, 260);
                }
            }
        }
        let file = content
            .rsplit(file_separator)
            .map(|w| w.trim_end_matches('.'))
            .find(matches_file);
        matched_excerpt(content, file.unwrap_or(topic), 260)
    }

    pub(super) fn classify(
        &self,
        s: &SessionRecord,
        source: &SessionRecord,
        scoped: bool,
    ) -> Option<Link> {
        let title = s
            .window_title
            .as_deref()
            .unwrap_or("")
            .trim()
            .to_lowercase();
        let anchor = s.context_anchor.as_deref().unwrap_or("");
        if project_mismatch(source, s) {
            return None;
        }
        let candidate = project(anchor);
        let chat = is_chat(s);
        let projects = || self.anchors.iter().filter_map(|a| project(a));
        let mut confirmed = if let Some((kind, name)) = candidate {
            let exact = projects().any(|(_, known)| known.eq_ignore_ascii_case(name));
            if !exact && projects().any(|(known, _)| scoped || known == kind) {
                return None;
            }
            exact
        } else {
            !chat && projects().any(|(_, name)| has_project_name(&title, name))
        };
        let same_app = scoped && source.app_bundle_id == s.app_bundle_id;
        let visible = format!("{title}\n{}", s.content.to_lowercase());
        let text = if same_app {
            // Another tab's query string is not evidence of relevance.
            visible
        } else {
            format!(
                "{visible}\n{}",
                s.url.as_deref().unwrap_or("").to_lowercase()
            )
        };
        let mut files: Vec<_> = text
            .split(file_separator)
            .map(|word| word.trim_end_matches('.'))
            .filter(|word| self.files.contains(*word))
            .map(str::to_owned)
            .collect();
        let mut topical = self.terms.iter().any(|term| text.contains(term));
        if scoped && !same_app && terminal(s) && !chat && s.url.is_none() {
            let generic = s
                .content
                .split(file_separator)
                .map(|w| w.trim_end_matches('.').to_lowercase())
                .find(|word| self.generic_files.contains(word));
            if let Some(file) = generic {
                let source_title = source.window_title.as_deref().unwrap_or("").to_lowercase();
                let shared_title = self.anchors.is_empty()
                    && candidate.is_none()
                    && source_title
                        .split(file_separator)
                        .any(|word| distinctive(word) && has_project_name(&title, word));
                confirmed |= shared_title;
                // A common filename alone is not enough. Without a project,
                // require a test request and actual nearby test output.
                let requested = source.content.to_lowercase();
                let test_requested = requested
                    .split(file_separator)
                    .any(|w| matches!(w, "verify" | "test" | "tests" | "retest" | "check"))
                    || requested.contains("验证")
                    || requested.contains("测试");
                if confirmed
                    || (candidate.is_none()
                        && test_requested
                        && (0..=120).contains(&s.started_at.saturating_sub(source.ended_at))
                        && s.content.lines().any(|line| {
                            verdict(line).is_some()
                                && line
                                    .split(file_separator)
                                    .any(|word| word.trim_end_matches('.').to_lowercase() == file)
                        }))
                {
                    files.push(file);
                }
            }
        }
        if scoped && !same_app && terminal(s) && candidate.is_none() {
            let source_title = source.window_title.as_deref().unwrap_or("").to_lowercase();
            let source_body = extract_tail_chars(&source.content, 2400).to_lowercase();
            if self.anchors.is_empty() && !files.is_empty() {
                // An independent label in both titles can resolve competing
                // filename-only matches. Generic command names are not projects.
                confirmed = source_title
                    .split(file_separator)
                    .any(|word| distinctive(word) && has_project_name(&title, word));
            }
            if !confirmed && s.url.is_none() {
                let output = s.content.to_lowercase();
                // Restrict extra matches to technical output, never chat or notes.
                // E.g. an identifier like order_id and the phrase "order IDs".
                let identifier = output.split(file_separator).any(|token| {
                    if !token.contains('_')
                        || token.len() < 8
                        || token.starts_with('_')
                        || token.ends_with('_')
                    {
                        return false;
                    }
                    let phrase = token.replace('_', " ");
                    has_project_name(&source_body, &phrase)
                        || has_project_name(&source_body, &format!("{phrase}s"))
                });
                let repeated = self.anchors.is_empty()
                    && source_title.split(file_separator).any(|word| {
                        distinctive(word)
                            && has_project_name(&source_body, word)
                            && has_project_name(&output, word)
                    })
                    && output.split(file_separator).any(|w| {
                        matches!(
                            w,
                            "failed" | "error" | "exceeds" | "timeout" | "exception" | "denied"
                        )
                    });
                topical |= identifier || repeated;
            }
        }
        let mut implicit = false;
        if chat {
            if !eligible_chat(s) || same_app {
                return None;
            }
            if scoped {
                // Do not infer a private conversation from a single keyword.
                let corroborated = topical && shares_phrase(source, &s.content, &self.terms);
                if !corroborated {
                    if !work_reply(source, s, &title) {
                        return None;
                    }
                    implicit = true;
                }
            } else if !topical && files.is_empty() {
                return None;
            }
        } else {
            if same_app {
                let strong = (confirmed && candidate.is_some()) || !files.is_empty();
                let title_match = self.terms.iter().any(|term| title.contains(term));
                if !other_window(source, s, &title, strong, title_match) {
                    return None;
                }
            }
            // A bare project name in a window title only disambiguates a
            // file/topic match. An actual project anchor stands on its own.
            if !(topical || !files.is_empty() || (confirmed && candidate.is_some())) {
                return None;
            }
        }
        Some(Link {
            confirmed,
            files,
            implicit,
        })
    }
}

/// Keep the most recent literal hit and the end of the record within one
/// budget. Anchor on UTF-8 boundaries even when case folding changes length.
pub(super) fn matched_excerpt(text: &str, needle: &str, limit: usize) -> String {
    let tail = extract_tail_chars(text, limit);
    if needle.is_empty()
        || !tail.starts_with("...")
        || tail.to_lowercase().contains(&needle.to_lowercase())
    {
        return tail;
    }
    let start = text.rfind(needle).or_else(|| {
        if !needle.is_ascii() {
            return None;
        }
        text.to_ascii_lowercase()
            .rfind(&needle.to_ascii_lowercase())
    });
    let Some(start) = start else { return tail };
    excerpt_at(text, start, needle, limit)
}

fn excerpt_at(text: &str, start: usize, needle: &str, limit: usize) -> String {
    let snippet_len = (limit / 2).min(640);
    let before = (snippet_len / 4).min(snippet_len.saturating_sub(needle.chars().count()));
    let left = text[..start]
        .char_indices()
        .rev()
        .take(before)
        .last()
        .map_or(start, |(i, _)| i);
    let snippet: String = text[left..].chars().take(snippet_len).collect();
    let end = extract_tail_chars(text, limit - snippet_len - 8);
    format!("... {snippet}\n{end}")
}

fn distinctive(word: &str) -> bool {
    word.len() >= 5
        && word.chars().all(|c| c.is_ascii_alphanumeric())
        && !matches!(
            word,
            "error"
                | "build"
                | "tests"
                | "failed"
                | "check"
                | "claude"
                | "codex"
                | "terminal"
                | "debug"
                | "project"
                | "production"
                | "server"
                | "client"
                | "local"
                | "issue"
        )
}

fn file_separator(c: char) -> bool {
    !c.is_alphanumeric() && !matches!(c, '.' | '-' | '_')
}

pub(super) fn project(anchor: &str) -> Option<(&str, &str)> {
    let (kind, name) = anchor.split_once(':')?;
    (matches!(kind, "git" | "project") && !name.trim().is_empty()).then_some((kind, name))
}

// A verified repository name can disambiguate a prefix in another
// repository. Leave unlabelled candidates to the normal conflict checks.
pub(super) fn prefer_exact_project<T>(
    rows: &mut Vec<T>,
    topic: &str,
    session: impl Fn(&T) -> &SessionRecord,
) {
    if topic.is_empty() {
        return;
    }
    let matches = |row: &T| {
        session(row)
            .context_anchor
            .as_deref()
            .and_then(project)
            .map(|(_, name)| name.eq_ignore_ascii_case(topic))
    };
    if rows.iter().any(|row| matches(row) == Some(true)) {
        rows.retain(|row| matches(row) != Some(false));
    }
}

// Only use OCR to narrow matches. Identical labels alone neither expand
// the time window nor establish membership in a repository.
fn github_repo(anchor: &str) -> Option<(&str, &str)> {
    let (org, repo) = anchor.strip_prefix("url:github.com/")?.split_once('/')?;
    (!org.is_empty() && !repo.is_empty() && !repo.contains('/')).then_some((org, repo))
}

pub(super) fn project_mismatch(a: &SessionRecord, b: &SessionRecord) -> bool {
    let left = a.context_anchor.as_deref().unwrap_or("");
    let right = b.context_anchor.as_deref().unwrap_or("");
    if let (Some((org, _)), Some((other, _))) = (github_repo(left), github_repo(right)) {
        if !org.eq_ignore_ascii_case(other) {
            return true;
        }
    }
    fn name(anchor: &str) -> Option<&str> {
        project(anchor)
            .map(|(_, n)| n)
            .or_else(|| anchor.strip_prefix("ocr-project:"))
            .or_else(|| github_repo(anchor).map(|(_, n)| n))
    }
    matches!((name(left), name(right)), (Some(x), Some(y)) if !x.eq_ignore_ascii_case(y))
}

pub(super) fn has_project_name(title: &str, name: &str) -> bool {
    let name = name.to_lowercase();
    if name.chars().count() < 2 {
        return false;
    }
    title.match_indices(&name).any(|(i, _)| {
        let boundary = |c: char| !c.is_alphanumeric() && !matches!(c, '_' | '-');
        title[..i].chars().next_back().is_none_or(boundary)
            && title[i + name.len()..].chars().next().is_none_or(boundary)
    })
}

pub(super) struct Link {
    confirmed: bool,
    files: Vec<String>,
    implicit: bool,
}

impl Link {
    pub(super) fn has_project_or_file(&self) -> bool {
        self.confirmed || !self.files.is_empty()
    }
}

fn terminal(s: &SessionRecord) -> bool {
    matches!(
        s.app_name.to_ascii_lowercase().as_str(),
        "terminal" | "终端" | "iterm" | "iterm2" | "warp" | "ghostty" | "wezterm" | "kitty"
    )
}

// Match explicit verdicts only, not e.g. "passed" in a progress message.
fn verdict(text: &str) -> Option<bool> {
    text.split(|c: char| !c.is_alphanumeric())
        .find_map(|word| match word {
            "FAIL" | "FAILED" | "失败" => Some(false),
            "PASS" | "PASSED" | "通过" => Some(true),
            _ => None,
        })
}

/// No ordering of unverified, contradictory results establishes the project.
/// Remove all competing excerpts before truncation, including simultaneous runs.
fn separate_conflicts(rows: &mut Vec<(SessionRecord, Link)>, after: i64) -> Vec<ResumeConflict> {
    let mut runs = std::collections::BTreeMap::new();
    for (s, link) in rows.iter() {
        if link.confirmed || !terminal(s) || s.started_at < after || s.url.is_some() {
            continue;
        }
        let files = link.files.iter().collect::<BTreeSet<_>>();
        for &file in &files {
            // Several runs can share a single saved terminal session. Do
            // not let the last visible verdict hide a contradictory one.
            let mut seen = [false; 2];
            for line in s.content.lines() {
                if let Some(pass) = verdict(line) {
                    if line
                        .split(file_separator)
                        .any(|w| w.trim_end_matches('.').to_lowercase() == *file)
                    {
                        seen[usize::from(pass)] = true;
                    }
                }
            }
            if seen == [false; 2] && files.len() == 1 {
                if let Some(pass) = verdict(&s.content) {
                    seen[usize::from(pass)] = true;
                }
            }
            for pass in [true, false] {
                if seen[usize::from(pass)] {
                    runs.entry(file.clone())
                        .or_insert_with(Vec::new)
                        .push((s.id, pass));
                }
            }
        }
    }
    let mut omit = BTreeSet::new();
    let mut conflicts = Vec::new();
    for (file, group) in runs {
        if group.iter().any(|(_, pass)| *pass != group[0].1) {
            let mut session_ids: Vec<_> = group.into_iter().map(|(id, _)| id).collect();
            session_ids.sort_unstable();
            session_ids.dedup();
            omit.extend(session_ids.iter().copied());
            conflicts.push(ResumeConflict { file, session_ids });
        }
    }
    rows.retain(|(s, _)| !omit.contains(&s.id));
    conflicts
}

/// Compare like sources. An editor showing a file should not suppress
/// output from a terminal, even when that terminal has no project label.
pub(super) fn select(
    rows: Vec<(SessionRecord, Link)>,
    after: Option<i64>,
) -> (Vec<SessionRecord>, Vec<ResumeConflict>) {
    let mut resolved = std::collections::BTreeMap::<String, BTreeSet<String>>::new();
    let mut normal_files = BTreeSet::new();
    let isolated = |s: &SessionRecord| {
        s.window_title
            .as_deref()
            .unwrap_or("")
            .to_ascii_lowercase()
            .split(file_separator)
            .any(|w| matches!(w, "sandbox" | "playground" | "scratch" | "prototype"))
    };
    let mut implicit_count = 0;
    for (s, link) in &rows {
        implicit_count += usize::from(link.implicit);
        if terminal(s) && !isolated(s) {
            normal_files.extend(link.files.iter().cloned());
        }
        if link.confirmed && !link.files.is_empty() {
            resolved
                .entry(window_family(s).to_owned())
                .or_default()
                .extend(link.files.iter().cloned());
        }
    }
    let mut selected: Vec<_> = rows
        .into_iter()
        .filter(move |(s, link)| {
            // Multiple potential answers need explicit disambiguation.
            if link.implicit && implicit_count > 1 {
                return false;
            }
            if !link.confirmed
                && terminal(s)
                && isolated(s)
                && !link.files.is_empty()
                && link.files.iter().all(|file| normal_files.contains(file))
            {
                return false;
            }
            link.confirmed
                || link.files.is_empty()
                || resolved
                    .get(window_family(s))
                    .is_none_or(|files| link.files.iter().any(|f| !files.contains(f)))
        })
        .collect();
    let conflicts = after
        .map(|ts| separate_conflicts(&mut selected, ts))
        .unwrap_or_default();
    (
        selected.into_iter().take(5).map(|(row, _)| row).collect(),
        conflicts,
    )
}

fn window_family(s: &SessionRecord) -> &str {
    if terminal(s) {
        "terminal"
    } else {
        &s.app_bundle_id
    }
}

fn web_host(url: Option<&str>) -> Option<String> {
    let url = url?;
    let host = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?
        .split(['/', '?', '#'])
        .next()?
        .to_ascii_lowercase();
    if host.is_empty()
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
    {
        return None;
    }
    Some(
        host.trim_start_matches("www.")
            .trim_end_matches('.')
            .to_owned(),
    )
}

fn other_window(
    source: &SessionRecord,
    s: &SessionRecord,
    title: &str,
    strong: bool,
    title_match: bool,
) -> bool {
    let original = source
        .window_title
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_lowercase();
    let agent = |name: &str| name.contains("claude code") || name.contains("codex");
    if terminal(source) {
        return strong
            && agent(&original)
            && !agent(title)
            && !title.is_empty()
            && title != original;
    }
    // Restrict browser expansion to distinct non-assistant sites. Never
    // re-introduce a different assistant thread excluded by resume_from.
    let (Some(origin), Some(host)) = (web_host(source.url.as_deref()), web_host(s.url.as_deref()))
    else {
        return false;
    };
    matches!(origin.as_str(), "chatgpt.com" | "claude.ai")
        && (strong || title_match)
        && !host.is_empty()
        && !matches!(
            host.split('.').next(),
            Some("mail" | "webmail" | "chat" | "messages")
        )
        && ![
            "chatgpt.com",
            "claude.ai",
            "chat.openai.com",
            "gemini.google.com",
        ]
        .iter()
        .any(|domain| host.contains(domain))
}

pub(super) fn assistant(s: &SessionRecord) -> bool {
    matches!(
        web_host(s.url.as_deref()).as_deref(),
        Some("chatgpt.com" | "claude.ai" | "chat.openai.com" | "gemini.google.com")
    ) || matches!(
        s.app_name.to_ascii_lowercase().as_str(),
        "chatgpt" | "claude" | "codex" | "claude code"
    )
}

pub(super) fn is_chat(s: &SessionRecord) -> bool {
    matches!(
        web_host(s.url.as_deref()).as_deref(),
        Some(
            "web.whatsapp.com"
                | "web.telegram.org"
                | "app.slack.com"
                | "messages.google.com"
                | "mail.google.com"
                | "outlook.live.com"
                | "web.wechat.com"
                | "web.wechatapp.com"
        )
    ) || s
        .context_anchor
        .as_deref()
        .is_some_and(|a| a.starts_with("chat:"))
        || matches!(
            s.app_name.to_ascii_lowercase().as_str(),
            "messages"
                | "wechat"
                | "微信"
                | "钉钉"
                | "dingtalk"
                | "slack"
                | "telegram"
                | "discord"
                | "signal"
                | "whatsapp"
                | "lark"
                | "feishu"
                | "飞书"
                | "信息"
        )
}

// These are retrieval heuristics for already saved records. A user can
// still deliberately look up a conversation via search or an explicit source.
pub(super) fn eligible_chat(s: &SessionRecord) -> bool {
    if !is_chat(s) {
        return true;
    }
    let title = s
        .window_title
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_lowercase();
    if title.is_empty()
        || s.url.is_some()
        || [
            "家人", "家庭", "私人", "家属", "爸妈", "亲友", "family", "private", "personal",
        ]
        .iter()
        .any(|label| title.contains(label))
    {
        return false;
    }
    title.starts_with('#') || work_group(&title).is_some()
}

// A work role by itself can corroborate a topic. For implicit replies we
// additionally need the part of the room name identifying a specific project.
fn work_group(title: &str) -> Option<&str> {
    let room = title.trim_end_matches(['组', '群']).trim_end();
    [
        "产品",
        "项目",
        "研发",
        "开发",
        "工程",
        "设计",
        "测试",
        "运营",
        "财务",
        "商务",
        "值班",
        "交付",
        "需求",
        "工作",
        "团队",
        "team",
        "engineering",
        "project",
        "finance",
    ]
    .iter()
    .find_map(|role| room.strip_suffix(role).map(str::trim_end))
}

// Look for a second signal beyond the requested topic: a longer phrase
// (including unsegmented CJK) or a separate shared technical term.
fn shares_phrase(source: &SessionRecord, excerpt: &str, terms: &BTreeSet<String>) -> bool {
    let original = extract_tail_chars(&source.content, 2400).to_lowercase();
    let extra =
        |part: &str| !terms.iter().any(|term| term.contains(part)) && original.contains(part);
    excerpt
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| {
            if word.is_ascii() {
                word.len() >= 3 && extra(word)
            } else {
                word.chars()
                    .collect::<Vec<_>>()
                    .windows(3)
                    .any(|w| extra(&w.iter().collect::<String>()))
            }
        })
}

// A short answer can omit the original topic. Require a project-specific
// work group, a question followed by a decision, and a tight time bound.
fn work_reply(source: &SessionRecord, s: &SessionRecord, title: &str) -> bool {
    if !(0..=300).contains(&s.started_at.saturating_sub(source.ended_at))
        || !title.ends_with(['组', '群'])
        || s.content.lines().count() != 1
        || s.content.contains(['?', '？'])
        || !["确认", "同意", "决定", "可以"]
            .iter()
            .any(|word| s.content.trim_start().starts_with(word))
    {
        return false;
    }
    let source_title = source
        .window_title
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_lowercase();
    let question = extract_tail_chars(&source.content, 2400);
    work_group(title).is_some_and(|name| {
        name.chars().count() >= 2
            && source_title.starts_with(name)
            && question.contains(['?', '？'])
    })
}
