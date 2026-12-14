use super::*;

fn visible_items(count: usize) -> usize {
    if MenuSession::active() {
        // Two heading rows, a gap, key hints, and space for the cursor.
        count.min(terminal_rows().saturating_sub(7).max(1))
    } else {
        count
    }
}

fn toggle_detected(items: &mut [MultiSelectItem]) {
    let select = items.iter().any(|i| i.detected && !i.selected);
    for item in items.iter_mut().filter(|i| i.detected) {
        item.selected = select;
    }
}

fn client_picker_visible(items: &[ClientPickerItem], detected_only: bool) -> Vec<usize> {
    if !detected_only {
        return (0..items.len()).collect();
    }
    let filtered: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, i)| i.detected || i.selected || i.initially_selected)
        .map(|(idx, _)| idx)
        .collect();
    if filtered.is_empty() {
        (0..items.len()).collect()
    } else {
        filtered
    }
}

fn client_picker_status_label(item: &ClientPickerItem) -> (&str, bool, bool) {
    // Returns (text, is_positive_green, is_warning_amber)
    if item.selected && !item.initially_selected {
        ("will add", true, false)
    } else if !item.selected && item.initially_selected {
        ("will remove", false, true)
    } else if item.status.starts_with("verified") || item.status == "configured" {
        (item.status.as_str(), true, false)
    } else {
        (item.status.as_str(), false, false)
    }
}

impl Theme {
    /// Interactive terminal multi-select picker supporting:
    /// - `↑`/`↓` (or `k`/`j`) to move cursor
    /// - `Space` to toggle selection
    /// - `a` to toggle all detected items
    /// - `Enter` to confirm
    /// - `Esc` / `q` / `Ctrl-C` to cancel (returns `Ok(None)`)
    pub fn prompt_multi_select(&self, items: &mut [MultiSelectItem]) -> Result<Option<Vec<bool>>> {
        if items.is_empty() {
            return Ok(Some(Vec::new()));
        }

        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;

            let stdin = io::stdin();
            let fd = stdin.as_raw_fd();
            let _guard = RawTerminalGuard::enter(fd)?;
            let mut stdout = io::stdout();

            let mut cursor: usize = items.iter().position(|i| i.detected).unwrap_or(0);
            // Reserve the warning, section title and key hints, including during setup.
            let capacity = items.len().min(terminal_rows().saturating_sub(11).max(1));
            let total_lines = capacity + 2; // position and key hints

            let render = |out: &mut io::Stdout,
                          items: &[MultiSelectItem],
                          cursor: usize,
                          redraw: bool|
             -> Result<()> {
                let cols = terminal_columns();
                let mut buf = String::new();
                if redraw {
                    buf.push_str(&format!("\x1b[{}A\r", total_lines));
                }
                for idx in navigation::viewport(cursor, items.len(), capacity) {
                    let item = &items[idx];
                    buf.push_str("\x1b[2K");
                    let is_cur = idx == cursor;
                    let pointer = if is_cur {
                        self.accent_bold("❯")
                    } else {
                        " ".to_string()
                    };
                    let checkbox = if item.selected {
                        self.green_bold("[✓]")
                    } else if is_cur {
                        self.accent("[ ]")
                    } else {
                        self.dim("[ ]")
                    };
                    let text = clip(&item.label, cols.saturating_sub(11));
                    let label = if is_cur {
                        self.bold(&text)
                    } else if item.detected || item.selected {
                        text
                    } else {
                        self.dim(&text)
                    };
                    // Prefix width: "  ❯ [✓] " (8) + label chars + "  " (2)
                    let prefix_width = 10 + item.label.width();
                    let max_detail = cols.saturating_sub(prefix_width + 1);
                    let detail_str = clip(&item.detail, max_detail);
                    buf.push_str(&format!(
                        "  {} {} {}  {}\r\n",
                        pointer,
                        checkbox,
                        label,
                        self.dim(&detail_str)
                    ));
                }
                let position = format!(
                    "  {}/{}  ·  {} selected",
                    cursor + 1,
                    items.len(),
                    items.iter().filter(|i| i.selected).count()
                );
                buf.push_str(&format!(
                    "\x1b[2K{}\r\n",
                    self.dim(&clip(&position, cols.saturating_sub(1)))
                ));
                let hint = clip(
                    if cols >= 76 {
                        "↑↓ Move · PgUp/Dn Page · Space Toggle · a Detected · Enter Save · Esc Back"
                    } else {
                        "Space Toggle   Enter Save   Esc Back"
                    },
                    cols.saturating_sub(3),
                );
                buf.push_str(&format!("\x1b[2K  {}\r\n", self.dim(&hint)));
                out.write_all(buf.as_bytes())?;
                out.flush()?;
                Ok(())
            };

            render(&mut stdout, items, cursor, false)?;

            loop {
                let Some(b) = read_menu_byte(fd)? else {
                    return Ok(None);
                };
                match b {
                    // Enter
                    b'\r' | b'\n' => {
                        return Ok(Some(items.iter().map(|i| i.selected).collect()));
                    }
                    // Ctrl-C or q -> cancel
                    0x03 | b'q' | b'Q' => {
                        return Ok(None);
                    }
                    // Space -> toggle current item
                    b' ' => {
                        items[cursor].selected = !items[cursor].selected;
                        render(&mut stdout, items, cursor, true)?;
                    }
                    b'a' | b'A' => {
                        toggle_detected(items);
                        render(&mut stdout, items, cursor, true)?;
                    }
                    // Page Up / Page Down, also Ctrl-B / Ctrl-F.
                    0x02 | 0x06 => {
                        cursor = if b == 0x02 {
                            cursor.saturating_sub(capacity)
                        } else {
                            (cursor + capacity).min(items.len() - 1)
                        };
                        render(&mut stdout, items, cursor, true)?;
                    }
                    // Vim-style navigation
                    0x10 | b'k' | b'K' => {
                        cursor = if cursor == 0 {
                            items.len() - 1
                        } else {
                            cursor - 1
                        };
                        render(&mut stdout, items, cursor, true)?;
                    }
                    0x0e | b'j' | b'J' => {
                        cursor = (cursor + 1) % items.len();
                        render(&mut stdout, items, cursor, true)?;
                    }
                    // Escape or ANSI arrow sequence
                    0x1b => return Ok(None),
                    _ => {}
                }
            }
        }

        #[cfg(not(unix))]
        {
            let _ = items;
            Ok(None)
        }
    }

    /// Detected-first AI client picker with a dedicated config-path footer and
    /// dynamic status feedback ("will add" / "will remove").
    /// - `↑`/`↓` (or `k`/`j`) to move cursor
    /// - `Space` to toggle selection
    /// - `f` / `Tab` to toggle between detected clients and all clients
    /// - `Enter` to save
    /// - `Esc` / `q` / `Ctrl-C` to cancel
    pub fn prompt_client_picker(
        &self,
        items: &mut [ClientPickerItem],
        default_detected_only: bool,
    ) -> Result<Option<Vec<bool>>> {
        if items.is_empty() {
            return Ok(Some(Vec::new()));
        }

        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;

            let stdin = io::stdin();
            let fd = stdin.as_raw_fd();
            let _guard = RawTerminalGuard::enter(fd)?;
            let mut stdout = io::stdout();

            let detected_count = items
                .iter()
                .filter(|i| i.detected || i.selected || i.initially_selected)
                .count();
            let has_hidden_clients = detected_count > 0 && detected_count < items.len();
            let mut detected_only = default_detected_only && has_hidden_clients;
            let mut visible = client_picker_visible(items, detected_only);
            let mut cursor: usize = 0;

            // Keep viewport height constant across filter toggles so redraws align cleanly.
            let capacity = items.len().min(terminal_rows().saturating_sub(13).max(1));
            // capacity rows + blank + focused config path + status/count + key hints
            let total_lines = capacity + 4;

            let render = |out: &mut io::Stdout,
                          items: &[ClientPickerItem],
                          visible: &[usize],
                          cursor: usize,
                          detected_only: bool,
                          redraw: bool|
             -> Result<()> {
                let cols = terminal_columns();
                let mut buf = String::new();
                if redraw {
                    buf.push_str(&format!("\x1b[{}A\r", total_lines));
                }
                let range = navigation::viewport(cursor, visible.len(), capacity);
                let shown = range.len();
                for vis_idx in range {
                    let item = &items[visible[vis_idx]];
                    buf.push_str("\x1b[2K");
                    let is_cur = vis_idx == cursor;
                    let pointer = if is_cur {
                        self.accent_bold("❯")
                    } else {
                        " ".to_string()
                    };
                    let checkbox = if item.selected {
                        self.green_bold("[✓]")
                    } else if is_cur {
                        self.accent("[ ]")
                    } else {
                        self.dim("[ ]")
                    };
                    let label_w = 20usize.min(cols.saturating_sub(18).max(10));
                    let text = clip(&item.label, label_w);
                    let padded = format!(
                        "{}{}",
                        text,
                        " ".repeat(label_w.saturating_sub(text.width()))
                    );
                    let label = if is_cur {
                        self.bold(&padded)
                    } else if item.detected || item.selected {
                        padded
                    } else {
                        self.dim(&padded)
                    };
                    let (status_text, is_green, is_amber) = client_picker_status_label(item);
                    let max_status = cols.saturating_sub(12 + label_w);
                    let clipped_status = clip(status_text, max_status);
                    let status_styled = if is_green {
                        self.green(&clipped_status)
                    } else if is_amber {
                        self.amber(&clipped_status)
                    } else {
                        self.dim(&clipped_status)
                    };
                    buf.push_str(&format!(
                        "  {} {} {}  {}\r\n",
                        pointer, checkbox, label, status_styled
                    ));
                }
                for _ in shown..capacity {
                    buf.push_str("\x1b[2K\r\n");
                }

                buf.push_str("\x1b[2K\r\n");
                let focused_path = visible
                    .get(cursor)
                    .map(|&idx| format!("  Config: {}", items[idx].config_path))
                    .unwrap_or_default();
                buf.push_str(&format!(
                    "\x1b[2K{}\r\n",
                    self.dim(&clip(&focused_path, cols.saturating_sub(1)))
                ));

                let selected_count = items.iter().filter(|i| i.selected).count();
                let view_note = if has_hidden_clients {
                    if detected_only {
                        format!(
                            "  {}/{} detected  ·  {} selected  ·  f Show all ({})",
                            cursor + 1,
                            visible.len(),
                            selected_count,
                            items.len()
                        )
                    } else {
                        format!(
                            "  {}/{} all  ·  {} selected  ·  f Detected only ({})",
                            cursor + 1,
                            visible.len(),
                            selected_count,
                            detected_count
                        )
                    }
                } else {
                    format!(
                        "  {}/{}  ·  {} selected",
                        cursor + 1,
                        visible.len(),
                        selected_count
                    )
                };
                buf.push_str(&format!(
                    "\x1b[2K{}\r\n",
                    self.dim(&clip(&view_note, cols.saturating_sub(1)))
                ));

                let hint = if has_hidden_clients {
                    if cols >= 70 {
                        "↑↓ Move · Space Toggle · f All/Detected · Enter Save · Esc Back"
                    } else {
                        "Space Toggle · f All · Enter Save · Esc Back"
                    }
                } else if cols >= 64 {
                    "↑↓ Move · Space Toggle · Enter Save · Esc Back"
                } else {
                    "Space Toggle · Enter Save · Esc Back"
                };
                buf.push_str(&format!(
                    "\x1b[2K  {}\r\n",
                    self.dim(&clip(hint, cols.saturating_sub(3)))
                ));
                out.write_all(buf.as_bytes())?;
                out.flush()?;
                Ok(())
            };

            render(&mut stdout, items, &visible, cursor, detected_only, false)?;

            loop {
                let Some(b) = read_menu_byte(fd)? else {
                    return Ok(None);
                };
                match b {
                    b'\r' | b'\n' => {
                        return Ok(Some(items.iter().map(|i| i.selected).collect()));
                    }
                    0x03 | b'q' | b'Q' | 0x1b => {
                        return Ok(None);
                    }
                    b' ' => {
                        if let Some(&idx) = visible.get(cursor) {
                            items[idx].selected = !items[idx].selected;
                            render(&mut stdout, items, &visible, cursor, detected_only, true)?;
                        }
                    }
                    b'f' | b'F' | b'\t' if has_hidden_clients => {
                        let current_item = visible.get(cursor).copied();
                        detected_only = !detected_only;
                        visible = client_picker_visible(items, detected_only);
                        cursor = current_item
                            .and_then(|idx| visible.iter().position(|&v| v == idx))
                            .unwrap_or(0);
                        render(&mut stdout, items, &visible, cursor, detected_only, true)?;
                    }
                    b'a' | b'A' => {
                        let select = items.iter().any(|i| i.detected && !i.selected);
                        for item in items.iter_mut().filter(|i| i.detected) {
                            item.selected = select;
                        }
                        render(&mut stdout, items, &visible, cursor, detected_only, true)?;
                    }
                    0x02 | 0x06 => {
                        cursor = if b == 0x02 {
                            cursor.saturating_sub(capacity)
                        } else {
                            (cursor + capacity).min(visible.len().saturating_sub(1))
                        };
                        render(&mut stdout, items, &visible, cursor, detected_only, true)?;
                    }
                    0x10 | b'k' | b'K' => {
                        cursor = if cursor == 0 {
                            visible.len().saturating_sub(1)
                        } else {
                            cursor - 1
                        };
                        render(&mut stdout, items, &visible, cursor, detected_only, true)?;
                    }
                    0x0e | b'j' | b'J' => {
                        cursor = (cursor + 1) % visible.len().max(1);
                        render(&mut stdout, items, &visible, cursor, detected_only, true)?;
                    }
                    _ => {}
                }
            }
        }

        #[cfg(not(unix))]
        {
            let _ = (items, default_detected_only);
            Ok(None)
        }
    }

    /// Interactive single-select menu with dynamic `label` + `value` columns (used by `capy config`).
    /// Supports `↑`/`↓` (or `k`/`j`), `Enter` to select, and `Q`/`Esc`/`Ctrl-C` to exit (`Ok(None)`).
    pub fn prompt_select_menu(
        &self,
        items: &[SelectMenuItem],
        initial_cursor: usize,
        hint_bar: &str,
    ) -> Result<Option<usize>> {
        self.prompt_select_menu_with_shortcuts(items, initial_cursor, hint_bar, &[])
    }

    /// Optional single-key shortcuts, in row order. Navigation keys take precedence.
    pub fn prompt_select_menu_with_shortcuts(
        &self,
        items: &[SelectMenuItem],
        initial_cursor: usize,
        hint_bar: &str,
        shortcuts: &[u8],
    ) -> Result<Option<usize>> {
        if items.is_empty() {
            return Ok(None);
        }

        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;

            let stdin = io::stdin();
            let fd = stdin.as_raw_fd();
            let _guard = RawTerminalGuard::enter(fd)?;
            let mut stdout = io::stdout();

            let mut cursor = initial_cursor.min(items.len() - 1);
            let capacity = visible_items(items.len());
            let total_lines = capacity + 2; // blank + hint bar
            let max_label_w = items
                .iter()
                .map(|i| i.label.width())
                .max()
                .unwrap_or(16)
                .clamp(14, 24);

            let render = |out: &mut io::Stdout,
                          items: &[SelectMenuItem],
                          cursor: usize,
                          redraw: bool|
             -> Result<()> {
                let cols = terminal_columns();
                let mut buf = String::new();
                if redraw {
                    buf.push_str(&format!("\x1b[{}A\r", total_lines));
                }
                for idx in navigation::viewport(cursor, items.len(), capacity) {
                    let item = &items[idx];
                    buf.push_str("\x1b[2K");
                    let is_cur = idx == cursor;
                    let pointer = if is_cur {
                        self.accent_bold("❯")
                    } else {
                        " ".to_string()
                    };
                    let max_label_w = max_label_w.min(cols.saturating_sub(7));
                    let label = clip(&item.label, max_label_w);
                    let padded_label = format!(
                        "{}{}",
                        label,
                        " ".repeat(max_label_w.saturating_sub(label.width()))
                    );
                    let label_styled = if is_cur {
                        self.accent_bold(&padded_label)
                    } else {
                        self.bold(&padded_label)
                    };
                    // Prefix width: "  ❯ " (4) + max_label_w + "  " (2)
                    let max_val = cols.saturating_sub(max_label_w + 7);
                    let val_str = clip(&item.value, max_val);
                    let val_styled = if is_cur { val_str } else { self.dim(&val_str) };
                    buf.push_str(&format!(
                        "  {} {}  {}\r\n",
                        pointer, label_styled, val_styled
                    ));
                }
                buf.push_str("\x1b[2K\r\n");
                let bar = clip(hint_bar, cols.saturating_sub(3));
                buf.push_str(&format!("\x1b[2K  {}\r\n", self.dim(&bar)));
                out.write_all(buf.as_bytes())?;
                out.flush()?;
                Ok(())
            };

            render(&mut stdout, items, cursor, false)?;

            loop {
                let Some(b) = read_menu_byte(fd)? else {
                    return Ok(None);
                };
                match b {
                    b'\r' | b'\n' => return Ok(Some(cursor)),
                    0x03 | b'q' | b'Q' => return Ok(None),
                    0x10 | b'k' | b'K' => {
                        cursor = if cursor == 0 {
                            items.len() - 1
                        } else {
                            cursor - 1
                        };
                        render(&mut stdout, items, cursor, true)?;
                    }
                    0x0e | b'j' | b'J' => {
                        cursor = (cursor + 1) % items.len();
                        render(&mut stdout, items, cursor, true)?;
                    }
                    0x1b => return Ok(None),
                    key => {
                        if let Some(index) = shortcuts
                            .iter()
                            .take(items.len())
                            .position(|shortcut| shortcut.eq_ignore_ascii_case(&key))
                        {
                            return Ok(Some(index));
                        }
                    }
                }
            }
        }

        #[cfg(not(unix))]
        {
            let _ = (items, initial_cursor, hint_bar, shortcuts);
            Ok(None)
        }
    }

    /// Scrollable, live-searchable multi-select picker for large lists (e.g. all macOS apps).
    /// - Type to filter by label or detail (supports ASCII and UTF-8 / CJK)
    /// - `↑`/`↓` or `Ctrl-P`/`Ctrl-N` to navigate
    /// - `Space` to toggle selection
    /// - `Backspace` / `Ctrl-U` to edit filter
    /// - `Enter` to confirm (`Ok(Some(Vec<bool>))`)
    /// - `Esc` clears filter first, or cancels (`Ok(None)`) when filter is empty; `Ctrl-C` cancels immediately
    pub fn prompt_searchable_multi_select(
        &self,
        items: &mut [MultiSelectItem],
    ) -> Result<Option<Vec<bool>>> {
        if items.is_empty() {
            return Ok(Some(Vec::new()));
        }

        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;

            let stdin = io::stdin();
            let fd = stdin.as_raw_fd();
            let _guard = RawTerminalGuard::enter(fd)?;
            let mut stdout = io::stdout();

            let viewport_rows = terminal_rows().saturating_sub(10).clamp(1, 16);
            // Total fixed height: 1 filter line + 1 blank + viewport_rows + 1 blank + 1 hint line
            let total_lines = viewport_rows + 4;

            let mut filter = String::new();
            let mut cursor: usize = 0;
            let mut scroll_offset: usize = 0;

            let compute_filtered = |items: &[MultiSelectItem], q: &str| -> Vec<usize> {
                let needle = q.trim().to_lowercase();
                if needle.is_empty() {
                    return (0..items.len()).collect();
                }
                items
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| {
                        item.label.to_lowercase().contains(&needle)
                            || item.detail.to_lowercase().contains(&needle)
                    })
                    .map(|(idx, _)| idx)
                    .collect()
            };

            let render = |out: &mut io::Stdout,
                          items: &[MultiSelectItem],
                          filtered: &[usize],
                          filter: &str,
                          cursor: usize,
                          scroll_offset: usize,
                          redraw: bool|
             -> Result<()> {
                let cols = terminal_columns();
                let mut buf = String::new();
                if redraw {
                    buf.push_str(&format!("\x1b[{}A\r", total_lines));
                }

                let selected_count = items.iter().filter(|i| i.selected).count();
                let filter_display = if filter.is_empty() {
                    self.dim("type to filter apps…")
                } else {
                    self.accent_bold(filter)
                };
                let stats = if filtered.len() == items.len() {
                    format!("({} selected · {} apps)", selected_count, items.len())
                } else {
                    format!(
                        "({} selected · {}/{} matching)",
                        selected_count,
                        filtered.len(),
                        items.len()
                    )
                };
                buf.push_str(&format!(
                    "\x1b[2K  {} {}  {}\r\n",
                    self.bold("Filter:"),
                    filter_display,
                    self.dim(&stats)
                ));
                buf.push_str("\x1b[2K\r\n");

                if filtered.is_empty() {
                    buf.push_str(&format!(
                        "\x1b[2K    {}\r\n",
                        self.dim("No matching apps. Press Backspace or Esc to clear filter.")
                    ));
                    for _ in 1..viewport_rows {
                        buf.push_str("\x1b[2K\r\n");
                    }
                } else {
                    let end = (scroll_offset + viewport_rows).min(filtered.len());
                    for (row_idx, &item_idx) in
                        filtered.iter().enumerate().take(end).skip(scroll_offset)
                    {
                        let item = &items[item_idx];
                        let is_cur = row_idx == cursor;
                        let pointer = if is_cur {
                            self.accent_bold("❯")
                        } else {
                            " ".to_string()
                        };
                        let checkbox = if item.selected {
                            self.green_bold("[✓]")
                        } else if is_cur {
                            self.accent("[ ]")
                        } else {
                            self.dim("[ ]")
                        };
                        let label_plain = clip(&item.label, 28);
                        let label_w = label_plain.width();
                        let label_styled = if is_cur {
                            self.bold(&label_plain)
                        } else if item.selected {
                            label_plain
                        } else {
                            self.dim(&label_plain)
                        };
                        let running_dot = if item.detected {
                            format!(" {}", self.green("●"))
                        } else {
                            String::new()
                        };
                        let running_extra = if item.detected { 2 } else { 0 };
                        // Prefix width: "  ❯ [✓] " (8) + label_w + running_extra + "  " (2)
                        let prefix_width = 10 + label_w + running_extra;
                        let max_detail = cols.saturating_sub(prefix_width + 1);
                        let detail_str = clip(&item.detail, max_detail);
                        buf.push_str(&format!(
                            "\x1b[2K  {} {} {}{}  {}\r\n",
                            pointer,
                            checkbox,
                            label_styled,
                            running_dot,
                            self.dim(&detail_str)
                        ));
                    }
                    for _ in (end - scroll_offset)..viewport_rows {
                        buf.push_str("\x1b[2K\r\n");
                    }
                }

                buf.push_str("\x1b[2K\r\n");
                let range_note = if filtered.len() > viewport_rows {
                    let lo = scroll_offset + 1;
                    let hi = (scroll_offset + viewport_rows).min(filtered.len());
                    format!(" [{}-{} of {}]", lo, hi, filtered.len())
                } else {
                    String::new()
                };
                let hint_text = format!(
                    "↑↓ Move · Space Toggle · Type to filter · Enter Save · Esc Clear/Cancel{}",
                    range_note
                );
                let hint = clip(&hint_text, cols.saturating_sub(3));
                buf.push_str(&format!("\x1b[2K  {}\r\n", self.dim(&hint)));
                out.write_all(buf.as_bytes())?;
                out.flush()?;
                Ok(())
            };

            let mut filtered = compute_filtered(items, &filter);
            render(
                &mut stdout,
                items,
                &filtered,
                &filter,
                cursor,
                scroll_offset,
                false,
            )?;

            loop {
                let Some(b) = read_menu_byte(fd)? else {
                    return Ok(None);
                };
                match b {
                    // Enter -> confirm
                    b'\r' | b'\n' => {
                        return Ok(Some(items.iter().map(|i| i.selected).collect()));
                    }
                    // Ctrl-C -> cancel immediately
                    0x03 => {
                        return Ok(None);
                    }
                    // Space -> toggle highlighted item
                    b' ' => {
                        if let Some(&item_idx) = filtered.get(cursor) {
                            items[item_idx].selected = !items[item_idx].selected;
                            render(
                                &mut stdout,
                                items,
                                &filtered,
                                &filter,
                                cursor,
                                scroll_offset,
                                true,
                            )?;
                        }
                    }
                    // Backspace / Delete
                    0x7f | 0x08 => {
                        if filter.pop().is_some() {
                            filtered = compute_filtered(items, &filter);
                            cursor = 0;
                            scroll_offset = 0;
                            render(
                                &mut stdout,
                                items,
                                &filtered,
                                &filter,
                                cursor,
                                scroll_offset,
                                true,
                            )?;
                        }
                    }
                    // Ctrl-U -> clear filter
                    0x1b if filter.is_empty() => return Ok(None),
                    0x15 | 0x1b => {
                        if !filter.is_empty() {
                            filter.clear();
                            filtered = compute_filtered(items, &filter);
                            cursor = 0;
                            scroll_offset = 0;
                            render(
                                &mut stdout,
                                items,
                                &filtered,
                                &filter,
                                cursor,
                                scroll_offset,
                                true,
                            )?;
                        }
                    }
                    // Ctrl-P -> up
                    0x10 => {
                        if !filtered.is_empty() {
                            if cursor == 0 {
                                cursor = filtered.len() - 1;
                                scroll_offset = filtered.len().saturating_sub(viewport_rows);
                            } else {
                                cursor -= 1;
                                if cursor < scroll_offset {
                                    scroll_offset = cursor;
                                }
                            }
                            render(
                                &mut stdout,
                                items,
                                &filtered,
                                &filter,
                                cursor,
                                scroll_offset,
                                true,
                            )?;
                        }
                    }
                    // Ctrl-N -> down
                    0x0e => {
                        if !filtered.is_empty() {
                            if cursor + 1 >= filtered.len() {
                                cursor = 0;
                                scroll_offset = 0;
                            } else {
                                cursor += 1;
                                if cursor >= scroll_offset + viewport_rows {
                                    scroll_offset = cursor + 1 - viewport_rows;
                                }
                            }
                            render(
                                &mut stdout,
                                items,
                                &filtered,
                                &filter,
                                cursor,
                                scroll_offset,
                                true,
                            )?;
                        }
                    }
                    0x02 | 0x06 if !filtered.is_empty() => {
                        if b == 0x02 {
                            cursor = cursor.saturating_sub(viewport_rows);
                            scroll_offset = scroll_offset.saturating_sub(viewport_rows);
                        } else {
                            cursor = (cursor + viewport_rows).min(filtered.len() - 1);
                            scroll_offset = (scroll_offset + viewport_rows)
                                .min(filtered.len().saturating_sub(viewport_rows));
                        }
                        render(
                            &mut stdout,
                            items,
                            &filtered,
                            &filter,
                            cursor,
                            scroll_offset,
                            true,
                        )?;
                    }
                    // Printable ASCII or UTF-8 character -> append to live filter
                    byte if byte >= 0x20 => {
                        if let Some(ch) = terminal::read_char(fd, byte)? {
                            filter.push(ch);
                            filtered = compute_filtered(items, &filter);
                            cursor = 0;
                            scroll_offset = 0;
                            render(
                                &mut stdout,
                                items,
                                &filtered,
                                &filter,
                                cursor,
                                scroll_offset,
                                true,
                            )?;
                        }
                    }
                    _ => {}
                }
            }
        }

        #[cfg(not(unix))]
        {
            let _ = items;
            Ok(None)
        }
    }
}

#[test]
fn bulk_toggle_never_selects_undetected_clients() {
    let mut items = [false, true].map(|selected| MultiSelectItem {
        label: String::new(),
        detail: String::new(),
        detected: false,
        selected,
    });
    toggle_detected(&mut items);
    assert!(!items[0].selected && items[1].selected);
    items[0].detected = true;
    toggle_detected(&mut items);
    assert!(items[0].selected && items[1].selected);
    toggle_detected(&mut items);
    assert!(!items[0].selected && items[1].selected);
}

#[test]
fn client_picker_defaults_to_detected_and_tracks_pending_changes() {
    let items = vec![
        ClientPickerItem {
            label: "Codex".into(),
            status: "detected".into(),
            config_path: "~/.codex/config.toml".into(),
            detected: true,
            initially_selected: false,
            selected: true,
        },
        ClientPickerItem {
            label: "Cursor".into(),
            status: "configured (unverified)".into(),
            config_path: "~/.cursor/mcp.json".into(),
            detected: true,
            initially_selected: true,
            selected: false,
        },
        ClientPickerItem {
            label: "Zed".into(),
            status: "not detected".into(),
            config_path: "~/.config/zed/settings.json".into(),
            detected: false,
            initially_selected: false,
            selected: false,
        },
    ];
    assert_eq!(client_picker_visible(&items, true), vec![0, 1]);
    assert_eq!(client_picker_visible(&items, false), vec![0, 1, 2]);
    assert_eq!(
        client_picker_status_label(&items[0]),
        ("will add", true, false)
    );
    assert_eq!(
        client_picker_status_label(&items[1]),
        ("will remove", false, true)
    );
    assert_eq!(
        client_picker_status_label(&items[2]),
        ("not detected", false, false)
    );

    // When nothing is detected, detected-only falls back to showing all clients.
    let none_detected = vec![items[2].clone()];
    assert_eq!(client_picker_visible(&none_detected, true), vec![0]);
}
