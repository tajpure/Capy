//! Share the same report content between normal CLI output and the menu pager.
use super::{MenuSession, Theme};

pub struct Report {
    pub theme: Theme,
    pub lines: Vec<String>,
}

impl Report {
    pub fn new(title: &str, subtitle: &str) -> Self {
        let theme = if MenuSession::active() {
            // The pager wraps by cell width and sanitizes all control sequences.
            Theme::plain()
        } else {
            let ui = Theme::detect();
            ui.print_header(title, subtitle);
            ui
        };
        Self {
            theme,
            lines: Vec::new(),
        }
    }

    pub fn line(&mut self, text: impl Into<String>) {
        self.lines.push(text.into());
    }

    pub fn kv(&mut self, name: &str, value: &str) {
        self.line(self.theme.kv_line(name, value));
    }

    pub fn section(&mut self, title: &str) {
        self.line(format!("\n{}", self.theme.bold(title)));
    }

    pub fn section_with_meta(&mut self, title: &str, meta: &str) {
        self.line(format!(
            "\n{}  {}",
            self.theme.bold(title),
            self.theme.dim(meta)
        ));
    }

    pub fn sub_kv(&mut self, dot: &str, label: &str, value: &str, detail: &str) {
        let mut row = format!(
            "  {} {} {}",
            dot,
            self.theme.dim(&format!("{label:<16}")),
            self.theme.bold(&format!("{value:<10}"))
        );
        if !detail.is_empty() {
            row.push_str(&format!("  {}", self.theme.dim(detail)));
        }
        self.line(row);
    }

    pub fn display(self, label: &str) -> anyhow::Result<()> {
        let body = self.lines.join("\n");
        if MenuSession::active() {
            Theme::detect().read_history(label, &body, "")
        } else {
            println!("{body}");
            Ok(())
        }
    }
}
