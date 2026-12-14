//! Shared query interpretation and match explanations for Resume and the Home menu.
use anyhow::Result;
use capy::db::{extract_snippet, CapyDb, ResumeBundle, SessionRecord};

pub(super) struct Preview {
    pub id: i64,
    pub time: i64,
    pub app: String,
    pub title: String,
    pub field: &'static str,
    pub excerpt: String,
    pub detail: Option<String>,
}

fn recent_lines(lines: &[&str], limit: usize) -> String {
    let joined = lines[lines.len().saturating_sub(4)..].join("\n");
    let start = joined
        .char_indices()
        .rev()
        .nth(limit.saturating_sub(1))
        .map_or(0, |(i, _)| i);
    joined[start..].trim().to_owned()
}

pub(super) struct ResumeQuery<'a> {
    app: Option<&'a str>,
    topic: &'a str,
}

impl<'a> ResumeQuery<'a> {
    pub fn resolve(
        db: &CapyDb,
        input: &'a str,
        from: Option<&'a str>,
        force_topic: bool,
        days: u32,
        now: i64,
    ) -> Result<Self> {
        let input = input.trim();
        // An explicit source makes the entire positional argument a literal topic.
        if from.is_some() || force_topic {
            return Ok(Self {
                app: from,
                topic: input,
            });
        }
        if let Some(app) = input.strip_prefix('@') {
            return Ok(Self {
                app: Some(app.trim()),
                topic: "",
            });
        }
        if let Some(topic) = input.strip_prefix('?') {
            return Ok(Self {
                app: None,
                topic: topic.trim(),
            });
        }
        if db.is_resume_app(input, days, now)? {
            return Ok(Self {
                app: Some(input),
                topic: "",
            });
        }
        Ok(Self {
            app: None,
            topic: input,
        })
    }

    pub fn fetch(
        &self,
        db: &CapyDb,
        days: u32,
        window: Option<u32>,
        now: i64,
    ) -> Result<ResumeBundle> {
        match self.app {
            Some(app) => db.resume_from(app, self.topic, days, window, now),
            None if self.topic.is_empty() => {
                db.resume_recent_focus(None, window.unwrap_or(10), None, now)
            }
            None => db.resume_context(self.topic, days, window.unwrap_or(10), now),
        }
    }

    pub fn description(&self, bundle: &ResumeBundle) -> String {
        let Some(app) = self.app else {
            if self.topic.is_empty() {
                return "Recent focus".to_string();
            }
            return format!("Topic · {}", self.topic);
        };
        let mut label = format!("App · {app}");
        if let Some(last) = bundle.primary_sessions.last() {
            if !last.app_name.eq_ignore_ascii_case(app) {
                label.push_str(&format!(" → {}", last.app_name));
            }
        }
        if !self.topic.is_empty() {
            label.push_str(&format!(" · Topic · {}", self.topic));
        }
        label
    }

    pub fn highlight<'b>(&'b self, bundle: &'b ResumeBundle) -> &'b str {
        if self.topic.is_empty() {
            bundle
                .primary_sessions
                .last()
                .map_or("", |s| s.app_name.as_str())
        } else {
            self.topic
        }
    }

    // Keep topic hits intact. For app lookups only, a saved window may
    // contain multiple titled panes. Fall back per session, never per app.
    pub fn previews(
        &self,
        db: &CapyDb,
        bundle: &ResumeBundle,
        limit: usize,
    ) -> Result<Vec<Preview>> {
        let mut rows = Vec::new();
        for s in bundle.primary_sessions.iter().rev() {
            let base = || Preview {
                id: s.id,
                time: s.started_at,
                app: s.app_name.clone(),
                title: s
                    .window_title
                    .clone()
                    .filter(|t| t != &s.app_name)
                    .unwrap_or_default(),
                field: "App match",
                excerpt: String::new(),
                detail: None,
            };
            if !self.topic.is_empty() {
                let (field, excerpt) = self.topic_preview(s, limit);
                rows.push(Preview {
                    field,
                    excerpt,
                    ..base()
                });
                continue;
            }
            let panes = db.pane_previews(s.id)?;
            if panes.is_empty() {
                let lines = s.preview_lines();
                if !lines.is_empty() {
                    let excerpt = recent_lines(&lines, limit);
                    rows.push(Preview { excerpt, ..base() });
                }
                continue;
            }
            for pane in panes {
                let lines: Vec<_> = pane.lines.iter().map(String::as_str).collect();
                let excerpt = recent_lines(&lines, limit);
                rows.push(Preview {
                    time: pane.captured_at,
                    title: pane.title,
                    field: "Screen text",
                    excerpt,
                    detail: Some(lines.join("\n")),
                    ..base()
                });
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        rows.retain(|row| seen.insert((row.app.clone(), row.title.clone(), row.excerpt.clone())));
        if rows.is_empty() {
            if let Some(last) = bundle.primary_sessions.last() {
                rows.push(Preview {
                    id: last.id,
                    time: last.started_at,
                    app: last.app_name.clone(),
                    title: String::new(),
                    field: "App match",
                    excerpt: "Preview unavailable".into(),
                    detail: Some("Preview unavailable".into()),
                });
            }
        }
        Ok(rows)
    }

    // Put direct evidence first, even when it occurs pages before the end of the OCR.
    fn topic_preview(&self, s: &SessionRecord, limit: usize) -> (&'static str, String) {
        let content = s
            .content
            .strip_prefix("...(truncated)...\n")
            .unwrap_or(&s.content);
        let needle = self.topic.to_lowercase();
        for (field, value) in [
            ("Text match", Some(content)),
            ("Title match", s.window_title.as_deref()),
            ("URL match", s.url.as_deref()),
            ("Context match", s.context_anchor.as_deref()),
        ] {
            if let Some(text) = value.filter(|v| v.to_lowercase().contains(&needle)) {
                return (field, extract_snippet(text, self.topic, limit));
            }
        }
        // Topic tags and fuzzy recall need not contain the literal query.
        ("Related topic", extract_snippet(content, "", limit))
    }
}
