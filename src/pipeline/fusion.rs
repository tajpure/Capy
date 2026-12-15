//! Same-frame TextEdit fusion. The source Vision boxes are immutable replay evidence.
use crate::bridge::{AxLine, OcrBox};
use unicode_normalization::UnicodeNormalization;

type Rect = [f32; 4];

fn valid([x, y, w, h]: Rect) -> bool {
    x >= 0. && y >= 0. && w > 0. && h > 0. && x + w <= 1.001 && y + h <= 1.001
}

fn overlap(a: f32, w: f32, b: f32, v: f32) -> f32 {
    ((a + w).min(b + v) - a.max(b)).max(0.)
}

fn same_row([x, y, w, h]: Rect, b: &OcrBox) -> bool {
    valid([b.x, b.y, b.w, b.h])
        && overlap(y, h, b.y, b.h) >= 0.60 * h.min(b.h)
        && overlap(x, w, b.x, b.w) >= 0.50 * w.min(b.w)
        && b.h <= 2.0 * h
}

// Comparison only. Never normalize the saved AX spelling, indentation or operators.
fn key(text: &str) -> String {
    text.nfkc()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

// Bound both the number and cost of fuzzy comparisons. Numeric changes, status
// changes and different operators must survive, even on otherwise identical lines.
fn close(a: &str, b: &str) -> bool {
    if a.len().max(b.len()) > 512 {
        return false;
    }
    let a: Vec<_> = a.chars().collect();
    let b: Vec<_> = b.chars().collect();
    let n = a.len().max(b.len());
    let budget = (n * 12 / 100).min(3);
    if budget == 0 || a.len().abs_diff(b.len()) > budget || n > 256 {
        return false;
    }
    let significant = |c: &&char| c.is_ascii_digit() || "=<>!+-*/".contains(**c);
    if a.iter()
        .filter(significant)
        .ne(b.iter().filter(significant))
    {
        // Only a dropped comparison stroke in an otherwise identical expression.
        // A change in AX itself is still recorded by the exact frame delta.
        if a.len() == b.len() + 1
            && a.windows(2).enumerate().any(|(i, pair)| {
                matches!(pair, ['<', '='] | ['>', '='])
                    && a[..=i] == b[..=i]
                    && a[i + 2..] == b[i + 1..]
            })
        {
            return true;
        }
        // A letter mistaken for a digit inside an identifier, e.g. o.amount.
        return a.len() == b.len()
            && a.iter().zip(&b).filter(|(x, y)| x != y).count() == 1
            && a.iter().zip(&b).enumerate().any(|(i, (&x, &y))| {
                matches!((x, y), ('o', '0') | ('l', '1') | ('i', '1'))
                    && (a.get(i + 1) == Some(&'.')
                        || a.get(i + 1).is_some_and(|c| c.is_alphabetic())
                        || (i > 0 && a[i - 1].is_alphabetic()))
            });
    }
    let mut row: Vec<_> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let old = row[j + 1];
            row[j + 1] = (diagonal + usize::from(x != y)).min(1 + row[j].min(old));
            diagonal = old;
        }
        if row.iter().min().copied().unwrap_or(0) > budget {
            return false;
        }
    }
    row[b.len()] <= budget
}

// A single Vision observation can contain both the code and an adjacent error.
// Split only at an unambiguous boundary in the original, not at a byte index
// computed from normalized Unicode.
fn remainder<'a>(ocr: &'a str, ax: &str) -> Option<&'a str> {
    let ocr = ocr.trim();
    let ax = ax.trim();
    if ax.chars().count() < 4 {
        return None;
    }
    if let Some(rest) = ocr
        .strip_prefix(ax)
        .filter(|s| s.starts_with(char::is_whitespace))
    {
        return Some(rest.trim());
    }
    ocr.strip_suffix(ax)
        .filter(|s| s.ends_with(char::is_whitespace))
        .map(str::trim)
}

struct Candidate {
    ids: Vec<usize>,
    rank: u8,
    rest: Option<String>,
}

fn best_match(
    line: &AxLine,
    rect: Rect,
    candidates: &[usize],
    boxes: &[OcrBox],
) -> Option<Candidate> {
    let target = key(&line.text);
    if target.is_empty() {
        return None;
    }
    let [x, _, w, h] = rect;
    let mut best = None;
    let mut rank = 0;
    let mut ambiguous = false;
    for start in 0..candidates.len() {
        let mut text = String::new();
        for end in start..(start + 4).min(candidates.len()) {
            let b = &boxes[candidates[end]];
            if end > start {
                let prev = &boxes[candidates[end - 1]];
                if b.x - (prev.x + prev.w) > 1.5 * h {
                    break;
                }
            }
            text.push_str(&b.text);
            let joined = key(&text);
            let first = &boxes[candidates[start]];
            let span = b.x + b.w - first.x;
            let shared = overlap(x, w, first.x, span);
            let rest = if start == end {
                remainder(&text, &line.text)
            } else {
                None
            };
            let score = if joined == target {
                3
            } else if rest.is_some() {
                2
            } else if line.coverage_safe
                && shared >= 0.8 * span
                && shared >= 0.55 * w
                && close(&target, &joined)
            {
                1
            } else {
                continue;
            };
            if score > rank {
                rank = score;
                ambiguous = false;
                best = Some(Candidate {
                    ids: candidates[start..=end].to_vec(),
                    rank,
                    rest: rest.map(str::to_owned),
                });
            } else if score == rank {
                ambiguous = true;
            }
        }
    }
    if ambiguous {
        None
    } else {
        best
    }
}

/// A single verified text area supplies AX rows in document order. Match nearby
/// fragments before inserting unmatched image text at its actual vertical position.
pub(super) fn merge(lines: &[AxLine], boxes: &[OcrBox]) -> Vec<String> {
    let mut matches = Vec::new();
    let mut consumed = vec![false; boxes.len()];
    let mut residual = vec![None; boxes.len()];
    for line in lines.iter().take(64) {
        let Some(rect) = line.rect.filter(|r| valid(*r)) else {
            continue;
        };
        let mut ids: Vec<_> = boxes
            .iter()
            .enumerate()
            .filter(|(_, b)| same_row(rect, b))
            .map(|(i, _)| i)
            .take(13)
            .collect();
        if ids.len() > 12 {
            continue;
        }
        ids.sort_by(|&a, &b| boxes[a].x.total_cmp(&boxes[b].x));
        if let Some(m) = best_match(line, rect, &ids, boxes) {
            matches.push(m);
        }
    }
    matches.sort_by_key(|m| std::cmp::Reverse(m.rank));
    for m in matches {
        if m.ids.iter().any(|&i| consumed[i]) {
            continue;
        }
        residual[m.ids[0]] = m.rest;
        for i in m.ids {
            consumed[i] = true;
        }
    }

    // No geometry means no fuzzy matching. Only suppress a unique exact copy.
    for line in lines.iter().filter(|l| l.rect.is_none()) {
        let k = key(&line.text);
        if k.is_empty() {
            continue;
        }
        let mut exact = boxes
            .iter()
            .enumerate()
            .filter(|(i, b)| !consumed[*i] && key(&b.text) == k);
        if let Some((i, _)) = exact.next() {
            if exact.next().is_none() {
                consumed[i] = true;
            }
        }
    }

    let mut inserts = vec![Vec::new(); lines.len() + 1];
    for (i, b) in boxes.iter().enumerate() {
        let text = if let Some(rest) = residual[i].as_deref() {
            rest
        } else if consumed[i] {
            continue;
        } else {
            &b.text
        };
        let slot = lines
            .iter()
            .position(|line| {
                line.rect.is_some_and(|[x, y, _, h]| {
                    let dy = b.y + 0.5 * b.h - (y + 0.5 * h);
                    dy < -0.5 * h || (dy.abs() <= 0.5 * h && b.x + b.w <= x)
                })
            })
            .unwrap_or(lines.len());
        inserts[slot].push((b, text));
    }
    let mut result = Vec::new();
    for (idx, mut extra) in inserts.into_iter().enumerate() {
        extra.sort_by(|(a, _), (b, _)| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
        for (_, text) in extra {
            result.extend(
                text.lines()
                    .map(super::normalize_line)
                    .filter(|s| !s.is_empty()),
            );
        }
        if let Some(line) = lines.get(idx) {
            result.push(
                line.text
                    .chars()
                    .filter(|c| !c.is_control() || *c == '\t')
                    .collect(),
            );
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, y: f32) -> AxLine {
        AxLine {
            text: text.into(),
            rect: Some([0.1, y, 0.4, 0.04]),
            coverage_safe: true,
        }
    }
    fn fragment(text: &str, x: f32, y: f32, w: f32) -> OcrBox {
        OcrBox {
            text: text.into(),
            x,
            y,
            w,
            h: 0.035,
            confidence: 0.8,
        }
    }

    #[test]
    fn separate_columns_and_image_captions_survive_in_reading_order() {
        let lines = [line("LIMIT 25;", 0.1), line("Summary", 0.5)];
        let boxes = [
            fragment("LIMIT 25;", 0.7, 0.1, 0.2),
            fragment("25;", 0.3, 0.1, 0.1),
            fragment("LIMIT", 0.1, 0.1, 0.19),
            fragment("chart: 403", 0.1, 0.35, 0.25),
        ];
        let original = boxes.clone();
        assert_eq!(
            merge(&lines, &boxes),
            ["LIMIT 25;", "LIMIT 25;", "chart: 403", "Summary"]
        );
        assert_eq!(boxes, original);
    }

    #[test]
    fn retain_an_inline_error_and_do_not_merge_unrelated_values() {
        let lines = [line("  await fetch(url);", 0.2), line("total = 1000", 0.4)];
        let boxes = [
            fragment("await fetch(url);  Error: 404", 0.1, 0.2, 0.6),
            fragment("total = 1001", 0.1, 0.4, 0.4),
        ];
        assert_eq!(
            merge(&lines, &boxes),
            [
                "  await fetch(url);",
                "Error: 404",
                "total = 1000",
                "total = 1001"
            ]
        );
    }

    #[test]
    fn dropped_operator_stroke_only_matches_on_the_same_line() {
        let ax = line("if size <= maxBytes {", 0.3);
        let b = fragment("if size < maxBytes {", 0.1, 0.3, 0.4);
        let other = fragment("if size < maxBytes {", 0.1, 0.5, 0.4);
        assert_eq!(
            merge(&[ax], &[b, other]),
            ["if size <= maxBytes {", "if size < maxBytes {"]
        );
    }

    #[test]
    fn uncertain_positions_never_fuzz_or_consume_ambiguous_candidates() {
        let mut ax = line("AND o.amount >= 99.50", 0.3);
        let b = fragment("AND 0.amount >= 99.50", 0.1, 0.3, 0.4);
        assert_eq!(
            merge(&[ax.clone()], std::slice::from_ref(&b)),
            [ax.text.clone()]
        );
        assert_eq!(merge(&[ax.clone()], &[b.clone(), b.clone()]).len(), 3);
        ax.coverage_safe = false;
        assert_eq!(merge(&[ax.clone()], std::slice::from_ref(&b)).len(), 2);
        ax.rect = None;
        assert_eq!(merge(&[ax], &[b]).len(), 2);
    }
}
