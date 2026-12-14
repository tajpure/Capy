mod menu;
mod palette;
use clap::builder::styling::Style;
pub use palette::clap_styles;
use palette::PALETTE;
mod report;
pub use report::Report;
mod terminal;
pub use terminal::terminal_columns;
use terminal::{clip, read_menu_byte, terminal_rows, RawTerminalGuard};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
mod navigation;
pub use navigation::{HistoryRow, HomeState, MenuSession};

use anyhow::Result;
use std::env;
use std::io::{self, IsTerminal, Write};
use std::path::Path;

pub const SLOGAN: &str = "Sync the context you see to your AI.";

/// Terminal styling with automatic TTY / `NO_COLOR` / `CLICOLOR_FORCE` detection.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub color: bool,
}

/// 15×14 pixel-art Capy logo derived from `assets/logo.png` (rendered as 7 terminal rows
/// using Unicode half-block characters `▀` / `▄` / `█` with 24-bit truecolor).
///
/// Palette keys:
/// - `.` transparent
/// - `L` leaf green       (`#6f8d71`)
/// - `Y` yuzu yellow      (`#f4c634`)
/// - `O` yuzu shade       (`#e8aa26`)
/// - `D` dark brown/ear   (`#a3583b`)
/// - `B` main brown head  (`#c56e4c`)
/// - `E` charcoal feature (`#232226`)
/// - `C` cream snout      (`#f5e7cd`)
const CAPY_LOGO_PIXELS: [&str; 14] = [
    ".......LL......",
    "......YYY......",
    ".....YYYYY.....",
    ".DD...OOO...DD.",
    ".DDBBBDDDBBBDD.",
    "..BBBBBBBBBBB..",
    "..BEEBBDBBEEB..",
    ".BBBBDDDDDBBBB.",
    ".BBBBCCCCCBBBB.",
    "BBBBCECCCECBBBB",
    "BBBBCCCECCCBBBB",
    ".BBBCCEEECCBBB.",
    "..BBBCCCCCBBB..",
    "....BBBBBBB....",
];

// The logo and the numbered command labels occupy the same left column.
const MENU_INSET: &str = "  ";
const MENU_TEXT_COL: usize = MENU_INSET.len() + CAPY_LOGO_PIXELS[0].len() + 2;

fn logo_pixel_rgb(ch: u8) -> Option<(u8, u8, u8)> {
    match ch {
        b'L' => Some((111, 141, 113)),
        b'Y' => Some((244, 198, 52)),
        b'O' => Some((232, 170, 38)),
        b'D' => Some((163, 88, 59)),
        b'B' => Some((197, 110, 76)),
        b'E' => Some((35, 34, 38)),
        b'C' => Some((245, 231, 205)),
        _ => None,
    }
}

impl Theme {
    pub fn detect() -> Self {
        if env::var_os("NO_COLOR").is_some() {
            return Self { color: false };
        }
        if let Ok(v) = env::var("CLICOLOR_FORCE") {
            if v != "0" && !v.is_empty() {
                return Self { color: true };
            }
        }
        if let Ok(v) = env::var("CLICOLOR") {
            if v == "0" {
                return Self { color: false };
            }
        }
        Self {
            color: std::io::stdout().is_terminal(),
        }
    }

    pub fn plain() -> Self {
        Self { color: false }
    }

    fn paint(&self, style: Style, text: &str) -> String {
        if self.color {
            format!("{style}{text}{style:#}")
        } else {
            text.to_string()
        }
    }

    pub fn bold(&self, text: &str) -> String {
        self.paint(Style::new().bold(), text)
    }

    pub fn dim(&self, text: &str) -> String {
        self.paint(PALETTE.secondary, text)
    }

    pub fn accent(&self, text: &str) -> String {
        self.paint(PALETTE.accent, text)
    }

    pub fn accent_bold(&self, text: &str) -> String {
        self.paint(PALETTE.accent.bold(), text)
    }

    pub fn green(&self, text: &str) -> String {
        self.paint(PALETTE.success, text)
    }

    pub fn green_bold(&self, text: &str) -> String {
        self.paint(PALETTE.success.bold(), text)
    }

    pub fn amber(&self, text: &str) -> String {
        self.paint(PALETTE.warning, text)
    }

    pub fn red(&self, text: &str) -> String {
        self.paint(PALETTE.error, text)
    }

    pub fn red_bold(&self, text: &str) -> String {
        self.paint(PALETTE.error.bold(), text)
    }

    pub fn cyan(&self, text: &str) -> String {
        self.paint(PALETTE.link, text)
    }

    /// Highlight case-insensitive matches while preserving the surrounding style.
    pub fn highlight_matches(&self, text: &str, query: &str) -> String {
        self.highlight_with(text, query, str::to_owned)
    }

    /// Preserve a caller-supplied ANSI style outside the matching spans.
    pub fn highlight_matches_with_base(
        &self,
        text: &str,
        query: &str,
        base_ansi: Option<&str>,
    ) -> String {
        self.highlight_with(text, query, |part| match base_ansi {
            Some(code) => format!("\x1b[{code}m{part}\x1b[0m"),
            None => part.to_owned(),
        })
    }

    /// Apply a theme style to non-matching spans, including those after a reset.
    pub fn highlight_with(&self, text: &str, query: &str, base: impl Fn(&str) -> String) -> String {
        if !self.color {
            return text.to_owned();
        }
        let spans = find_highlight_char_spans(text, query);
        if spans.is_empty() {
            return base(text);
        }

        let mut chars = text.chars();
        let mut out = String::with_capacity(text.len() + spans.len() * 40);
        let mut pos = 0;
        for (start, end) in spans {
            if start > pos {
                out.push_str(&base(&chars.by_ref().take(start - pos).collect::<String>()));
            }
            let matched: String = chars.by_ref().take(end - start).collect();
            out.push_str(&self.paint(PALETTE.highlight, &matched));
            pos = end;
        }
        if !chars.as_str().is_empty() {
            out.push_str(&base(chars.as_str()));
        }
        out
    }

    /// Subtle middle-dot separator (`·`) used throughout macOS UI copy.
    pub fn dot_sep(&self) -> String {
        self.dim(" · ")
    }

    /// Crisp hairline divider.
    pub fn rule(&self, width: usize) -> String {
        self.dim(&"─".repeat(width))
    }

    /// Top-level command header: bold title, dim subtitle, subtle hairline.
    pub fn print_header(&self, title: &str, subtitle: &str) {
        if subtitle.is_empty() {
            println!("{}", self.bold(title));
        } else {
            println!("{}  {}", self.bold(title), self.dim(subtitle));
        }
        println!("{}", self.rule(58));
    }

    /// Render the 7-row Capy pixel-block logo using Unicode half-blocks (`▀` / `▄` / `█`)
    /// with 24-bit truecolor ANSI escapes matching `assets/logo.png`.
    ///
    /// Returns an empty `Vec` when color output is disabled (piped / `NO_COLOR`).
    pub fn render_logo_lines(&self) -> Vec<String> {
        self.render_logo(palette::supports_truecolor())
    }

    /// Falls back to xterm-256 colors when `truecolor` is false (e.g. macOS Terminal.app).
    fn render_logo(&self, truecolor: bool) -> Vec<String> {
        if !self.color {
            return Vec::new();
        }
        let fg = |r: u8, g: u8, b: u8| -> String {
            if truecolor {
                format!("38;2;{r};{g};{b}")
            } else {
                format!("38;5;{}", palette::rgb_to_ansi256(r, g, b))
            }
        };
        let bg = |r: u8, g: u8, b: u8| -> String {
            if truecolor {
                format!("48;2;{r};{g};{b}")
            } else {
                format!("48;5;{}", palette::rgb_to_ansi256(r, g, b))
            }
        };
        let mut lines = Vec::with_capacity(CAPY_LOGO_PIXELS.len() / 2);
        for pair in CAPY_LOGO_PIXELS.as_chunks::<2>().0 {
            let top = pair[0].as_bytes();
            let bot = pair[1].as_bytes();
            let mut row = String::with_capacity(256);
            let mut styled = false;
            for (&t, &b) in top.iter().zip(bot.iter()) {
                match (logo_pixel_rgb(t), logo_pixel_rgb(b)) {
                    (None, None) => {
                        if styled {
                            row.push_str("\x1b[0m");
                            styled = false;
                        }
                        row.push(' ');
                    }
                    (Some((r, g, b)), None) => {
                        if styled {
                            row.push_str("\x1b[0m");
                        }
                        row.push_str(&format!("\x1b[{}m▀", fg(r, g, b)));
                        styled = true;
                    }
                    (None, Some((r, g, b))) => {
                        if styled {
                            row.push_str("\x1b[0m");
                        }
                        row.push_str(&format!("\x1b[{}m▄", fg(r, g, b)));
                        styled = true;
                    }
                    (Some((tr, tg, tb)), Some((br, bgn, bb))) if (tr, tg, tb) == (br, bgn, bb) => {
                        if styled {
                            row.push_str("\x1b[0m");
                        }
                        row.push_str(&format!("\x1b[{}m█", fg(tr, tg, tb)));
                        styled = true;
                    }
                    (Some((tr, tg, tb)), Some((br, bgn, bb))) => {
                        row.push_str(&format!("\x1b[{};{}m▀", fg(tr, tg, tb), bg(br, bgn, bb)));
                        styled = true;
                    }
                }
            }
            if styled {
                row.push_str("\x1b[0m");
            }
            lines.push(row);
        }
        lines
    }

    fn render_menu_header(&self, running_pid: Option<i32>, cols: usize, rows: usize) -> String {
        let daemon = match running_pid {
            Some(pid) if cols >= 36 => format!(
                "{}  {}{}{}",
                self.bold("Daemon"),
                self.badge_running(),
                self.dot_sep(),
                self.dim(&format!("PID {pid}"))
            ),
            Some(_) => format!("{}  {}", self.bold("Daemon"), self.badge_running()),
            None => format!("{}  {}", self.bold("Daemon"), self.badge_stopped()),
        };
        self.brand_header(&daemon, cols, rows)
    }

    fn brand_header(&self, status: &str, cols: usize, rows: usize) -> String {
        let title = format!(
            "{}  {}",
            self.bold("Capy"),
            self.dim(concat!("v", env!("CARGO_PKG_VERSION")))
        );
        let subtitle = SLOGAN;
        // Leave room for the nine commands, shortcuts and the final cursor line.
        let header_width = subtitle
            .len()
            .max("Daemon  ● Running · PID 99999".chars().count());
        if self.color && cols > MENU_TEXT_COL + header_width && rows >= 20 {
            let mut lines = self.render_logo_lines();
            for (idx, row) in lines.iter_mut().enumerate() {
                row.insert_str(0, MENU_INSET);
                match idx {
                    1 => row.push_str(&format!("  {title}")),
                    2 => row.push_str(&format!("  {}", self.dim(subtitle))),
                    4 => row.push_str(&format!("  {status}")),
                    _ => {}
                }
            }
            lines.join("\n")
        } else if cols <= MENU_INSET.len() + subtitle.len() || rows < 15 {
            format!("{MENU_INSET}{title}\n{MENU_INSET}{status}")
        } else {
            format!(
                "{MENU_INSET}{title}\n{MENU_INSET}{}\n{MENU_INSET}{status}",
                self.dim(subtitle)
            )
        }
    }

    /// Section heading (grouped list style, matching macOS System Settings).
    pub fn print_section(&self, title: &str) {
        println!("\n{}", self.bold(title));
    }

    /// Section heading with a right-aligned or trailing summary metric.
    pub fn print_section_with_meta(&self, title: &str, meta: &str) {
        println!("\n{}  {}", self.bold(title), self.dim(meta));
    }

    /// Aligned key-value row with a dim label and primary value.
    pub fn print_kv(&self, label: &str, value: &str) {
        println!("{}", self.kv_line(label, value));
    }

    fn kv_line(&self, label: &str, value: &str) -> String {
        format!("  {} {}", self.dim(&format!("{label:<18}")), value)
    }

    pub fn badge_running(&self) -> String {
        format!("{} {}", self.green("●"), self.green_bold("Running"))
    }

    pub fn badge_stopped(&self) -> String {
        format!("{} {}", self.dim("○"), self.dim("Stopped"))
    }

    pub fn check_ok(&self, label: &str) -> String {
        format!("{} {}", self.green("✓"), label)
    }

    pub fn check_warn(&self, label: &str) -> String {
        format!("{} {}", self.amber("!"), self.amber(label))
    }

    pub fn check_muted(&self, label: &str) -> String {
        format!("{} {}", self.dim("○"), self.dim(label))
    }

    /// Render a macOS Storage Settings-inspired segmented bar (`━` blocks).
    pub fn render_storage_bar(
        &self,
        total_bytes: u64,
        visual_bytes: u64,
        db_total_bytes: u64,
        other_and_log_bytes: u64,
        width: usize,
    ) -> String {
        if total_bytes == 0 || width == 0 {
            return self.dim(&"─".repeat(width));
        }
        let segments = [
            (visual_bytes, PALETTE.accent, '█'),
            (db_total_bytes, PALETTE.success, '▓'),
            (other_and_log_bytes, PALETTE.secondary, '░'),
        ];

        let mut counts = [0usize; 3];
        let mut used = 0usize;
        for (i, (bytes, _, _)) in segments.iter().enumerate() {
            if *bytes > 0 {
                let raw = ((*bytes as f64 / total_bytes as f64) * width as f64).round() as usize;
                let c = raw.max(1).min(width.saturating_sub(used));
                counts[i] = c;
                used += c;
            }
        }
        // Adjust rounding so the bar fills `width` cleanly when non-empty
        if used < width {
            if let Some((max_i, _)) = segments
                .iter()
                .enumerate()
                .max_by_key(|(_, (bytes, _, _))| *bytes)
            {
                counts[max_i] += width - used;
            }
        }

        let mut out = String::new();
        for ((_, style, plain), count) in segments.into_iter().zip(counts) {
            if count == 0 {
                continue;
            }
            if self.color {
                out.push_str(&self.paint(style, &"━".repeat(count)));
            } else {
                out.extend(std::iter::repeat_n(plain, count));
            }
        }
        out
    }
}

/// Format an integer with thousands separators (e.g. `12345` -> `"12,345"`).
pub fn fmt_int(n: impl Into<i64>) -> String {
    let val: i64 = n.into();
    let neg = val < 0;
    let digits = val.unsigned_abs().to_string();
    let bytes = digits.as_bytes();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if neg {
        out.push('-');
    }
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

/// Shorten paths inside `$HOME` to `~/...` for clean macOS presentation.
pub fn shorten_home(path: &Path) -> String {
    if let Some(home) = dirs::home_dir() {
        if let Ok(rel) = path.strip_prefix(&home) {
            if rel.as_os_str().is_empty() {
                return "~".to_string();
            }
            return format!("~/{}", rel.display());
        }
    }
    path.display().to_string()
}

pub fn human_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{} B", bytes)
    }
}

pub fn human_duration_secs(secs: f64) -> String {
    if !secs.is_finite() || secs <= 0.0 {
        return "0.0s".to_string();
    }
    if secs < 60.0 {
        return format!("{:.1}s", secs);
    }
    let total = secs.round() as u64;
    let days = total / 86_400;
    let hours = (total % 86_400) / 3600;
    let mins = (total % 3600) / 60;
    let rem_secs = total % 60;
    if days > 0 {
        format!("{}d {}h {}m", days, hours, mins)
    } else if hours > 0 {
        format!("{}h {}m", hours, mins)
    } else {
        format!("{}m {}s", mins, rem_secs)
    }
}

#[derive(Debug, Clone)]
pub struct MultiSelectItem {
    pub label: String,
    pub detail: String,
    pub detected: bool,
    pub selected: bool,
}

#[derive(Debug, Clone)]
pub struct ClientPickerItem {
    pub label: String,
    pub status: String,
    pub config_path: String,
    pub detected: bool,
    pub initially_selected: bool,
    pub selected: bool,
}

#[derive(Debug, Clone)]
pub struct CommandMenuItem {
    pub id: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub short_description: &'static str,
}

#[derive(Debug, Clone)]
pub struct SelectMenuItem {
    pub id: &'static str,
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandMenuAction {
    Select(&'static str),
    Refresh(&'static str),
    Help,
    Version,
    Quit,
}

/// Find merged, non-overlapping character index ranges `[start, end)` in `text`
/// that match any term from `query` (case-insensitive, Unicode-safe).
fn find_highlight_char_spans(text: &str, query: &str) -> Vec<(usize, usize)> {
    let trimmed = query.trim();
    if trimmed.is_empty() || text.is_empty() {
        return Vec::new();
    }

    let mut terms: Vec<Vec<char>> = Vec::new();
    let full_lower: Vec<char> = trimmed.chars().flat_map(|c| c.to_lowercase()).collect();
    if !full_lower.is_empty() {
        terms.push(full_lower);
    }
    for tok in
        trimmed.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | '，' | '、'))
    {
        let t = tok.trim();
        if t.is_empty() {
            continue;
        }
        let lower: Vec<char> = t.chars().flat_map(|c| c.to_lowercase()).collect();
        if !lower.is_empty() && !terms.contains(&lower) {
            terms.push(lower);
        }
    }
    terms.sort_by_key(|term| std::cmp::Reverse(term.len()));

    // Map each lowercased char back to its original char index in `text`
    let mut lower_chars: Vec<char> = Vec::new();
    let mut orig_idx: Vec<usize> = Vec::new();
    for (ci, ch) in text.chars().enumerate() {
        for lc in ch.to_lowercase() {
            lower_chars.push(lc);
            orig_idx.push(ci);
        }
    }
    if lower_chars.is_empty() {
        return Vec::new();
    }

    let mut raw_spans: Vec<(usize, usize)> = Vec::new();
    for term in &terms {
        let tlen = term.len();
        if tlen == 0 || tlen > lower_chars.len() {
            continue;
        }
        let mut i = 0;
        while i + tlen <= lower_chars.len() {
            if lower_chars[i..i + tlen] == term[..] {
                let start = orig_idx[i];
                let end = orig_idx[i + tlen - 1] + 1;
                raw_spans.push((start, end));
                i += tlen;
            } else {
                i += 1;
            }
        }
    }

    if raw_spans.is_empty() {
        return Vec::new();
    }
    raw_spans.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(raw_spans.len());
    for (s, e) in raw_spans {
        if let Some(last) = merged.last_mut() {
            if s <= last.1 {
                if e > last.1 {
                    last.1 = e;
                }
                continue;
            }
        }
        merged.push((s, e));
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_menu_keys_preserve_search_text() {
        use std::os::{fd::AsRawFd, unix::net::UnixStream};
        let (input, mut output) = UnixStream::pair().unwrap();
        output
            .write_all(b"jkq\x1b[A\x1b[1;2B\x1b[5~\x1b[6~\x1b")
            .unwrap();
        for b in b"jkq\x10\x0e\x02\x06\x1b" {
            assert_eq!(read_menu_byte(input.as_raw_fd()).unwrap(), Some(*b));
        }
        assert_eq!(clip("中文菜单", 5), "中文…");
    }

    #[test]
    fn test_fmt_int() {
        assert_eq!(fmt_int(0), "0");
        assert_eq!(fmt_int(42), "42");
        assert_eq!(fmt_int(1200), "1,200");
        assert_eq!(fmt_int(1_234_567), "1,234,567");
        assert_eq!(fmt_int(-9876), "-9,876");
    }

    #[test]
    fn test_human_bytes_and_duration() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(1536), "1.5 KB");
        assert_eq!(human_bytes(2 * 1024 * 1024), "2.00 MB");
        assert_eq!(human_duration_secs(4.25), "4.2s");
        assert_eq!(human_duration_secs(125.0), "2m 5s");
        assert_eq!(human_duration_secs(3720.0), "1h 2m");
    }

    #[test]
    fn test_storage_bar_plain_width() {
        let t = Theme::plain();
        let bar = t.render_storage_bar(100, 70, 20, 10, 20);
        assert_eq!(bar.chars().count(), 20);
    }

    #[test]
    fn test_capy_logo_color_and_plain_fallback() {
        let color_theme = Theme { color: true };
        let logo_lines = color_theme.render_logo(true);
        assert_eq!(logo_lines.len(), 7);
        assert!(logo_lines.iter().any(|l| l.contains("\x1b[38;2;")));
        let fallback = color_theme.render_logo(false);
        assert_eq!(fallback.len(), 7);
        assert!(fallback.iter().all(|l| !l.contains(";2;")));
        assert!(fallback.iter().any(|l| l.contains("38;5;")));
        // Brown head and cream snout must map to warm tones, not gray.
        assert!((16..=231).contains(&palette::rgb_to_ansi256(197, 110, 76)));
        assert!((16..=231).contains(&palette::rgb_to_ansi256(245, 231, 205)));
        assert!(logo_lines
            .iter()
            .any(|l| l.contains('▀') || l.contains('▄') || l.contains('█')));

        assert!(Theme::plain().render_logo_lines().is_empty());
    }

    #[test]
    fn menu_header_aligns_with_descriptions() {
        let theme = Theme { color: true };
        for pid in [None, Some(12345)] {
            let header = theme.render_menu_header(pid, 80, 24);
            // Ignore SGR styles when measuring visible columns.
            let mut escape = false;
            let text: String = header
                .chars()
                .filter(|&c| {
                    if c == '\x1b' {
                        escape = true;
                    }
                    let visible = !escape;
                    if c == 'm' {
                        escape = false;
                    }
                    visible
                })
                .collect();
            assert_eq!(text.lines().count(), 7);
            for label in ["Capy", SLOGAN, "Daemon"] {
                let line = text.lines().find(|l| l.contains(label)).unwrap();
                let (prefix, _) = line.split_once(label).unwrap();
                assert_eq!(prefix.chars().count(), MENU_TEXT_COL);
            }
            assert_eq!(text.matches(env!("CARGO_PKG_VERSION")).count(), 1);
            if pid.is_some() {
                assert!(text.contains("Daemon  ● Running · PID 12345"));
            } else {
                assert!(text.contains("Daemon  ○ Stopped"));
                assert!(!text.contains("PID"));
            }
        }
    }

    #[test]
    fn menu_header_fits_compact_terminals() {
        let theme = Theme { color: true };
        for (cols, rows) in [(40, 24), (80, 16), (32, 14)] {
            let header = theme.render_menu_header(Some(12345), cols, rows);
            assert!(header.lines().count() <= 3);
            assert!(!header.contains(['▀', '▄', '█']));
            assert!(header.contains("Running"));
        }
        let plain = Theme::plain().render_menu_header(None, 80, 24);
        assert!(!plain.contains('\x1b'));
        assert!(plain.starts_with("  Capy  v"));
        assert!(plain.ends_with("  Daemon  ○ Stopped"));
    }

    #[test]
    fn test_highlight_matches_ascii_cjk_and_plain() {
        let color = Theme { color: true };
        let plain = Theme::plain();

        let h1 = color.highlight_matches("Deep clean with Mole and MOLE!", "mole");
        assert!(h1.contains(&color.paint(PALETTE.highlight, "Mole")));
        assert!(h1.contains(&color.paint(PALETTE.highlight, "MOLE")));

        let h2 = color.highlight_matches("正在进行网关重构与重试中间件评审", "网关 中间件");
        assert!(h2.contains(&color.paint(PALETTE.highlight, "网关")));
        assert!(h2.contains(&color.paint(PALETTE.highlight, "中间件")));

        let url = color.highlight_with("a/网关/b", "网关", |part| color.cyan(part));
        assert_eq!(
            url,
            format!(
                "{}{}{}",
                color.cyan("a/"),
                color.paint(PALETTE.highlight, "网关"),
                color.cyan("/b")
            )
        );

        let p = plain.highlight_matches("Deep clean with Mole", "mole");
        assert_eq!(p, "Deep clean with Mole");
    }
}
