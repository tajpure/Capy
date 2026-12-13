use super::*;
#[cfg(unix)]
pub(super) struct RawTerminalGuard {
    fd: i32,
    orig: libc::termios,
}

#[cfg(unix)]
impl RawTerminalGuard {
    pub(super) fn enter(fd: i32) -> Result<Self> {
        let mut orig: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(fd, &mut orig) } != 0 {
            return Err(anyhow::anyhow!("Failed to read terminal attributes"));
        }
        let mut raw = orig;
        raw.c_lflag &= !(libc::ICANON | libc::ECHO | libc::ISIG);
        raw.c_cc[libc::VMIN] = 1;
        raw.c_cc[libc::VTIME] = 0;
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &raw) } != 0 {
            return Err(anyhow::anyhow!("Failed to enable raw terminal mode"));
        }
        let _ = io::stdout().write_all(b"\x1b[?25l");
        let _ = io::stdout().flush();
        Ok(Self { fd, orig })
    }
}

#[cfg(unix)]
impl Drop for RawTerminalGuard {
    fn drop(&mut self) {
        unsafe {
            libc::tcsetattr(self.fd, libc::TCSANOW, &self.orig);
        }
        let _ = io::stdout().write_all(b"\x1b[?25h");
        let _ = io::stdout().flush();
    }
}

#[cfg(unix)]
pub(super) fn stdin_has_byte_within_ms(fd: i32, timeout_ms: i32) -> bool {
    let mut pfd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
    // Let read handle EOF and errors too, so a closed terminal cannot spin.
    rc > 0 || (rc < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted)
}

#[cfg(unix)]
pub(super) fn read_one_byte_raw(fd: i32) -> Result<Option<u8>> {
    let mut b: u8 = 0;
    loop {
        let n = unsafe { libc::read(fd, &mut b as *mut u8 as *mut libc::c_void, 1) };
        if n == 1 {
            return Ok(Some(b));
        }
        if n == 0 {
            return Ok(None);
        }
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            continue;
        }
        return Err(err.into());
    }
}

#[cfg(unix)]
pub(super) fn read_char(fd: i32, first: u8) -> Result<Option<char>> {
    let len = match first {
        0x20..=0x7e => return Ok(Some(first as char)),
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return Ok(None),
    };
    let mut bytes = [first; 4];
    for next in &mut bytes[1..len] {
        let Some(byte) = read_one_byte_raw(fd)? else {
            return Ok(None);
        };
        *next = byte;
    }
    Ok(std::str::from_utf8(&bytes[..len])
        .ok()
        .and_then(|s| s.chars().next())
        .filter(|c| !c.is_control()))
}

#[cfg(unix)]
pub fn terminal_columns() -> usize {
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) };
    if rc == 0 && ws.ws_col > 0 {
        ws.ws_col as usize
    } else {
        80
    }
}

#[cfg(unix)]
pub(super) fn terminal_rows() -> usize {
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) };
    if rc == 0 && ws.ws_row > 0 {
        ws.ws_row as usize
    } else {
        24
    }
}

pub(super) fn clip(value: &str, width: usize) -> String {
    if value.width() <= width {
        return value.to_owned();
    }
    let mut room = width.saturating_sub(1);
    let mut result = String::new();
    for ch in value.chars() {
        let n = ch.width().unwrap_or(0);
        if n > room {
            break;
        }
        room -= n;
        result.push(ch);
    }
    if width > 0 {
        result.push('…');
    }
    result
}

// Normalize terminal arrows to Ctrl-P/N and page keys to Ctrl-B/F.
// Do not map letters here: the searchable menu accepts literal j, k and q.
pub(super) fn read_menu_byte(fd: i32) -> Result<Option<u8>> {
    let byte = read_one_byte_raw(fd)?;
    if byte != Some(27) {
        return Ok(byte);
    }
    if !stdin_has_byte_within_ms(fd, 60) || !matches!(read_one_byte_raw(fd)?, Some(b'[' | b'O')) {
        return Ok(Some(27));
    }
    let mut first = None;
    for _ in 0..16 {
        if !stdin_has_byte_within_ms(fd, 60) {
            return Ok(Some(27));
        }
        match read_one_byte_raw(fd)? {
            Some(b'A') => return Ok(Some(0x10)),
            Some(b'B') => return Ok(Some(0x0e)),
            Some(b'~') => {
                return Ok(Some(match first {
                    Some(b'5') => 0x02,
                    Some(b'6') => 0x06,
                    _ => 0,
                }))
            }
            Some(n @ b'0'..=b'?') => {
                first.get_or_insert(n);
            }
            _ => return Ok(Some(0)),
        }
    }
    Ok(Some(0))
}
