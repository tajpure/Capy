//! Keyboard views for the interactive CLI. Keep history out of normal scrollback.
use super::*;

pub struct HomeState {
    pub fresh: bool,
    pub pid: Option<i32>,
    pub paused: bool,
}

pub struct HistoryRow {
    pub ids: Vec<i64>,
    pub label: String,
    pub excerpt: String,
}

thread_local! {
    static IN_MENU: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// One alternate screen for the full menu session. Individual views only
/// borrow raw input, so normal prompts can still use the terminal line editor.
pub struct MenuSession {
    outer: bool,
}

impl MenuSession {
    pub fn enter() -> Result<Self> {
        let session = Self {
            outer: !IN_MENU.replace(true),
        };
        if session.outer {
            io::stdout().write_all(b"\x1b[?1049h")?;
        }
        Ok(session)
    }

    /// Handle Escape and Ctrl-C locally so the screen guard can restore the shell.
    pub fn read_line(prompt: &str) -> Result<Option<String>> {
        let fd = libc::STDIN_FILENO;
        let _raw = RawTerminalGuard::enter(fd)?;
        let mut line = String::new();
        print!("\x1b[?25h{prompt}");
        loop {
            io::stdout().flush()?;
            match read_menu_byte(fd)? {
                None | Some(3 | 4 | 27) => {
                    println!();
                    return Ok(None);
                }
                Some(b'\r' | b'\n') => {
                    println!();
                    return Ok(Some(line.trim().into()));
                }
                Some(key @ (8 | 127 | 21)) => {
                    while let Some(ch) = line.pop() {
                        print!("{}", "\x08 \x08".repeat(ch.width().unwrap_or(0)));
                        if key != 21 {
                            break;
                        }
                    }
                }
                Some(b) if b >= 32 => {
                    if let Some(ch) = terminal::read_char(fd, b)? {
                        line.push(ch);
                        print!("{ch}");
                    }
                }
                _ => {}
            }
        }
    }

    pub fn active() -> bool {
        IN_MENU.get()
    }
}

impl Drop for MenuSession {
    fn drop(&mut self) {
        if !self.outer {
            return;
        }
        IN_MENU.set(false);
        let mut out = io::stdout().lock();
        let _ = out.write_all(b"\x1b[0m\x1b[r\x1b[?25h\x1b[?1049l");
        let _ = out.flush();
    }
}

struct Screen {
    _raw: RawTerminalGuard,
}

impl Screen {
    fn enter() -> Result<Self> {
        let screen = Self {
            _raw: RawTerminalGuard::enter(libc::STDIN_FILENO)?,
        };
        io::stdout().write_all(b"\x1b[r")?;
        Ok(screen)
    }

    fn draw(&self, frame: &str) -> Result<()> {
        let mut out = io::stdout().lock();
        write!(out, "\x1b[H{frame}\x1b[J")?;
        out.flush()?;
        Ok(())
    }
}

enum Key {
    Up,
    Down,
    Open,
    Back,
    Quit,
    Char(u8),
}

fn read_key() -> Result<Key> {
    let fd = libc::STDIN_FILENO;
    Ok(match read_menu_byte(fd)? {
        None | Some(3 | 4 | b'q' | b'Q') => Key::Quit,
        Some(b'\r' | b'\n') => Key::Open,
        Some(b'k' | b'K') => Key::Up,
        Some(b'j' | b'J') => Key::Down,
        Some(27) => Key::Back,
        Some(0x10) => Key::Up,
        Some(0x0e) => Key::Down,
        Some(b) => Key::Char(b.to_ascii_lowercase()),
    })
}

// Keep the current frame and cursor until the user acts or the daemon changes.
fn read_key_until(refresh: &impl Fn() -> bool) -> Result<Option<Key>> {
    while !terminal::stdin_has_byte_within_ms(libc::STDIN_FILENO, 500) {
        if refresh() {
            return Ok(None);
        }
    }
    read_key().map(Some)
}

// OCR and window titles are untrusted. Do not replay control sequences.
fn plain(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

pub(super) fn viewport(cursor: usize, count: usize, capacity: usize) -> std::ops::Range<usize> {
    let first = cursor
        .saturating_sub(capacity / 2)
        .min(count.saturating_sub(capacity));
    first..(first + capacity).min(count)
}

impl Theme {
    // Keep the active destination readable on narrow terminals and with NO_COLOR.
    fn page_heading(&self, title: &str, cols: usize) -> String {
        let width = cols.saturating_sub(3);
        let title = plain(title);
        let prefix = if width >= 28 || width >= title.width() + 9 {
            "Capy  /  "
        } else {
            ""
        };
        let label = clip(&title, width.saturating_sub(prefix.len()));
        let rest = width.saturating_sub(prefix.len() + label.width() + 2);
        let rule = if rest > 0 {
            format!("  {}", self.rule(rest))
        } else {
            String::new()
        };
        let heading = self.paint(PALETTE.heading, &label);
        format!("  {}{}{}", self.dim(prefix), heading, rule)
    }

    /// Start a new menu destination. Reserve its heading while prompts scroll.
    pub fn open_page(&self, title: &str) -> Result<()> {
        let mut out = io::stdout().lock();
        write!(
            out,
            "\x1b[r\x1b[2J\x1b[H{}",
            self.page_heading(title, terminal_columns())
        )?;
        let rows = terminal_rows();
        if rows >= 6 {
            write!(out, "\x1b[3;{}r\x1b[3;1H", rows - 1)?;
        } else {
            writeln!(out)?;
        }
        out.flush()?;
        Ok(())
    }

    fn home_frame(
        &self,
        items: &[CommandMenuItem],
        state: &HomeState,
        cursor: usize,
        cols: usize,
        rows: usize,
    ) -> String {
        let width = cols.saturating_sub(3);
        let header = if rows < 15 || cols < 24 {
            let label = if state.fresh {
                "Capy · Welcome"
            } else if state.paused {
                "Capy · Access paused"
            } else if state.pid.is_some() {
                "Capy · Running"
            } else {
                "Capy · Stopped"
            };
            format!("  {}", self.bold(&clip(label, width)))
        } else if state.fresh {
            self.brand_header(
                &self.accent_bold(&clip("Welcome to Capy", width)),
                cols,
                rows,
            )
        } else {
            self.render_menu_header(state.pid, cols, rows)
        };
        let mut lines: Vec<String> = header.lines().map(str::to_owned).collect();
        if rows >= 15 {
            lines.push(String::new());
        }
        let capacity = rows.saturating_sub(lines.len() + 2).max(1);
        let text_col = items
            .iter()
            .map(|item| item.title.width() + 9)
            .max()
            .unwrap_or(0)
            .max(MENU_TEXT_COL);
        for idx in viewport(cursor, items.len(), capacity) {
            let item = &items[idx];
            let active = cursor == idx;
            let pointer = if active { "❯" } else { " " };
            let title = clip(&format!("{pointer} {}. {}", idx + 1, item.title), width);
            let label = if active {
                self.accent_bold(&title)
            } else {
                self.bold(&title)
            };
            let mut row = format!("  {label}");
            if cols >= 36 {
                let room = cols.saturating_sub(text_col + 1);
                let description = if item.description.width() <= room {
                    item.description
                } else {
                    item.short_description
                };
                let text = clip(description, room);
                row.push_str(&" ".repeat((text_col - 2).saturating_sub(title.width())));
                row.push_str(&if active { text } else { self.dim(&text) });
            }
            lines.push(row);
        }
        if lines.len() + 1 < rows {
            lines.push(String::new());
        }
        let hint = if cols >= 61 {
            format!(
                "↑↓ Move    Enter Open    1–{} Jump    ? Help    Q Quit",
                items.len()
            )
        } else if cols >= 42 {
            "↑↓ Move   Enter Open   ? Help   Q Quit".into()
        } else {
            "↑↓  Enter  Q Quit".into()
        };
        lines.push(format!("  {}", self.dim(&clip(&hint, width))));
        lines.join("\x1b[K\r\n")
    }

    pub fn prompt_home(
        &self,
        items: &[CommandMenuItem],
        state: &HomeState,
        initial: usize,
        refresh: impl Fn() -> bool,
    ) -> Result<CommandMenuAction> {
        if items.is_empty() {
            return Ok(CommandMenuAction::Quit);
        }
        let screen = Screen::enter()?;
        let mut cursor = initial.min(items.len() - 1);
        loop {
            screen.draw(&self.home_frame(
                items,
                state,
                cursor,
                terminal_columns(),
                terminal_rows(),
            ))?;
            let Some(key) = read_key_until(&refresh)? else {
                return Ok(CommandMenuAction::Refresh(items[cursor].id));
            };
            match key {
                Key::Back | Key::Quit => return Ok(CommandMenuAction::Quit),
                Key::Char(b'h' | b'?') => return Ok(CommandMenuAction::Help),
                Key::Char(b'v') => return Ok(CommandMenuAction::Version),
                Key::Up => cursor = (cursor + items.len() - 1) % items.len(),
                Key::Down => cursor = (cursor + 1) % items.len(),
                Key::Open => return Ok(CommandMenuAction::Select(items[cursor].id)),
                Key::Char(n @ b'1'..=b'9') if (n - b'1') < items.len() as u8 => {
                    return Ok(CommandMenuAction::Select(items[(n - b'1') as usize].id));
                }
                Key::Char(_) => {}
            }
        }
    }

    pub fn wait_for_back(&self, destination: &str) -> Result<()> {
        let _raw = RawTerminalGuard::enter(libc::STDIN_FILENO)?;
        let hint = format!("Enter / Esc  {destination}");
        print!(
            "\x1b[{};1H\x1b[2K  {}",
            terminal_rows(),
            self.dim(&clip(&hint, terminal_columns().saturating_sub(3)))
        );
        io::stdout().flush()?;
        loop {
            if matches!(read_key()?, Key::Open | Key::Back | Key::Quit) {
                return Ok(());
            }
        }
    }

    pub fn wait_for_home(&self, refresh: impl Fn() -> bool) -> Result<bool> {
        let _raw = RawTerminalGuard::enter(libc::STDIN_FILENO)?;
        let width = terminal_columns().saturating_sub(3);
        let hint = if width >= 32 {
            "Enter / Esc  Home      Q  Quit"
        } else {
            "Esc Home   Q Quit"
        };
        print!(
            "\x1b[{};1H\x1b[2K  {}",
            terminal_rows(),
            self.dim(&clip(hint, width))
        );
        io::stdout().flush()?;
        loop {
            match read_key_until(&refresh)? {
                Some(Key::Quit) => return Ok(false),
                None | Some(Key::Back | Key::Open) => return Ok(true),
                _ => {}
            }
        }
    }

    pub fn pick_history(
        &self,
        title: &str,
        items: &[HistoryRow],
        selected: &mut usize,
        query: &str,
    ) -> Result<bool> {
        if items.is_empty() {
            return Ok(false);
        }
        let screen = Screen::enter()?;
        loop {
            let width = terminal_columns().saturating_sub(5);
            let rows = terminal_rows();
            let capacity = (rows.saturating_sub(4) / 2).max(1);
            let mut lines = vec![
                self.page_heading(title, width + 5),
                format!(
                    "  {}",
                    self.dim(&format!("{} / {}", *selected + 1, items.len()))
                ),
            ];
            for idx in viewport(*selected, items.len(), capacity) {
                let row = &items[idx];
                let label = clip(&plain(&row.label), width);
                let excerpt = clip(&plain(&row.excerpt), width);
                if idx == *selected {
                    lines.push(format!(
                        "  {} {}",
                        self.accent_bold("❯"),
                        self.highlight_with(&label, query, |part| self.accent_bold(part))
                    ));
                    lines.push(format!("    {}", self.highlight_matches(&excerpt, query)));
                } else {
                    lines.push(format!("    {}", self.highlight_matches(&label, query)));
                    lines.push(format!(
                        "    {}",
                        self.highlight_with(&excerpt, query, |part| self.dim(part))
                    ));
                }
            }
            lines.resize(rows.saturating_sub(1).max(lines.len()), String::new());
            lines.push(format!(
                "  {}",
                self.dim(&clip("↑↓ Move   Enter Read   Esc Home", width))
            ));
            screen.draw(&lines.join("\x1b[K\r\n"))?;
            match read_key()? {
                Key::Back | Key::Quit => return Ok(false),
                Key::Open => return Ok(true),
                Key::Up => *selected = (*selected + items.len() - 1) % items.len(),
                Key::Down => *selected = (*selected + 1) % items.len(),
                _ => {}
            }
        }
    }

    pub fn read_history(&self, label: &str, body: &str, query: &str) -> Result<()> {
        self.read_page(label, body, query, "", &[]).map(|_| ())
    }

    pub fn read_page(
        &self,
        label: &str,
        body: &str,
        query: &str,
        actions: &str,
        keys: &[u8],
    ) -> Result<Option<u8>> {
        let screen = Screen::enter()?;
        let mut top = 0usize;
        let mut wrapped = Vec::new();
        let mut last_width = 0;
        loop {
            let width = terminal_columns().saturating_sub(3).max(2);
            let height = terminal_rows().saturating_sub(4).max(1);
            if width != last_width {
                wrapped.clear();
                for line in body.lines() {
                    let mut row = String::new();
                    let mut used = 0;
                    for ch in plain(line).chars() {
                        let n = ch.width().unwrap_or(0);
                        if used + n > width {
                            wrapped.push(std::mem::take(&mut row));
                            used = 0;
                        }
                        row.push(ch);
                        used += n;
                    }
                    wrapped.push(row);
                }
                last_width = width;
            }
            let end = wrapped.len().saturating_sub(height);
            top = top.min(end);
            let mut lines = vec![self.page_heading(label, width + 3), String::new()];
            for line in wrapped.iter().skip(top).take(height) {
                lines.push(format!("  {}", self.highlight_matches(line, query)));
            }
            lines.resize((height + 3).max(lines.len()), String::new());
            let hint = if !actions.is_empty() {
                actions
            } else if end == 0 {
                "Enter / Esc  Back"
            } else if width >= 35 {
                "↑↓ Scroll   Space Page   Esc Back"
            } else {
                "↑↓ Scroll   Esc Back"
            };
            lines.push(format!("  {}", self.dim(&clip(hint, width))));
            screen.draw(&lines.join("\x1b[K\r\n"))?;
            match read_key()? {
                Key::Back | Key::Quit => return Ok(None),
                Key::Open => return Ok(Some(b'\n')),
                Key::Char(ch) if keys.contains(&ch) => return Ok(Some(ch)),
                Key::Up => top = top.saturating_sub(1),
                Key::Down => top = (top + 1).min(end),
                Key::Char(b' ' | 0x06) => top = (top + height).min(end),
                Key::Char(b'b' | 0x02) => top = top.saturating_sub(height),
                _ => {}
            }
        }
    }
    /// Render a live-updating page that refreshes roughly every second until the
    /// user presses Enter, Esc, or Q.
    pub fn watch_page(
        &self,
        title: &str,
        mut render: impl FnMut(usize) -> (Vec<String>, String),
    ) -> Result<()> {
        let _menu = MenuSession::enter()?;
        let screen = Screen::enter()?;
        loop {
            let cols = terminal_columns();
            let rows = terminal_rows();
            let width = cols.saturating_sub(3);
            let (body_lines, hint) = render(width);
            let height = rows.saturating_sub(4).max(1);
            let mut lines = vec![self.page_heading(title, cols), String::new()];
            for line in body_lines.into_iter().take(height) {
                lines.push(line);
            }
            while lines.len() < height + 2 {
                lines.push(String::new());
            }
            lines.push(String::new());
            lines.push(format!("  {}", self.dim(&clip(&hint, width))));
            screen.draw(&lines.join("\x1b[K\r\n"))?;
            if terminal::stdin_has_byte_within_ms(libc::STDIN_FILENO, 800) {
                if matches!(read_key()?, Key::Open | Key::Back | Key::Quit) {
                    return Ok(());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clips_by_terminal_cells_and_strips_control_sequences() {
        assert_eq!(clip("工作记录", 5), "工作…");
        assert_eq!(clip("A中文", 5), "A中文");
        assert_eq!(clip("abc", 0), "");
        assert!(!plain("title\n\x1b[2J\t").chars().any(char::is_control));
    }

    #[test]
    fn page_heading_is_distinct_and_fits_the_terminal() {
        let ui = Theme::plain();
        let heading = ui.page_heading("Settings  /  Capture Mode", 80);
        assert!(heading.starts_with("  Capy  /  Settings  /  Capture Mode"));
        assert!(heading.ends_with('─'));
        for cols in 12..100 {
            let text = ui.page_heading("Search  ·  中文\n\x1b[2J", cols);
            assert!(text.width() < cols && !text.chars().any(char::is_control));
            assert!(text.contains("Search"));
        }
    }

    #[test]
    fn window_keeps_selected_result_visible() {
        for count in 1..30 {
            for cursor in 0..count {
                for capacity in 1..16 {
                    let view = viewport(cursor, count, capacity);
                    assert!(view.contains(&cursor));
                    assert_eq!(view.len(), count.min(capacity));
                }
            }
        }
    }

    #[test]
    fn home_fits_small_terminals() {
        let row = CommandMenuItem {
            id: "timeline",
            title: "Timeline",
            description: "Review today, most recent first",
            short_description: "Today",
        };
        for fresh in [true, false] {
            let state = HomeState {
                fresh,
                pid: Some(12345),
                paused: false,
            };
            let menu = vec![row.clone(); if fresh { 2 } else { 9 }];
            for (cols, rows) in [(20, 8), (32, 12), (40, 15), (56, 20), (80, 24)] {
                let frame = Theme::plain().home_frame(&menu, &state, menu.len() - 1, cols, rows);
                let visible = frame.replace("\x1b[K", "").replace('\r', "");
                assert!(visible.lines().count() <= rows);
                assert!(visible.lines().all(|l| l.width() < cols), "{visible}");
                assert!(visible.contains(&format!("❯ {}.", menu.len())));
            }
        }
    }
}
