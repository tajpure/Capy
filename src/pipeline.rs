use crate::bridge::OcrBox;
use crate::db::{NewFrame, NewSession};
use rustc_hash::{FxHashMap, FxHashSet, FxHasher};
use std::collections::VecDeque;
use std::hash::{Hash, Hasher};
use unicode_normalization::UnicodeNormalization;

const GRID_COLS: f32 = 20.0;
const GRID_ROWS: f32 = 25.0;
/// Number of consecutive frames at identical (app, grid_x, grid_y, text_hash) before L2 strips as static UI chrome
const L2_STATIC_STREAK_THRESHOLD: u32 = 3;
/// Maximum tracked spatial slots per app to bound L2 memory tightly
const L2_MAX_SLOTS_PER_APP: usize = 2048;

/// L3 character n-gram Jaccard similarity threshold (> 0.85 drops near-duplicate jitter / scroll overlap)
const L3_JACCARD_THRESHOLD: f64 = 0.85;
/// Sliding window size of recent lines kept per active session for L3 fuzzy comparison
const L3_RECENT_WINDOW: usize = 128;

/// L4 session flush thresholds (Section 4 specification)
pub const L4_MAX_DURATION_SECS: i64 = 300; // 5 minutes
pub const L4_MAX_CHARS: usize = 4000; // 4,000 characters

pub fn fx_hash<T: Hash + ?Sized>(val: &T) -> u64 {
    let mut hasher = FxHasher::default();
    val.hash(&mut hasher);
    hasher.finish()
}

/// Normalize line using Unicode NFKC and collapse internal whitespace runs.
pub fn normalize_line(raw: &str) -> String {
    let nfkc: String = raw.nfkc().collect();
    let mut out = String::with_capacity(nfkc.len());
    let mut prev_space = false;
    for ch in nfkc.trim().chars() {
        if ch.is_control() {
            continue;
        }
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out
}

/// Estimate LLM tokens without loading heavy BPE weights:
/// CJK / non-ASCII ideographs average ~0.85 token/char; ASCII runs average ~1 token per 4 chars.
pub fn estimate_tokens(text: &str) -> i64 {
    let mut cjk_or_wide = 0_usize;
    let mut ascii_chars = 0_usize;
    for ch in text.chars() {
        if ch.is_ascii() {
            ascii_chars += 1;
        } else {
            cjk_or_wide += 1;
        }
    }
    let est = (cjk_or_wide as f64 * 0.85) + (ascii_chars as f64 / 4.0);
    (est.ceil() as i64).max(if text.trim().is_empty() { 0 } else { 1 })
}

// ============================================================================
// L2: Spatial Coordinate Static UI Noise Filter
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct SpatialKey {
    grid_x: u8,
    grid_y: u8,
    text_hash: u64,
}

#[derive(Debug, Clone, Copy)]
struct SpatialStat {
    last_frame_seq: u64,
    consecutive_hits: u32,
}

#[derive(Default)]
struct AppSpatialState {
    frame_seq: u64,
    slots: FxHashMap<SpatialKey, SpatialStat>,
}

pub struct SpatialUiFilter {
    apps: FxHashMap<String, AppSpatialState>,
}

impl SpatialUiFilter {
    pub fn new() -> Self {
        Self {
            apps: FxHashMap::default(),
        }
    }

    /// Filter out persistent UI chrome (top menu bar, left chat sidebar, browser tab/bookmark bar)
    /// that stays pinned at the same `(App, GridX, GridY, TextHash)` across >= 3 consecutive frames.
    pub fn filter_boxes(&mut self, app_bundle_id: &str, boxes: &[OcrBox]) -> Vec<OcrBox> {
        if self.apps.len() > 32 && !self.apps.contains_key(app_bundle_id) {
            self.apps.clear();
        }
        let state = self
            .apps
            .entry(app_bundle_id.to_string())
            .or_default();
        state.frame_seq = state.frame_seq.wrapping_add(1);
        let cur_seq = state.frame_seq;

        // Evict stale slots periodically so memory remains tiny (< 50 KB)
        if state.slots.len() > L2_MAX_SLOTS_PER_APP {
            state
                .slots
                .retain(|_, v| cur_seq.saturating_sub(v.last_frame_seq) <= 5);
        }

        let mut kept = Vec::with_capacity(boxes.len());
        for b in boxes {
            let norm = normalize_line(&b.text);
            if norm.is_empty() {
                continue;
            }
            let gx = ((b.x.clamp(0.0, 0.999)) * GRID_COLS) as u8;
            let gy = ((b.y.clamp(0.0, 0.999)) * GRID_ROWS) as u8;
            let key = SpatialKey {
                grid_x: gx,
                grid_y: gy,
                text_hash: fx_hash(&norm),
            };

            let streak = match state.slots.get_mut(&key) {
                Some(stat) => {
                    if stat.last_frame_seq == cur_seq {
                        stat.consecutive_hits
                    } else if cur_seq == stat.last_frame_seq.wrapping_add(1) {
                        stat.last_frame_seq = cur_seq;
                        stat.consecutive_hits = stat.consecutive_hits.saturating_add(1);
                        stat.consecutive_hits
                    } else {
                        stat.last_frame_seq = cur_seq;
                        stat.consecutive_hits = 1;
                        1
                    }
                }
                None => {
                    state.slots.insert(
                        key,
                        SpatialStat {
                            last_frame_seq: cur_seq,
                            consecutive_hits: 1,
                        },
                    );
                    1
                }
            };

            if streak < L2_STATIC_STREAK_THRESHOLD {
                kept.push(b.clone());
            }
        }

        kept
    }
}

impl Default for SpatialUiFilter {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// L3: Anti-Jitter Line-Level Fuzzy Deduplicator
// ============================================================================

#[derive(Debug, Clone)]
enum NgramSignature {
    /// For 2..=5 char short lines: sorted unique character 2-grams (bigrams) or exact match
    ShortBigrams(Vec<u64>),
    /// For >= 6 char lines: sorted unique character 3-grams (trigrams)
    Trigrams(Vec<u64>),
}

pub fn build_char_ngrams(chars: &[char], n: usize) -> Vec<u64> {
    if chars.len() < n || n == 0 {
        return vec![fx_hash(chars)];
    }
    let mut grams = Vec::with_capacity(chars.len() - n + 1);
    for window in chars.windows(n) {
        grams.push(fx_hash(window));
    }
    grams.sort_unstable();
    grams.dedup();
    grams
}

/// Compute Jaccard similarity `|A ∩ B| / |A ∪ B|` on two sorted, deduplicated hash slices.
/// Uses upper-bound size ratio pruning to exit in O(1) when similarity cannot exceed `min_threshold`.
pub fn sorted_jaccard(a: &[u64], b: &[u64], min_threshold: f64) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let min_len = a.len().min(b.len());
    let max_len = a.len().max(b.len());
    if max_len == 0 || (min_len as f64 / max_len as f64) <= min_threshold {
        return 0.0;
    }

    let mut i = 0;
    let mut j = 0;
    let mut intersection = 0_usize;
    while i < a.len() && j < b.len() {
        if a[i] == b[j] {
            intersection += 1;
            i += 1;
            j += 1;
        } else if a[i] < b[j] {
            i += 1;
        } else {
            j += 1;
        }
    }
    let union = a.len() + b.len() - intersection;
    if union == 0 {
        0.0
    } else {
        intersection as f64 / union as f64
    }
}

/// Strip whitespace and ASCII/CJK punctuation + lowercase ASCII for punctuation-agnostic L3 fuzzy dedup.
fn canonical_fuzzy_chars(clean: &str) -> Vec<char> {
    clean
        .chars()
        .filter(|ch| {
            !ch.is_whitespace()
                && !ch.is_ascii_punctuation()
                && !matches!(
                    ch,
                    '，' | '。'
                        | '；'
                        | '：'
                        | '！'
                        | '？'
                        | '（'
                        | '）'
                        | '【'
                        | '】'
                        | '《'
                        | '》'
                        | '、'
                        | '“'
                        | '”'
                        | '‘'
                        | '’'
                        | '—'
                        | '–'
                        | '•'
                        | '·'
                        | '…'
                        | '「'
                        | '」'
                        | '『'
                        | '』'
                )
        })
        .flat_map(|ch| ch.to_lowercase())
        .collect()
}

pub struct FuzzyLineDeduplicator {
    exact_hashes: FxHashSet<u64>,
    recent_signatures: VecDeque<NgramSignature>,
}

impl FuzzyLineDeduplicator {
    pub fn new() -> Self {
        Self {
            exact_hashes: FxHashSet::default(),
            recent_signatures: VecDeque::with_capacity(L3_RECENT_WINDOW),
        }
    }

    pub fn clear(&mut self) {
        self.exact_hashes.clear();
        self.recent_signatures.clear();
    }

    /// Returns `Some(clean_line)` if the line is novel, or `None` if dropped by L3 deduplication.
    ///
    /// Engineering rules (Section 4):
    /// - NFKC normalization + punctuation/whitespace-stripped canonical FxHash O(1) fast path.
    /// - Lines with >= 6 canonical chars: character 3-gram Jaccard > 0.85 drops near-duplicates.
    /// - Short titles with 2..=5 chars: exact hash for 2..=3 chars, or character 2-gram Jaccard > 0.85
    ///   for 4..=5 chars to avoid false collisions on tiny n-gram sets.
    pub fn accept_line(&mut self, raw_line: &str) -> Option<String> {
        let clean = normalize_line(raw_line);
        if clean.is_empty() {
            return None;
        }

        let chars = canonical_fuzzy_chars(&clean);
        let char_count = chars.len();
        if char_count == 0 {
            return None;
        }

        // Fast path: exact canonical FxHash match across entire session (ignores minor OCR space/punct jitter)
        let line_hash = fx_hash(&chars);
        if self.exact_hashes.contains(&line_hash) {
            return None;
        }

        if char_count >= 6 {
            let trigrams = build_char_ngrams(&chars, 3);
            for prev in self.recent_signatures.iter().rev() {
                if let NgramSignature::Trigrams(prev_tri) = prev {
                    if sorted_jaccard(&trigrams, prev_tri, L3_JACCARD_THRESHOLD)
                        > L3_JACCARD_THRESHOLD
                    {
                        return None;
                    }
                }
            }
            self.exact_hashes.insert(line_hash);
            if self.recent_signatures.len() >= L3_RECENT_WINDOW {
                self.recent_signatures.pop_front();
            }
            self.recent_signatures
                .push_back(NgramSignature::Trigrams(trigrams));
            Some(clean)
        } else if char_count >= 4 {
            // 4-5 char short line: 2-gram Jaccard (> 0.85)
            let bigrams = build_char_ngrams(&chars, 2);
            for prev in self.recent_signatures.iter().rev() {
                if let NgramSignature::ShortBigrams(prev_bi) = prev {
                    if sorted_jaccard(&bigrams, prev_bi, L3_JACCARD_THRESHOLD)
                        > L3_JACCARD_THRESHOLD
                    {
                        return None;
                    }
                }
            }
            self.exact_hashes.insert(line_hash);
            if self.recent_signatures.len() >= L3_RECENT_WINDOW {
                self.recent_signatures.pop_front();
            }
            self.recent_signatures
                .push_back(NgramSignature::ShortBigrams(bigrams));
            Some(clean)
        } else {
            // 1..=3 char short title: exact FxHash match only (prevents merging "报价" and "报销")
            self.exact_hashes.insert(line_hash);
            Some(clean)
        }
    }
}

impl Default for FuzzyLineDeduplicator {
    fn default() -> Self {
        Self::new()
    }
}

/// Sort OCR boxes in top-to-bottom, left-to-right reading order and extract clean text lines.
pub fn boxes_to_ordered_lines(boxes: &[OcrBox]) -> Vec<String> {
    let mut sorted: Vec<&OcrBox> = boxes.iter().collect();
    sorted.sort_by(|a, b| {
        // Band boxes within 1.5% vertical screen height onto the same horizontal reading line
        let band_a = (a.y / 0.015).round() as i32;
        let band_b = (b.y / 0.015).round() as i32;
        band_a
            .cmp(&band_b)
            .then_with(|| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal))
    });

    let mut lines = Vec::with_capacity(sorted.len());
    for b in sorted {
        for sub in b.text.lines() {
            let trimmed = sub.trim();
            if !trimmed.is_empty() {
                lines.push(trimmed.to_string());
            }
        }
    }
    lines
}

// ============================================================================
// L4: Session-Level Aggregator + 4 Flush Triggers
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
struct SessionKey {
    app_bundle_id: String,
    window_or_url_key: String,
}

pub struct FlushedSessionBatch {
    pub session: NewSession,
    pub frames: Vec<NewFrame>,
}

struct ActiveBuffer {
    key: SessionKey,
    app_name: String,
    window_title: Option<String>,
    url: Option<String>,
    context_anchor: Option<String>,
    lines: Vec<String>,
    char_count: usize,
    started_at: i64,
    last_updated_at: i64,
    frames: Vec<NewFrame>,
}

pub struct CleaningPipeline {
    l2_filter: SpatialUiFilter,
    l3_dedup: FuzzyLineDeduplicator,
    active: Option<ActiveBuffer>,
}

impl CleaningPipeline {
    pub fn new() -> Self {
        Self {
            l2_filter: SpatialUiFilter::new(),
            l3_dedup: FuzzyLineDeduplicator::new(),
            active: None,
        }
    }

    /// Ingest a captured frame's OCR boxes and metadata through L2 -> L3 -> L4.
    /// Returns `Some(FlushedSessionBatch)` whenever a prior or current session hits a flush trigger:
    /// 1. App or URL/window key changed
    /// 2. Session duration >= 5 minutes (300s)
    /// 3. Session accumulated characters >= 4,000
    pub fn ingest_frame(
        &mut self,
        now_ts: i64,
        app_bundle_id: &str,
        app_name: &str,
        window_title: Option<&str>,
        url: Option<&str>,
        context_anchor: Option<&str>,
        raw_boxes: &[OcrBox],
        frame_record: Option<NewFrame>,
    ) -> Vec<FlushedSessionBatch> {
        let mut flushed = Vec::new();

        let primary_locator = url
            .filter(|u| !u.trim().is_empty())
            .or_else(|| window_title.filter(|t| !t.trim().is_empty()))
            .unwrap_or("")
            .to_string();

        let incoming_key = SessionKey {
            app_bundle_id: app_bundle_id.to_string(),
            window_or_url_key: primary_locator,
        };

        // Trigger 1 & 2: Check if active session belongs to a different window/URL or exceeded 5 minutes
        let should_flush_existing = match &self.active {
            Some(buf) => {
                buf.key != incoming_key || (now_ts - buf.started_at) >= L4_MAX_DURATION_SECS
            }
            None => false,
        };

        if should_flush_existing {
            if let Some(batch) = self.flush(now_ts) {
                flushed.push(batch);
            }
        }

        // L2: Strip persistent spatial UI chrome for this app
        let l2_boxes = self.l2_filter.filter_boxes(app_bundle_id, raw_boxes);

        // L3: Sort reading order & apply NFKC + FxHash + Trigram/Bigram Jaccard deduplication
        let ordered_lines = boxes_to_ordered_lines(&l2_boxes);
        let mut novel_lines = Vec::new();
        let mut added_chars = 0_usize;
        for line in ordered_lines {
            if let Some(accepted) = self.l3_dedup.accept_line(&line) {
                added_chars += accepted.chars().count() + 1;
                novel_lines.push(accepted);
            }
        }

        if novel_lines.is_empty() && frame_record.is_none() {
            if let Some(buf) = &mut self.active {
                buf.last_updated_at = now_ts;
            }
            return flushed;
        }

        let buf = self.active.get_or_insert_with(|| ActiveBuffer {
            key: incoming_key,
            app_name: app_name.to_string(),
            window_title: window_title.map(|s| s.to_string()),
            url: url.map(|s| s.to_string()),
            context_anchor: context_anchor.map(|s| s.to_string()),
            lines: Vec::new(),
            char_count: 0,
            started_at: now_ts,
            last_updated_at: now_ts,
            frames: Vec::new(),
        });

        buf.last_updated_at = now_ts;
        if buf.window_title.is_none() && window_title.is_some() {
            buf.window_title = window_title.map(|s| s.to_string());
        }
        if buf.url.is_none() && url.is_some() {
            buf.url = url.map(|s| s.to_string());
        }
        if buf.context_anchor.is_none() && context_anchor.is_some() {
            buf.context_anchor = context_anchor.map(|s| s.to_string());
        }

        buf.char_count += added_chars;
        buf.lines.extend(novel_lines);
        if let Some(f) = frame_record {
            buf.frames.push(f);
        }

        // Trigger 3: Accumulated >= 4,000 characters -> flush immediately
        if buf.char_count >= L4_MAX_CHARS {
            if let Some(batch) = self.flush(now_ts) {
                flushed.push(batch);
            }
        }

        flushed
    }

    /// Trigger 4: Flush active buffer on user idle, lock screen, privacy circuit-breaker, or shutdown.
    pub fn flush(&mut self, now_ts: i64) -> Option<FlushedSessionBatch> {
        let buf = self.active.take()?;
        self.l3_dedup.clear();

        if buf.lines.is_empty() {
            return None;
        }

        let content = buf.lines.join("\n");
        let token_estimate = estimate_tokens(&content);
        let ended_at = buf.last_updated_at.max(buf.started_at).max(now_ts);

        Some(FlushedSessionBatch {
            session: NewSession {
                source_type: "screen".to_string(),
                app_bundle_id: buf.key.app_bundle_id,
                app_name: buf.app_name,
                window_title: buf.window_title,
                url: buf.url,
                context_anchor: buf.context_anchor,
                content,
                token_estimate,
                started_at: buf.started_at,
                ended_at,
            },
            frames: buf.frames,
        })
    }

    pub fn has_active_buffer(&self) -> bool {
        self.active.is_some()
    }

    pub fn secs_since_last_update(&self, now_ts: i64) -> Option<i64> {
        self.active
            .as_ref()
            .map(|buf| (now_ts - buf.last_updated_at).max(0))
    }
}

impl Default for CleaningPipeline {
    fn default() -> Self {
        Self::new()
    }
}
