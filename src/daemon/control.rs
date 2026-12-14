use super::*;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::sync::atomic::AtomicI32;

static WRITE_FD: AtomicI32 = AtomicI32::new(-1);

// Async-signal-safe. The atomic flags are authoritative if the pipe fills.
pub(super) fn wake() {
    let fd = WRITE_FD.load(Ordering::Relaxed);
    if fd >= 0 {
        unsafe {
            #[cfg(target_os = "macos")]
            let errno = *libc::__error();
            libc::write(fd, b"x".as_ptr().cast(), 1);
            #[cfg(target_os = "macos")]
            {
                *libc::__error() = errno;
            }
        }
    }
}

#[cfg(target_os = "macos")]
extern "C" {
    fn capy_wait(fd: i32, seconds: f64, events: bool) -> i32;
}

// Commands go to a directory-local FIFO, never to a PID from disk.
pub(super) fn send(pid_file: &Path, command: u8) -> Result<()> {
    let mut pipe = File::options()
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(pid_file.with_extension("fifo"))
        .context("Daemon control unavailable. Restart capyd")?;
    anyhow::ensure!(
        pipe.metadata()?.file_type().is_fifo(),
        "Invalid daemon control file"
    );
    pipe.write_all(&[command])?;
    Ok(())
}

pub(super) struct Wakeup {
    reader: File,
    _owner: File,
    pid: PathBuf,
}
impl Wakeup {
    pub fn new(pid: &Path) -> Result<Self> {
        let mut owner = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(pid)?;
        anyhow::ensure!(owner.metadata()?.is_file(), "Invalid PID file");
        owner
            .try_lock()
            .context("A daemon already owns this directory")?;
        let path = pid.with_extension("fifo");
        if let Ok(meta) = path.symlink_metadata() {
            anyhow::ensure!(meta.file_type().is_fifo(), "Invalid daemon control file");
            fs::remove_file(&path)?;
        }
        let name = std::ffi::CString::new(path.as_os_str().as_bytes())?;
        // SAFETY: name is nul-terminated and remains alive through mkfifo.
        if unsafe { libc::mkfifo(name.as_ptr(), 0o600) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let reader = File::options()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)?;
        anyhow::ensure!(
            reader.metadata()?.file_type().is_fifo(),
            "Invalid daemon control file"
        );
        owner.set_len(0)?;
        writeln!(owner, "{}", std::process::id())?;
        WRITE_FD.store(reader.as_raw_fd(), Ordering::SeqCst);
        Ok(Self {
            reader,
            _owner: owner,
            pid: pid.to_owned(),
        })
    }

    pub fn wait(&self, duration: Duration, events: bool) -> i32 {
        let fd = self.reader.as_raw_fd();
        #[cfg(target_os = "macos")]
        let change = unsafe { capy_wait(fd, duration.as_secs_f64(), events) };
        #[cfg(not(target_os = "macos"))]
        let change = {
            let _ = events;
            -1
        };
        if change < 0 {
            let mut poll = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            unsafe {
                libc::poll(&mut poll, 1, duration.as_millis().max(1) as i32);
            }
        }
        let mut buf = [0; 64];
        while let Ok(n) = (&self.reader).read(&mut buf) {
            if n == 0 {
                break;
            }
            for command in &buf[..n] {
                match command {
                    b'F' => FLUSH_REQUESTED.store(true, Ordering::SeqCst),
                    b'R' => RELOAD_REQUESTED.store(true, Ordering::SeqCst),
                    b'S' => SHOULD_TERMINATE.store(true, Ordering::SeqCst),
                    b'A' => REQUEST_AX_PERMISSION.store(true, Ordering::SeqCst),
                    b'P' => REQUEST_SCREEN_PERMISSION.store(true, Ordering::SeqCst),
                    b'C' => CHECK_PERMISSIONS.store(true, Ordering::SeqCst),
                    _ => {} // wake only (maintenance or external signal)
                }
            }
        }
        change.max(0)
    }
}
impl Drop for Wakeup {
    fn drop(&mut self) {
        WRITE_FD.store(-1, Ordering::SeqCst);
        let _ = fs::remove_file(self.pid.with_extension("fifo"));
        let _ = fs::remove_file(&self.pid);
        #[cfg(target_os = "macos")]
        unsafe {
            capy_wait(-1, 0., false);
        }
    }
}

// Serialize the CLI request slot. The daemon snapshots its nonce *before*
// committing. Even coalesced flush requests cannot acknowledge a later read.
pub(super) fn request(pid_file: &Path, pid: i32) -> Result<()> {
    let slot = pid_file.with_extension("request");
    let mut file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&slot)?;
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match file.try_lock() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(10))
            }
            Err(e) => return Err(e.into()),
        }
    }
    let nonce = format!(
        "{}-{}",
        std::process::id(),
        Local::now().timestamp_nanos_opt().unwrap_or_default()
    );
    file.set_len(0)?;
    file.write_all(nonce.as_bytes())?;
    anyhow::ensure!(read_running_pid(pid_file) == Some(pid), "daemon stopped");
    send(pid_file, b'F')?;
    let ack = pid_file.with_extension("ack");
    loop {
        if let Ok(value) = fs::read_to_string(&ack) {
            if value == nonce {
                return Ok(());
            }
            if value == format!("error-{nonce}") {
                anyhow::bail!("database write failed");
            }
        }
        anyhow::ensure!(
            Instant::now() < deadline,
            "no acknowledgement within 3 seconds"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

pub(super) fn acknowledge(pid: &Path, nonce: String, success: bool) -> Result<()> {
    if nonce.is_empty()
        || nonce.len() > 64
        || !nonce.bytes().all(|b| b.is_ascii_digit() || b == b'-')
    {
        return Ok(());
    }
    let value = if success {
        nonce
    } else {
        format!("error-{nonce}")
    };
    let tmp = pid.with_extension("ack.tmp");
    fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&tmp)
        .and_then(|mut f| std::io::Write::write_all(&mut f, value.as_bytes()))?;
    fs::rename(tmp, pid.with_extension("ack"))?;
    Ok(())
}
