//! Declarative TOML-based per-app OCR parser DSL.
//!
//! Built-in rules live in `parsers/*.toml` and are embedded in the binary.
//! Users can override or add rules by dropping `.toml` files into
//! `~/.config/capy/parsers/` without recompiling Capy.
use crate::bridge::OcrBox;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

const BUILTIN_RULES: &[(&str, &str)] = &[
    ("terminal.toml", include_str!("../parsers/terminal.toml")),
    ("wechat.toml", include_str!("../parsers/wechat.toml")),
    ("feishu.toml", include_str!("../parsers/feishu.toml")),
    ("browser.toml", include_str!("../parsers/browser.toml")),
];

#[derive(Debug, Clone, Deserialize)]
pub struct RegionBox {
    pub x: [f32; 2],
    pub y: [f32; 2],
}

impl RegionBox {
    fn validate(&self, name: &str) -> Result<()> {
        if !(0.0..=1.0).contains(&self.x[0])
            || !(0.0..=1.0).contains(&self.x[1])
            || self.x[0] >= self.x[1]
            || !(0.0..=1.0).contains(&self.y[0])
            || !(0.0..=1.0).contains(&self.y[1])
            || self.y[0] >= self.y[1]
        {
            bail!("Invalid normalized bounds for region '{name}'");
        }
        Ok(())
    }

    pub fn contains_center(&self, b: &OcrBox) -> bool {
        let cx = b.x + b.w * 0.5;
        let cy = b.y + b.h * 0.5;
        cx >= self.x[0] && cx <= self.x[1] && cy >= self.y[0] && cy <= self.y[1]
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RegionsSpec {
    pub header: Option<RegionBox>,
    pub body: Option<RegionBox>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ParseSpec {
    #[serde(default)]
    pub drop_exact: Vec<String>,
    #[serde(default)]
    pub drop_prefixes: Vec<String>,
    #[serde(default)]
    pub keep_keywords: Vec<String>,
    #[serde(default)]
    pub fold_prefixes: Vec<String>,
    #[serde(default = "default_fold_min_run")]
    pub fold_min_run: usize,
    #[serde(default = "default_fold_label")]
    pub fold_label: String,
    pub self_x_min: Option<f32>,
}

fn default_fold_min_run() -> usize {
    3
}

fn default_fold_label() -> String {
    "repetitive lines".into()
}

#[derive(Debug, Clone, Deserialize)]
pub struct FallbackSpec {
    #[serde(default = "default_min_chars")]
    pub min_chars: usize,
}

impl Default for FallbackSpec {
    fn default() -> Self {
        Self {
            min_chars: default_min_chars(),
        }
    }
}

fn default_min_chars() -> usize {
    15
}

#[derive(Debug, Clone, Deserialize)]
pub struct ParserRule {
    pub id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub match_bundles: Vec<String>,
    #[serde(default)]
    pub match_apps: Vec<String>,
    #[serde(default)]
    pub regions: RegionsSpec,
    #[serde(default)]
    pub parse: ParseSpec,
    #[serde(default)]
    pub fallback: FallbackSpec,
}

impl ParserRule {
    pub fn parse_toml(raw: &str) -> Result<Self> {
        let rule: Self = toml::from_str(raw).context("Failed to parse parser DSL TOML")?;
        rule.validate()?;
        Ok(rule)
    }

    fn validate(&self) -> Result<()> {
        if self.id.trim().is_empty() {
            bail!("Parser rule `id` must not be empty");
        }
        if self.match_bundles.is_empty() && self.match_apps.is_empty() {
            bail!(
                "Parser rule '{}' must specify match_bundles or match_apps",
                self.id
            );
        }
        if let Some(ref h) = self.regions.header {
            h.validate("header")?;
        }
        if let Some(ref b) = self.regions.body {
            b.validate("body")?;
        }
        Ok(())
    }

    pub fn matches(&self, bundle_id: &str, app_name: &str) -> bool {
        let bundle = bundle_id.trim();
        let app = app_name.trim();
        (!bundle.is_empty()
            && self
                .match_bundles
                .iter()
                .any(|b| b.eq_ignore_ascii_case(bundle)))
            || (!app.is_empty() && self.match_apps.iter().any(|a| a.eq_ignore_ascii_case(app)))
    }

    fn is_protected_line(&self, line: &str) -> bool {
        if self.parse.keep_keywords.is_empty() {
            return false;
        }
        let lower = line.to_ascii_lowercase();
        self.parse
            .keep_keywords
            .iter()
            .any(|kw| lower.contains(&kw.to_ascii_lowercase()))
    }

    fn is_dropped_line(&self, trimmed: &str) -> bool {
        if trimmed.is_empty() || self.is_protected_line(trimmed) {
            return false;
        }
        self.parse
            .drop_exact
            .iter()
            .any(|exact| exact.eq_ignore_ascii_case(trimmed))
            || self
                .parse
                .drop_prefixes
                .iter()
                .any(|prefix| trimmed.starts_with(prefix.as_str()))
    }

    fn is_foldable_line(&self, trimmed: &str) -> bool {
        if trimmed.is_empty()
            || self.parse.fold_prefixes.is_empty()
            || self.is_protected_line(trimmed)
        {
            return false;
        }
        self.parse
            .fold_prefixes
            .iter()
            .any(|prefix| trimmed.starts_with(prefix.as_str()))
    }

    /// Clean session text according to this rule, falling back to `text` untouched
    /// if the cleaned output drops below `fallback.min_chars`.
    pub fn clean_text(&self, text: &str) -> ParsedText {
        let orig_chars = text.chars().count();
        let lines: Vec<&str> = text.lines().collect();
        let mut kept: Vec<&str> = Vec::with_capacity(lines.len());
        let mut dropped_lines = 0usize;

        for line in lines {
            if self.is_dropped_line(line.trim()) {
                dropped_lines += 1;
            } else {
                kept.push(line);
            }
        }

        let min_run = self.parse.fold_min_run.max(2);
        let mut out: Vec<String> = Vec::with_capacity(kept.len());
        let mut folded_lines = 0usize;
        let mut i = 0;
        while i < kept.len() {
            if self.is_foldable_line(kept[i].trim()) {
                let start = i;
                while i < kept.len() && self.is_foldable_line(kept[i].trim()) {
                    i += 1;
                }
                let run_len = i - start;
                if run_len >= min_run {
                    let omitted = run_len - 2;
                    folded_lines += omitted;
                    out.push(kept[start].to_string());
                    out.push(format!(
                        "[... {omitted} {} omitted ...]",
                        self.parse.fold_label
                    ));
                    out.push(kept[i - 1].to_string());
                } else {
                    for line in &kept[start..i] {
                        out.push((*line).to_string());
                    }
                }
            } else {
                out.push(kept[i].to_string());
                i += 1;
            }
        }

        let cleaned = out.join("\n");
        let cleaned_chars = cleaned.chars().count();
        if orig_chars >= self.fallback.min_chars && cleaned_chars < self.fallback.min_chars {
            return ParsedText {
                rule_id: Some(self.id.clone()),
                kind: self.kind.clone(),
                text: text.to_string(),
                region_cropped: false,
                frames_used: 0,
                dropped_lines: 0,
                folded_lines: 0,
                used_fallback: true,
            };
        }

        ParsedText {
            rule_id: Some(self.id.clone()),
            kind: self.kind.clone(),
            text: cleaned,
            region_cropped: false,
            frames_used: 0,
            dropped_lines,
            folded_lines,
            used_fallback: false,
        }
    }

    /// Crop `OcrBox` items belonging to `region`, ordered top-to-bottom then left-to-right.
    pub fn crop_region_boxes<'a>(
        &self,
        region: &RegionBox,
        boxes: &'a [OcrBox],
    ) -> Vec<&'a OcrBox> {
        let mut hits: Vec<&OcrBox> = boxes
            .iter()
            .filter(|b| {
                b.confidence >= 0.5 && !b.text.trim().is_empty() && region.contains_center(b)
            })
            .collect();
        hits.sort_by(|a, b| {
            let dy = (a.y - b.y).abs();
            if dy < 0.015 {
                a.x.total_cmp(&b.x)
            } else {
                a.y.total_cmp(&b.y)
            }
        });
        hits
    }

    /// Parse a session using spatial `OcrBox` region cropping when frames are available,
    /// falling back cleanly to line-level text cleaning when frames are absent or a
    /// quality guard triggers (too short or missing `required_topic`).
    pub fn clean_session(
        &self,
        raw_text: &str,
        frames_boxes: &[Vec<OcrBox>],
        required_topic: Option<&str>,
    ) -> ParsedText {
        let Some(ref body_region) = self.regions.body else {
            return self.clean_text(raw_text);
        };
        if frames_boxes.is_empty() {
            return self.clean_text(raw_text);
        }

        let mut seen_lines: HashSet<String> = HashSet::new();
        let mut merged_lines: Vec<String> = Vec::new();
        let mut frames_used = 0usize;

        for frame in frames_boxes {
            let cropped = self.crop_region_boxes(body_region, frame);
            if cropped.is_empty() {
                continue;
            }
            frames_used += 1;
            for line in boxes_to_lines(&cropped) {
                let key = line.trim().to_string();
                if !key.is_empty() && seen_lines.insert(key) {
                    merged_lines.push(line);
                }
            }
        }

        if frames_used == 0 || merged_lines.is_empty() {
            return self.clean_text(raw_text);
        }

        let spatial_text = merged_lines.join("\n");
        let mut parsed = self.clean_text(&spatial_text);
        if parsed.used_fallback {
            return self.clean_text(raw_text);
        }

        // Quality guard 1: ensure spatial crop didn't wipe out a substantive session.
        let orig_chars = raw_text.chars().count();
        if orig_chars >= self.fallback.min_chars
            && parsed.text.chars().count() < self.fallback.min_chars
        {
            return self.clean_text(raw_text);
        }

        // Quality guard 2: never drop a required topic keyword that existed in raw_text.
        if let Some(topic) = required_topic.map(str::trim).filter(|t| !t.is_empty()) {
            let needle = topic.to_ascii_lowercase();
            if raw_text.to_ascii_lowercase().contains(&needle)
                && !parsed.text.to_ascii_lowercase().contains(&needle)
            {
                return self.clean_text(raw_text);
            }
        }

        parsed.region_cropped = true;
        parsed.frames_used = frames_used;
        parsed
    }
}

fn boxes_to_lines(sorted_boxes: &[&OcrBox]) -> Vec<String> {
    let mut lines: Vec<(f32, Vec<&OcrBox>)> = Vec::new();
    for b in sorted_boxes {
        if let Some((line_y, group)) = lines.last_mut() {
            if (b.y - *line_y).abs() <= 0.015 {
                group.push(b);
                continue;
            }
        }
        lines.push((b.y, vec![b]));
    }
    lines
        .into_iter()
        .map(|(_, mut group)| {
            group.sort_by(|a, b| a.x.total_cmp(&b.x));
            group
                .into_iter()
                .map(|b| b.text.trim())
                .filter(|t| !t.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|s| !s.is_empty())
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ParsedText {
    pub rule_id: Option<String>,
    pub kind: String,
    pub text: String,
    pub region_cropped: bool,
    pub frames_used: usize,
    pub dropped_lines: usize,
    pub folded_lines: usize,
    pub used_fallback: bool,
}

#[derive(Debug, Clone)]
pub struct ParserRegistry {
    rules: Vec<ParserRule>,
}

impl ParserRegistry {
    pub fn builtin() -> &'static Self {
        static BUILTIN: OnceLock<ParserRegistry> = OnceLock::new();
        BUILTIN.get_or_init(|| {
            let mut rules = Vec::with_capacity(BUILTIN_RULES.len());
            for (name, raw) in BUILTIN_RULES {
                let rule = ParserRule::parse_toml(raw)
                    .unwrap_or_else(|e| panic!("Invalid built-in parser DSL {name}: {e:#}"));
                rules.push(rule);
            }
            Self { rules }
        })
    }

    /// Load built-in rules merged with optional user overrides from `dir/*.toml`.
    /// Invalid user files are ignored so a typo never disrupts recall or capture.
    pub fn load_with_user_dir(dir: &Path) -> Self {
        let mut rules = Self::builtin().rules.clone();
        let Ok(entries) = fs::read_dir(dir) else {
            return Self { rules };
        };
        let mut paths: Vec<_> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("toml"))
            .collect();
        paths.sort();
        for path in paths {
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(rule) = ParserRule::parse_toml(&raw) else {
                continue;
            };
            if let Some(existing) = rules.iter_mut().find(|r| r.id == rule.id) {
                *existing = rule;
            } else {
                rules.push(rule);
            }
        }
        Self { rules }
    }

    pub fn rules(&self) -> &[ParserRule] {
        &self.rules
    }

    pub fn match_rule(&self, bundle_id: &str, app_name: &str) -> Option<&ParserRule> {
        self.rules.iter().find(|r| r.matches(bundle_id, app_name))
    }

    pub fn clean_text(&self, bundle_id: &str, app_name: &str, text: &str) -> ParsedText {
        if let Some(rule) = self.match_rule(bundle_id, app_name) {
            return rule.clean_text(text);
        }
        ParsedText {
            rule_id: None,
            kind: String::new(),
            text: text.to_string(),
            region_cropped: false,
            frames_used: 0,
            dropped_lines: 0,
            folded_lines: 0,
            used_fallback: false,
        }
    }

    pub fn clean_session(
        &self,
        bundle_id: &str,
        app_name: &str,
        raw_text: &str,
        frames_boxes: &[Vec<OcrBox>],
        required_topic: Option<&str>,
    ) -> ParsedText {
        if let Some(rule) = self.match_rule(bundle_id, app_name) {
            return rule.clean_session(raw_text, frames_boxes, required_topic);
        }
        ParsedText {
            rule_id: None,
            kind: String::new(),
            text: raw_text.to_string(),
            region_cropped: false,
            frames_used: 0,
            dropped_lines: 0,
            folded_lines: 0,
            used_fallback: false,
        }
    }
}

/// Process-wide DSL registry (built-in rules merged with `~/.config/capy/parsers/*.toml`).
pub fn default_registry() -> &'static ParserRegistry {
    static REGISTRY: OnceLock<ParserRegistry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        dirs::home_dir()
            .map(|h| ParserRegistry::load_with_user_dir(&h.join(".config/capy/parsers")))
            .unwrap_or_else(|| ParserRegistry::builtin().clone())
    })
}

/// Clean an excerpt for `resume_context` using the default DSL registry.
pub fn clean_for_resume(bundle_id: &str, app_name: &str, text: &str) -> String {
    default_registry()
        .clean_text(bundle_id, app_name, text)
        .text
}

/// Clean a session for `resume_context` using spatial `OcrBox` frames when available,
/// bounded so a truncated excerpt never expands beyond `max_chars`.
pub fn clean_session_for_resume(
    bundle_id: &str,
    app_name: &str,
    raw_text: &str,
    frames_boxes: &[Vec<OcrBox>],
    required_topic: Option<&str>,
    max_chars: Option<usize>,
) -> String {
    let parsed = default_registry().clean_session(
        bundle_id,
        app_name,
        raw_text,
        frames_boxes,
        required_topic,
    );
    // Cropping can reconstruct text from raw OCR boxes. Redact before a
    // character limit can remove the prefix needed to recognize a secret.
    let text = crate::redact::redact_secrets(&parsed.text);
    if let Some(limit) = max_chars {
        let count = text.chars().count();
        if count > limit {
            let skip = count - limit;
            let tail: String = text.chars().skip(skip).collect();
            return format!("...(truncated)...\n{tail}");
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_rules_parse_and_match_expected_apps() {
        let reg = ParserRegistry::builtin();
        assert_eq!(reg.rules().len(), 4);
        assert_eq!(
            reg.match_rule("com.apple.Terminal", "Terminal").unwrap().id,
            "terminal"
        );
        assert_eq!(
            reg.match_rule("com.tencent.xinWeChat", "微信").unwrap().id,
            "wechat"
        );
        assert_eq!(
            reg.match_rule("com.bytedance.feishu", "飞书").unwrap().id,
            "feishu"
        );
        assert_eq!(
            reg.match_rule("com.google.Chrome", "Google Chrome")
                .unwrap()
                .id,
            "browser"
        );
    }

    #[test]
    fn terminal_dsl_folds_build_runs_without_hiding_errors() {
        let reg = ParserRegistry::builtin();
        let raw = "\
$ cargo build
   Compiling serde v1.0.200
   Compiling anyhow v1.0.86
   Compiling rusqlite v0.32.0
   Compiling capy v0.4.8
error[E0308]: mismatched types
   Compiling unrelated v0.1.0
   Compiling second v0.1.0
Finished";
        let res = reg.clean_text("com.apple.Terminal", "Terminal", raw);
        assert_eq!(res.rule_id.as_deref(), Some("terminal"));
        assert_eq!(res.folded_lines, 2);
        assert!(!res.used_fallback);
        assert!(res.text.contains("Compiling serde v1.0.200"));
        assert!(res
            .text
            .contains("[... 2 build/progress lines omitted ...]"));
        assert!(res.text.contains("Compiling capy v0.4.8"));
        assert!(res.text.contains("error[E0308]: mismatched types"));
        assert!(res.text.contains("Compiling unrelated v0.1.0"));
        assert!(res.text.contains("Compiling second v0.1.0"));
    }

    #[test]
    fn wechat_dsl_drops_chrome_and_falls_back_when_too_short() {
        let reg = ParserRegistry::builtin();
        let raw = "搜索\n聊天\n通讯录\n产品群\n运费规则改为满 99 元包邮，否则收 6 元\n按 Enter 发送\n发送";
        let res = reg.clean_text("com.tencent.xinWeChat", "微信", raw);
        assert_eq!(res.rule_id.as_deref(), Some("wechat"));
        assert!(!res.used_fallback);
        assert!(!res.text.contains("通讯录"));
        assert!(!res.text.contains("按 Enter 发送"));
        assert!(res.text.contains("运费规则改为满 99 元包邮"));

        // If everything would be stripped below fallback.min_chars, preserve original text.
        let only_chrome = "搜索\n聊天\n通讯录\n收藏\n朋友圈\n小程序面板\n语音聊天\n视频聊天";
        let fb = reg.clean_text("com.tencent.xinWeChat", "微信", only_chrome);
        assert!(fb.used_fallback);
        assert_eq!(fb.text, only_chrome);
    }

    #[test]
    fn spatial_region_crop_isolates_chat_body_from_sidebar() {
        let reg = ParserRegistry::builtin();
        let wechat = reg.match_rule("", "WeChat").unwrap();
        let body = wechat.regions.body.as_ref().unwrap();
        let boxes = vec![
            OcrBox {
                text: "未读群聊".into(),
                x: 0.08,
                y: 0.25,
                w: 0.12,
                h: 0.03,
                confidence: 0.9,
            },
            OcrBox {
                text: "确认周四下午 4 点交月报".into(),
                x: 0.40,
                y: 0.35,
                w: 0.30,
                h: 0.03,
                confidence: 0.95,
            },
        ];
        let cropped = wechat.crop_region_boxes(body, &boxes);
        assert_eq!(cropped.len(), 1);
        assert_eq!(cropped[0].text, "确认周四下午 4 点交月报");
    }

    #[test]
    fn user_dir_override_replaces_builtin_rule_by_id() {
        let dir = std::env::temp_dir().join(format!("capy-dsl-override-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("custom.toml"),
            r#"
id = "browser"
kind = "browser"
match_apps = ["Google Chrome"]
[parse]
drop_exact = ["CustomBanner"]
[fallback]
min_chars = 5
"#,
        )
        .unwrap();
        let reg = ParserRegistry::load_with_user_dir(&dir);
        let res = reg.clean_text("", "Google Chrome", "CustomBanner\nReal article content");
        assert!(!res.text.contains("CustomBanner"));
        assert!(res.text.contains("Real article content"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resume_redacts_reconstructed_ocr_before_truncation() {
        let frames = [vec![OcrBox {
            text: "Connection details postgres://demo:example@db.example/test".into(),
            x: 0.25,
            y: 0.4,
            w: 0.5,
            h: 0.04,
            confidence: 0.95,
        }]];
        for limit in [None, Some(24)] {
            let result = clean_session_for_resume(
                "com.apple.Safari",
                "Safari",
                "Previously redacted session",
                &frames,
                None,
                limit,
            );
            assert!(result.contains(crate::redact::REDACTED_SECRET));
            assert!(!result.contains("example@"));
        }
    }

    #[test]
    fn clean_session_crops_frames_dedups_and_honors_topic_guard() {
        let reg = ParserRegistry::builtin();
        let raw =
            "左侧未读群聊\n张三: 晚上吃啥\n运费规则改为满 99 元包邮\n否则收 6 元\n按 Enter 发送";
        let frame1 = vec![
            OcrBox {
                text: "左侧未读群聊".into(),
                x: 0.05,
                y: 0.20,
                w: 0.15,
                h: 0.03,
                confidence: 0.95,
            },
            OcrBox {
                text: "运费规则改为满 99 元包邮".into(),
                x: 0.35,
                y: 0.30,
                w: 0.40,
                h: 0.03,
                confidence: 0.95,
            },
            OcrBox {
                text: "按 Enter 发送".into(),
                x: 0.40,
                y: 0.90,
                w: 0.20,
                h: 0.03,
                confidence: 0.95,
            },
        ];
        let frame2 = vec![
            frame1[1].clone(),
            OcrBox {
                text: "否则收 6 元，立即生效".into(),
                x: 0.35,
                y: 0.42,
                w: 0.35,
                h: 0.03,
                confidence: 0.95,
            },
        ];
        let parsed = reg.clean_session(
            "com.tencent.xinWeChat",
            "微信",
            raw,
            &[frame1.clone(), frame2.clone()],
            Some("运费规则"),
        );
        assert!(parsed.region_cropped);
        assert_eq!(parsed.frames_used, 2);
        assert!(!parsed.text.contains("左侧未读群聊"));
        assert!(!parsed.text.contains("按 Enter 发送"));
        assert_eq!(
            parsed.text.matches("运费规则改为满 99 元包邮").count(),
            1,
            "duplicate lines across frames should be deduplicated"
        );
        assert!(parsed.text.contains("否则收 6 元，立即生效"));

        // Quality guard: if required_topic only exists outside the cropped body, fall back safely.
        let guarded = reg.clean_session(
            "com.tencent.xinWeChat",
            "微信",
            raw,
            &[frame1, frame2],
            Some("张三"),
        );
        assert!(!guarded.region_cropped);
        assert!(guarded.text.contains("张三"));
    }
}
