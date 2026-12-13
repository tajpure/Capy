use super::*;
impl CapyDb {
    /// Override active search synonym groups (loaded from `config.toml` and `locales/*.toml`).
    pub fn set_synonym_groups(&mut self, groups: Vec<Vec<String>>) {
        self.synonym_groups = groups;
    }

    /// Hybrid search across sessions:
    /// 1. Exact phrase + multi-term decomposition (FTS5 trigram for >=3 chars, indexed LIKE for 1-2 char CJK)
    /// 2. Zero-compute bilingual work-domain synonym expansion (e.g. timeout <-> 504, gateway <-> proxy)
    /// 3. Multi-signal relevance ranking (exact phrase, term coverage, field weights, gentle recency tie-break)
    pub fn search_sessions(
        &self,
        query: &str,
        since_ts: Option<i64>,
        app_filter: Option<&str>,
        limit: usize,
        snippet_chars: usize,
    ) -> Result<Vec<SearchHit>> {
        // Invalid input must never turn into the empty, unfiltered search.
        if query.contains('\0') {
            return Ok(Vec::new());
        }
        let cleaned_query: String = query.trim().chars().take(512).collect();
        let trimmed = cleaned_query.trim();
        let since_val = since_ts.unwrap_or(0);
        let app_like = app_filter
            .map(|a| a.trim().to_lowercase())
            .filter(|a| !a.is_empty())
            .map(|p| format!("%{}%", escape_like(&p)));
        let cap_limit = limit.clamp(1, 200);

        if trimmed.is_empty() {
            let mut stmt = self.conn.prepare(
                "SELECT id, source_type, app_bundle_id, app_name, window_title, url,
                        context_anchor, content, token_estimate, started_at, ended_at
                 FROM sessions
                 WHERE ended_at >= ?1
                   AND (?2 IS NULL OR lower(app_name) LIKE ?2 ESCAPE '\\' OR lower(app_bundle_id) LIKE ?2 ESCAPE '\\')
                 ORDER BY started_at DESC
                 LIMIT ?3",
            )?;
            let mapped = stmt.query_map(
                params![since_val, app_like, cap_limit as i64],
                map_session_row,
            )?;
            let mut hits = Vec::new();
            for r in mapped {
                let s = r?;
                let snippet = extract_snippet(&s.content, "", snippet_chars);
                hits.push(SearchHit {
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
                });
            }
            return Ok(hits);
        }

        let primary_terms = decompose_query_terms(trimmed);
        let expanded_terms = collect_expanded_synonyms(&self.synonym_groups, &primary_terms);
        let fetch_per_term = (cap_limit * 4).clamp(40, 240) as i64;

        let mut candidates: std::collections::HashMap<i64, SessionRecord> =
            std::collections::HashMap::new();

        // 1. Exact full query candidates.
        for row in
            self.query_candidates_for_term(trimmed, since_val, app_like.as_deref(), fetch_per_term)?
        {
            candidates.entry(row.id).or_insert(row);
        }

        // 2. A full page of exact matches can skip short terms. A full page from
        // the first bigram cannot: later bigrams may yield better matches.
        let exact_page_full = candidates.len() >= cap_limit;
        for term in &primary_terms {
            if term.eq_ignore_ascii_case(trimmed) {
                continue;
            }
            // Short ASCII terms require a scan, unlike indexed bigrams.
            if term.chars().count() < 3
                && (exact_page_full || (term.is_ascii() && candidates.len() >= cap_limit))
            {
                continue;
            }
            for row in self.query_candidates_for_term(
                term,
                since_val,
                app_like.as_deref(),
                fetch_per_term,
            )? {
                candidates.entry(row.id).or_insert(row);
            }
        }

        // 3. Lightweight bilingual synonym expansion candidates:
        //    - Always run fast FTS5-indexed (>=3 char) synonyms
        //    - Only add short synonyms if the candidate pool is still below cap_limit
        for syn in &expanded_terms {
            if syn.chars().count() < 3 && candidates.len() >= cap_limit {
                continue;
            }
            for row in self.query_candidates_for_term(
                syn,
                since_val,
                app_like.as_deref(),
                fetch_per_term / 2,
            )? {
                candidates.entry(row.id).or_insert(row);
            }
        }

        let latest_ts = candidates.values().map(|s| s.started_at).max().unwrap_or(0);

        let mut scored: Vec<_> = candidates
            .into_values()
            .filter_map(|s| {
                let (exact, score) = score_session_relevance(
                    &s,
                    trimmed,
                    &primary_terms,
                    &expanded_terms,
                    latest_ts,
                );
                (score > 0.0).then_some((exact, score, s))
            })
            .collect();

        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.total_cmp(&a.1))
                .then_with(|| b.2.started_at.cmp(&a.2.started_at))
        });

        let hits = scored
            .into_iter()
            .take(cap_limit)
            .map(|(_, _, s)| {
                let snippet = extract_snippet_multi(
                    &s.content,
                    trimmed,
                    &primary_terms,
                    &expanded_terms,
                    snippet_chars,
                );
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

    pub(super) fn query_candidates_for_term(
        &self,
        term: &str,
        since_val: i64,
        app_like: Option<&str>,
        cap_limit: i64,
    ) -> Result<Vec<SessionRecord>> {
        let cleaned = term.replace('\0', "");
        let trimmed = cleaned.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        search_index::candidates(
            &self.conn,
            trimmed,
            since_val,
            app_like,
            cap_limit,
            search_index::Order::Start,
        )
    }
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

fn extract_snippet_multi(
    content: &str,
    raw_query: &str,
    primary_terms: &[String],
    expanded_terms: &[String],
    max_chars: usize,
) -> String {
    let flat = content.replace('\n', " ");
    let lower_flat = flat.to_lowercase();

    if !raw_query.is_empty() && lower_flat.contains(&raw_query.to_lowercase()) {
        return extract_snippet(content, raw_query, max_chars);
    }
    for term in primary_terms {
        if !term.is_empty() && lower_flat.contains(&term.to_lowercase()) {
            return extract_snippet(content, term, max_chars);
        }
    }
    for syn in expanded_terms {
        if !syn.is_empty() && lower_flat.contains(&syn.to_lowercase()) {
            return extract_snippet(content, syn, max_chars);
        }
    }
    extract_snippet(content, "", max_chars)
}

/// Decompose a user query into normalized search terms:
/// - Splits on whitespace and punctuation
/// - Splits mixed ASCII/CJK boundaries (e.g. alphanumeric + CJK runs)
/// - Keeps explicit terms first, then adds overlapping character bigrams
///   from non-ASCII runs of at least three characters.
pub fn decompose_query_terms(query: &str) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();

    let mut push_term = |t: String| {
        if terms.len() >= MAX_DECOMPOSED_TERMS {
            return;
        }
        let cleaned = t.replace('\0', "").trim().to_string();
        let lower = cleaned.to_lowercase();
        if !cleaned.is_empty() && seen.insert(lower) {
            terms.push(cleaned);
        }
    };

    for raw_part in query.split(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                ',' | '.'
                    | ';'
                    | ':'
                    | '/'
                    | '\\'
                    | '|'
                    | '-'
                    | '_'
                    | '，'
                    | '。'
                    | '、'
                    | '；'
                    | '：'
                    | '？'
                    | '?'
                    | '!'
                    | '！'
                    | '('
                    | ')'
                    | '（'
                    | '）'
            )
    }) {
        let part = raw_part.trim();
        if part.is_empty() {
            continue;
        }
        // Split mixed ASCII / non-ASCII runs
        let mut cur = String::new();
        let mut prev_ascii: Option<bool> = None;
        for ch in part.chars() {
            let is_asc = ch.is_ascii();
            if let Some(pa) = prev_ascii {
                if pa != is_asc && !cur.is_empty() {
                    push_term(std::mem::take(&mut cur));
                }
            }
            cur.push(ch);
            prev_ascii = Some(is_asc);
        }
        push_term(cur);
    }

    // Spend only the remaining term budget on recall, never displacing a
    // later explicit word in a mixed query.
    for i in 0..terms.len() {
        if terms[i].is_ascii() {
            continue;
        }
        let chars: Vec<char> = terms[i].chars().collect();
        if chars.len() < 3 {
            continue;
        }
        for pair in chars.windows(2) {
            if terms.len() == MAX_DECOMPOSED_TERMS {
                return terms;
            }
            let bigram: String = pair.iter().collect();
            if seen.insert(bigram.to_lowercase()) {
                terms.push(bigram);
            }
        }
    }

    terms
}

pub(super) fn collect_expanded_synonyms(
    synonym_groups: &[Vec<String>],
    primary_terms: &[String],
) -> Vec<String> {
    let primary_lower: BTreeSet<String> = primary_terms.iter().map(|t| t.to_lowercase()).collect();
    let mut out = Vec::new();
    let mut seen: BTreeSet<String> = primary_lower.clone();

    for term in primary_terms {
        let tl = term.to_lowercase();
        for group in synonym_groups {
            if group.iter().any(|g| g.to_lowercase() == tl) {
                for syn in group {
                    let sl = syn.to_lowercase();
                    if seen.insert(sl) {
                        out.push(syn.clone());
                    }
                }
            }
        }
    }
    out
}

fn score_session_relevance(
    session: &SessionRecord,
    raw_query: &str,
    primary_terms: &[String],
    expanded_terms: &[String],
    latest_ts: i64,
) -> (bool, f64) {
    let title_lower = session.window_title.as_deref().unwrap_or("").to_lowercase();
    let anchor_lower = session
        .context_anchor
        .as_deref()
        .unwrap_or("")
        .to_lowercase();
    let url_lower = session.url.as_deref().unwrap_or("").to_lowercase();
    let content_lower = session.content.to_lowercase();
    let raw_lower = raw_query.to_lowercase();

    let mut score = 0.0_f64;

    // 1. Exact full query match bonus
    if !raw_lower.is_empty() {
        if title_lower.contains(&raw_lower) || anchor_lower.contains(&raw_lower) {
            score += 18.0;
        }
        if url_lower.contains(&raw_lower) {
            score += 12.0;
        }
        if content_lower.contains(&raw_lower) {
            score += 10.0;
        }
    }

    // Partial hits across multiple fields can outscore an exact body hit.
    // Rank by full phrase first, then use the score within each group.
    let exact = score > 0.0;

    // 2. Primary term coverage & field-weighted matches
    let mut matched_primary = 0usize;
    for term in primary_terms {
        let tl = term.to_lowercase();
        let in_meta = title_lower.contains(&tl) || anchor_lower.contains(&tl);
        let in_url = url_lower.contains(&tl);
        let in_body = content_lower.contains(&tl);
        if in_meta || in_url || in_body {
            matched_primary += 1;
            if in_meta {
                score += 6.0;
            }
            if in_url {
                score += 4.0;
            }
            if in_body {
                score += 3.5;
            }
        }
    }
    if !primary_terms.is_empty() && matched_primary > 0 {
        let coverage = matched_primary as f64 / primary_terms.len() as f64;
        score += 8.0 * coverage;
    }

    // 3. Synonym / cross-lingual fuzzy matches (capped so exact multi-term matches stay on top)
    let mut syn_score = 0.0_f64;
    for syn in expanded_terms {
        let sl = syn.to_lowercase();
        if title_lower.contains(&sl) || anchor_lower.contains(&sl) || url_lower.contains(&sl) {
            syn_score += 3.0;
        } else if content_lower.contains(&sl) {
            syn_score += 2.2;
        }
    }
    score += syn_score.min(9.0);

    if score <= 0.0 {
        return (false, 0.0);
    }

    // 4. Gentle recency tie-breaker (max +0.8 so relevance dominates even across 180-day history)
    let age_days = ((latest_ts - session.started_at).max(0) as f64) / 86_400.0;
    let recency_boost = 0.8 / (1.0 + age_days / 30.0);
    (exact, score + recency_boost)
}
