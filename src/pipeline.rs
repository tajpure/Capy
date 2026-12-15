mod fusion;
use crate::bridge::{OcrBox, VisibleText};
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
    last_global_tick: u64,
    slots: FxHashMap<SpatialKey, SpatialStat>,
}

pub struct SpatialUiFilter {
    global_tick: u64,
    apps: FxHashMap<String, AppSpatialState>,
}

impl SpatialUiFilter {
    pub fn new() -> Self {
        Self {
            global_tick: 0,
            apps: FxHashMap::default(),
        }
    }

    /// Filter out persistent UI chrome (top menu bar, left chat sidebar, browser tab/bookmark bar)
    /// that stays pinned at the same `(App, GridX, GridY, TextHash)` across >= 3 consecutive frames.
    pub fn filter_boxes(&mut self, app_bundle_id: &str, boxes: &[OcrBox]) -> Vec<OcrBox> {
        self.global_tick = self.global_tick.wrapping_add(1);
        let tick = self.global_tick;

        // LRU eviction of the single stalest app when exceeding 64 tracked apps (prevents cache thrashing)
        if self.apps.len() >= 64 && !self.apps.contains_key(app_bundle_id) {
            if let Some(oldest_key) = self
                .apps
                .iter()
                .min_by_key(|(_, st)| st.last_global_tick)
                .map(|(k, _)| k.clone())
            {
                self.apps.remove(&oldest_key);
            }
        }
        let state = self.apps.entry(app_bundle_id.to_string()).or_default();
        state.last_global_tick = tick;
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
    ax_lines: FxHashSet<u64>,
    verdicts: FxHashMap<u64, u64>,
    recent_signatures: VecDeque<NgramSignature>,
}

impl FuzzyLineDeduplicator {
    pub fn new() -> Self {
        Self {
            exact_hashes: FxHashSet::default(),
            ax_lines: FxHashSet::default(),
            verdicts: FxHashMap::default(),
            recent_signatures: VecDeque::with_capacity(L3_RECENT_WINDOW),
        }
    }

    pub fn clear(&mut self) {
        self.exact_hashes.clear();
        self.ax_lines.clear();
        self.verdicts.clear();
        self.recent_signatures.clear();
    }

    // AX spelling is precise. Keep indentation and operator changes such as
    // < to <=, but register the fuzzy signature to suppress OCR copies.
    fn accept_ax_line(&mut self, raw: &str) -> Option<String> {
        let line: String = raw
            .trim_end()
            .chars()
            .filter(|c| !c.is_control() || *c == '\t')
            .collect();
        if line.is_empty() {
            return None;
        }
        let novel = self.ax_lines.insert(fx_hash(&line));
        let accepted = self.accept_line(&line);
        (novel || accepted.is_some()).then_some(line)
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
        // A test can go PASS -> FAIL -> PASS during a single capture.
        // Keep the latest verdict for its line even when the rest is identical.
        if clean.split(|c: char| !c.is_alphanumeric()).any(|word| {
            matches!(
                word,
                "PASS" | "FAIL" | "PASSED" | "FAILED" | "通过" | "失败"
            )
        }) {
            let key = clean
                .split(|c: char| !c.is_alphanumeric())
                .filter(|s| !matches!(*s, "PASS" | "FAIL" | "PASSED" | "FAILED" | "通过" | "失败"))
                .collect::<String>();
            return (self.verdicts.insert(fx_hash(&key), line_hash) != Some(line_hash))
                .then_some(clean);
        }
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
            // 1..=3 char short title: exact FxHash match only (prevents merging distinct short terms)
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

/// Sort OCR boxes in reading order, clustering multi-column layouts (left sidebar / main body /
/// right inspector) by vertical whitespace gutters so columns never interleave row-by-row.
pub fn boxes_to_ordered_lines(boxes: &[OcrBox]) -> Vec<String> {
    if boxes.is_empty() {
        return Vec::new();
    }

    let valid_for_columns = boxes.len() >= 6
        && boxes
            .iter()
            .filter(|b| {
                b.x.is_finite()
                    && b.y.is_finite()
                    && b.w.is_finite()
                    && b.h.is_finite()
                    && b.w > 0.0
                    && b.x >= 0.0
                    && b.x <= 1.0
            })
            .count()
            >= 6;

    if valid_for_columns {
        if let Some((left_cut, right_cut)) = detect_column_gutters(boxes) {
            let mut top_headers: Vec<&OcrBox> = Vec::new();
            let mut left_col: Vec<&OcrBox> = Vec::new();
            let mut main_col: Vec<&OcrBox> = Vec::new();
            let mut right_col: Vec<&OcrBox> = Vec::new();

            for b in boxes {
                let x0 = if b.x.is_finite() {
                    b.x.clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let w = if b.w.is_finite() && b.w > 0.0 {
                    b.w
                } else {
                    0.0
                };
                let x1 = (x0 + w).min(1.0);

                let spans_left = left_cut.is_some_and(|cut| x0 < cut && x1 > cut);
                let spans_right = right_cut.is_some_and(|cut| x0 < cut && x1 > cut);

                if spans_left || spans_right || w >= 0.65 {
                    top_headers.push(b);
                } else if left_cut.is_some_and(|cut| x1 <= cut) {
                    left_col.push(b);
                } else if right_cut.is_some_and(|cut| x0 >= cut) {
                    right_col.push(b);
                } else {
                    main_col.push(b);
                }
            }

            let mut lines = Vec::with_capacity(boxes.len());
            // Emit full-width headers, then main body first, then sidebars so main content
            // stays contiguous and high-priority without interleaving.
            for group in [
                &mut top_headers,
                &mut main_col,
                &mut left_col,
                &mut right_col,
            ] {
                if !group.is_empty() {
                    emit_sorted_region(group, &mut lines);
                }
            }
            return lines;
        }
    }

    let mut sorted: Vec<&OcrBox> = boxes.iter().collect();
    let mut lines = Vec::with_capacity(sorted.len());
    emit_sorted_region(&mut sorted, &mut lines);
    lines
}

fn emit_sorted_region(group: &mut Vec<&OcrBox>, out: &mut Vec<String>) {
    group.sort_by(|a, b| {
        // Band boxes within 1.5% vertical screen height onto the same horizontal reading line
        let ya = if a.y.is_finite() { a.y } else { 0.0 };
        let yb = if b.y.is_finite() { b.y } else { 0.0 };
        let band_a = (ya / 0.015).round() as i32;
        let band_b = (yb / 0.015).round() as i32;
        band_a.cmp(&band_b).then_with(|| a.x.total_cmp(&b.x))
    });
    for b in group.iter() {
        for sub in b.text.lines() {
            let trimmed = sub.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
        }
    }
}

/// Detect vertical whitespace gutters separating a left sidebar (`x in 0.12..=0.34`)
/// and/or right rail (`x in 0.64..=0.88`) from the main content region.
fn detect_column_gutters(boxes: &[OcrBox]) -> Option<(Option<f32>, Option<f32>)> {
    let mut coverage = [0u32; 100];
    let mut narrow_boxes: Vec<(f32, f32)> = Vec::new();
    for b in boxes {
        if !b.x.is_finite() || !b.w.is_finite() || b.w <= 0.0 || b.w >= 0.65 {
            continue;
        }
        let x0 = b.x.clamp(0.0, 0.999);
        let x1 = (x0 + b.w).clamp(x0, 1.0);
        narrow_boxes.push((x0, x1));
        let lo = (x0 * 100.0).floor() as usize;
        let hi = ((x1 * 100.0).ceil() as usize).min(100);
        for slot in &mut coverage[lo..hi] {
            *slot += 1;
        }
    }
    if narrow_boxes.len() < 6 {
        return None;
    }

    let find_gutter = |lo_bin: usize, hi_bin: usize| -> Option<f32> {
        let mut best: Option<(usize, usize)> = None;
        let mut cur_start: Option<usize> = None;
        for (idx, &cnt) in coverage.iter().enumerate().take(hi_bin + 1).skip(lo_bin) {
            if cnt == 0 {
                cur_start.get_or_insert(idx);
            } else if let Some(s) = cur_start.take() {
                let width = idx - s;
                if width >= 2 && best.is_none_or(|(_, bw)| width > bw) {
                    best = Some((s, width));
                }
            }
        }
        if let Some(s) = cur_start {
            let width = (hi_bin + 1) - s;
            if width >= 2 && best.is_none_or(|(_, bw)| width > bw) {
                best = Some((s, width));
            }
        }
        let (start, width) = best?;
        let cut = (start as f32 + width as f32 / 2.0) / 100.0;
        let left_count = narrow_boxes.iter().filter(|&&(_, x1)| x1 <= cut).count();
        let right_count = narrow_boxes.iter().filter(|&&(x0, _)| x0 >= cut).count();
        (left_count >= 3 && right_count >= 3).then_some(cut)
    };

    let left_cut = find_gutter(12, 34);
    let right_cut = find_gutter(64, 88);
    if left_cut.is_some() || right_cut.is_some() {
        Some((left_cut, right_cut))
    } else {
        None
    }
}

fn is_browser_bundle(bundle_id: &str) -> bool {
    let lower = bundle_id.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "com.google.chrome"
            | "com.apple.safari"
            | "company.thebrowser.browser"
            | "com.brave.browser"
            | "com.microsoft.edgemac"
            | "org.mozilla.firefox"
            | "com.vivaldi.vivaldi"
            | "com.operasoftware.opera"
    ) || lower.contains("chrome")
        || lower.contains("safari")
        || lower.contains("firefox")
        || lower.contains("brave")
}

/// Drop fixed browser tab/address/bookmark chrome at the top of the screen (`y + h <= 0.085`)
/// when the frame has substantial main page content below it.
fn strip_browser_top_chrome(app_bundle_id: &str, boxes: &[OcrBox]) -> Vec<OcrBox> {
    if !is_browser_bundle(app_bundle_id) {
        return boxes.to_vec();
    }
    let body_count = boxes
        .iter()
        .filter(|b| b.y.is_finite() && b.y >= 0.085)
        .count();
    if body_count < 4 {
        return boxes.to_vec();
    }
    boxes
        .iter()
        .filter(|b| {
            let y = if b.y.is_finite() { b.y } else { 0.0 };
            let h = if b.h.is_finite() && b.h > 0.0 {
                b.h
            } else {
                0.0
            };
            (y + h) > 0.085
        })
        .cloned()
        .collect()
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
    pub(crate) existing: Option<i64>,
    pub session: NewSession,
    pub frames: Vec<NewFrame>,
}

struct ActiveBuffer {
    existing: Option<i64>,
    dirty_since: Option<(i64, std::time::Instant)>,
    key: SessionKey,
    app_name: String,
    window_title: Option<String>,
    url: Option<String>,
    context_anchor: Option<String>,
    lines: Vec<String>,
    char_count: usize,
    started_at: i64,
    last_updated_at: i64,
    last_static_at: Option<i64>,
    frames: Vec<NewFrame>,
}

pub struct Observation<'a> {
    pub now_ts: i64,
    pub app_bundle_id: &'a str,
    pub app_name: &'a str,
    pub window_title: Option<&'a str>,
    pub url: Option<&'a str>,
    pub context_anchor: Option<&'a str>,
    pub raw_boxes: &'a [OcrBox],
    pub frame_record: Option<NewFrame>,
    /// An app-specific pane replaces the full window, including any AX text.
    pub visible_text: Option<&'a str>,
}

pub struct CleaningPipeline {
    l2_filter: SpatialUiFilter,
    l3_dedup: FuzzyLineDeduplicator,
    previous_layout: Vec<u64>,
    active: Option<ActiveBuffer>,
}

impl CleaningPipeline {
    pub fn new() -> Self {
        Self {
            l2_filter: SpatialUiFilter::new(),
            l3_dedup: FuzzyLineDeduplicator::new(),
            previous_layout: Vec::new(),
            active: None,
        }
    }

    /// A single observation can finish both a prior session and a new, long one.
    pub fn ingest(&mut self, frame: Observation<'_>) -> Vec<FlushedSessionBatch> {
        self.ingest_with_ax(frame, None)
    }

    pub(crate) fn ingest_with_ax(
        &mut self,
        frame: Observation<'_>,
        ax: Option<&VisibleText>,
    ) -> Vec<FlushedSessionBatch> {
        let Observation {
            now_ts,
            app_bundle_id,
            app_name,
            window_title,
            url,
            context_anchor,
            raw_boxes,
            frame_record,
            visible_text,
        } = frame;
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

        // A tab, shell or chat may change projects without changing its window title.
        let should_flush_existing = match &self.active {
            Some(buf) => {
                buf.key != incoming_key
                    || buf.context_anchor.as_deref() != context_anchor
                    || (now_ts - buf.started_at) >= L4_MAX_DURATION_SECS
            }
            None => false,
        };

        if should_flush_existing {
            if let Some(batch) = self.flush(now_ts) {
                flushed.push(batch);
            }
        }

        // A selected pane always takes precedence over whole-window text.
        let ax = ax.filter(|_| visible_text.is_none());
        let novel_lines = if let Some(VisibleText::Layout(layout)) = ax {
            let merged = fusion::merge(&layout.lines, raw_boxes);
            self.layout_delta(merged)
        } else {
            self.previous_layout.clear();
            let ocr_lines = if let Some(text) = visible_text {
                text.lines().map(str::to_owned).collect()
            } else if raw_boxes.is_empty() {
                Vec::new()
            } else {
                let denoised = strip_browser_top_chrome(app_bundle_id, raw_boxes);
                let boxes = self.l2_filter.filter_boxes(app_bundle_id, &denoised);
                // Do not erase the only evidence of a reopened document.
                if self.active.is_none() && boxes.is_empty() {
                    boxes_to_ordered_lines(&denoised)
                } else {
                    boxes_to_ordered_lines(&boxes)
                }
            };
            let mut novel = Vec::new();
            if let Some(VisibleText::Text(text)) = ax {
                novel.extend(
                    text.lines()
                        .filter_map(|line| self.l3_dedup.accept_ax_line(line)),
                );
            }
            novel.extend(
                ocr_lines
                    .iter()
                    .filter_map(|line| self.l3_dedup.accept_line(line)),
            );
            novel
        };
        let added_chars: usize = novel_lines.iter().map(|s| s.chars().count() + 1).sum();

        if novel_lines.is_empty() && (frame_record.is_none() || self.active.is_none()) {
            return flushed;
        }

        let buf = self.active.get_or_insert_with(|| ActiveBuffer {
            existing: None,
            dirty_since: None,
            key: incoming_key,
            app_name: app_name.to_string(),
            window_title: window_title.map(|s| s.to_string()),
            url: url.map(|s| s.to_string()),
            context_anchor: context_anchor.map(|s| s.to_string()),
            lines: Vec::new(),
            char_count: 0,
            started_at: now_ts,
            last_updated_at: now_ts,
            last_static_at: None,
            frames: Vec::new(),
        });

        buf.dirty_since
            .get_or_insert_with(|| (now_ts, std::time::Instant::now()));
        buf.last_updated_at = now_ts;
        buf.last_static_at = None;
        if buf.window_title.is_none() && window_title.is_some() {
            buf.window_title = window_title.map(|s| s.to_string());
        }
        if buf.url.is_none() && url.is_some() {
            buf.url = url.map(|s| s.to_string());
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

    // Preserve repeated lines within a frame and reversions (PASS -> FAIL -> PASS).
    // Compare only adjacent verified layouts. Bounded LCS handles edits and scrolling.
    fn layout_delta(&mut self, lines: Vec<String>) -> Vec<String> {
        let current: Vec<_> = lines.iter().map(fx_hash).collect();
        let previous = std::mem::replace(&mut self.previous_layout, current);
        let current = &self.previous_layout;
        if previous == *current {
            return Vec::new();
        }
        if previous.is_empty() || previous.len().max(current.len()) > 256 {
            return lines;
        }
        let mut lengths = vec![vec![0u16; current.len() + 1]; previous.len() + 1];
        for (i, a) in previous.iter().enumerate() {
            for (j, b) in current.iter().enumerate() {
                lengths[i + 1][j + 1] = if a == b {
                    lengths[i][j] + 1
                } else {
                    lengths[i + 1][j].max(lengths[i][j + 1])
                };
            }
        }
        let (mut i, mut j) = (previous.len(), current.len());
        let mut keep = vec![true; current.len()];
        while i > 0 && j > 0 {
            if previous[i - 1] == current[j - 1] {
                keep[j - 1] = false;
                i -= 1;
                j -= 1;
            } else if lengths[i - 1][j] > lengths[i][j - 1] {
                i -= 1;
            } else {
                j -= 1;
            }
        }
        lines
            .into_iter()
            .zip(keep)
            .filter_map(|(line, keep)| keep.then_some(line))
            .collect()
    }

    // Unchanged observations prove dwell, but must not continually dirty
    // checkpoints or reset the quiet-screen timer.
    pub(crate) fn observe_static(&mut self, at: i64) {
        if let Some(buf) = &mut self.active {
            buf.last_static_at = Some(at.min(buf.started_at.saturating_add(L4_MAX_DURATION_SECS)));
        }
    }

    // Commit the last verified observation once when leaving this window.
    // Never extend a visit to the time of a flush, lock or later window.
    pub(crate) fn finish_visit(&mut self) {
        if let Some(buf) = &mut self.active {
            if let Some(at) = buf
                .last_static_at
                .take()
                .filter(|&at| at > buf.last_updated_at)
            {
                buf.last_updated_at = at;
                buf.dirty_since
                    .get_or_insert_with(|| (at, std::time::Instant::now()));
            }
        }
    }

    /// Trigger 4: Flush active buffer on user idle, lock screen, privacy circuit-breaker, or shutdown.
    pub fn flush(&mut self, _now_ts: i64) -> Option<FlushedSessionBatch> {
        let mut buf = self.active.take()?;
        self.l3_dedup.clear();
        self.previous_layout.clear();
        buf.dirty_since?;
        Some(FlushedSessionBatch {
            existing: buf.existing,
            session: buf.session(),
            frames: std::mem::take(&mut buf.frames),
        })
    }

    pub(crate) fn dirty_since(&self) -> Option<(i64, std::time::Instant)> {
        self.active.as_ref()?.dirty_since
    }

    // Keep deduplication and pending frames intact until the transaction succeeds.
    pub(crate) fn checkpoint(&mut self, db: &mut crate::db::CapyDb) -> anyhow::Result<Option<i64>> {
        let Some(buf) = self.active.as_mut().filter(|b| b.dirty_since.is_some()) else {
            return Ok(None);
        };
        let id = db.write_capture(buf.existing, &buf.session(), &buf.frames)?;
        buf.existing = Some(id);
        buf.frames.clear();
        buf.dirty_since = None;
        Ok(Some(id))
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

impl ActiveBuffer {
    fn session(&self) -> NewSession {
        let content = crate::redact::redact_secrets(&self.lines.join("\n"));
        NewSession {
            source_type: "screen".into(),
            app_bundle_id: self.key.app_bundle_id.clone(),
            app_name: self.app_name.clone(),
            window_title: self
                .window_title
                .as_deref()
                .map(crate::redact::redact_secrets),
            url: self.url.as_deref().map(crate::redact::redact_secrets),
            context_anchor: self.context_anchor.clone(),
            token_estimate: estimate_tokens(&content),
            content,
            started_at: self.started_at,
            ended_at: self.last_updated_at.max(self.started_at),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_box(text: &str, x: f32, y: f32, w: f32, h: f32) -> OcrBox {
        OcrBox {
            text: text.to_string(),
            x,
            y,
            w,
            h,
            confidence: 0.95,
        }
    }

    #[test]
    fn three_column_layout_reflows_without_interleaving() {
        let boxes = vec![
            // Left nav column (x = 0.02..0.16)
            mk_box("NAV-1 Inbox", 0.02, 0.20, 0.12, 0.03),
            mk_box("NAV-2 Issues", 0.02, 0.26, 0.12, 0.03),
            mk_box("NAV-3 Cycles", 0.02, 0.32, 0.12, 0.03),
            // Center main content (x = 0.28..0.66)
            mk_box("BODY-1 Title: Fix OAuth timeout", 0.28, 0.20, 0.35, 0.03),
            mk_box("BODY-2 Root cause is stale token", 0.28, 0.26, 0.35, 0.03),
            mk_box("BODY-3 Proposed patch ready", 0.28, 0.32, 0.35, 0.03),
            // Right properties rail (x = 0.78..0.95)
            mk_box("PROP-1 Status: In Progress", 0.78, 0.20, 0.16, 0.03),
            mk_box("PROP-2 Priority: High", 0.78, 0.26, 0.16, 0.03),
            mk_box("PROP-3 Assignee: Alex", 0.78, 0.32, 0.16, 0.03),
        ];

        let lines = boxes_to_ordered_lines(&boxes);
        // Main body lines must appear contiguously first, then left nav, then right properties
        assert_eq!(
            lines,
            vec![
                "BODY-1 Title: Fix OAuth timeout",
                "BODY-2 Root cause is stale token",
                "BODY-3 Proposed patch ready",
                "NAV-1 Inbox",
                "NAV-2 Issues",
                "NAV-3 Cycles",
                "PROP-1 Status: In Progress",
                "PROP-2 Priority: High",
                "PROP-3 Assignee: Alex",
            ]
        );
    }

    #[test]
    fn browser_top_chrome_is_stripped_when_body_exists() {
        let boxes = vec![
            mk_box("Bookmarks Bar GitHub Jira", 0.05, 0.04, 0.40, 0.02),
            mk_box("Body Line 1", 0.10, 0.20, 0.50, 0.03),
            mk_box("Body Line 2", 0.10, 0.26, 0.50, 0.03),
            mk_box("Body Line 3", 0.10, 0.32, 0.50, 0.03),
            mk_box("Body Line 4", 0.10, 0.38, 0.50, 0.03),
        ];
        let filtered = strip_browser_top_chrome("com.google.Chrome", &boxes);
        assert_eq!(filtered.len(), 4);
        assert!(filtered.iter().all(|b| !b.text.contains("Bookmarks")));
    }
}
