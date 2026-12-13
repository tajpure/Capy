//! The daemon owns the writer lock from startup through its final flush.
//! A maintenance request holds the gate until the caller releases both locks.
//! Kernel locks are released on process exit, including abnormal exit.
use crate::config::CapyPaths;
use crate::daemon::read_running_pid;
use anyhow::{ensure, Context, Result};
use std::fs::{self, File, TryLockError};
use std::os::unix::fs::OpenOptionsExt;
use std::time::{Duration, Instant};

fn open(paths: &CapyPaths, name: &str) -> Result<File> {
    Ok(File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(paths.data_dir.join(name))?)
}

pub struct Maintenance {
    _writer: File,
    _gate: File,
}

impl Maintenance {
    pub fn enter(paths: &CapyPaths) -> Result<Self> {
        let gate = open(paths, "maintenance.lock")?;
        gate.try_lock()
            .context("Another Capy maintenance operation is in progress")?;
        let writer = open(paths, "capture.lock")?;
        if read_running_pid(&paths.pid_file).is_some() {
            crate::daemon::wake_for_maintenance(&paths.pid_file)?;
        }
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match writer.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(25))
                }
                Err(e) => return Err(e).context("Timed out waiting for capyd to finish flushing"),
            }
        }
        ensure!(
            !paths.data_dir.join("flush.failed").exists(),
            "capyd could not flush its current session. Check capyd.log"
        );
        Ok(Self {
            _writer: writer,
            _gate: gate,
        })
    }
}

pub(crate) struct CaptureLease {
    gate: File,
    writer: File,
    failed: std::path::PathBuf,
}

impl CaptureLease {
    pub fn acquire(paths: &CapyPaths) -> Result<Self> {
        let gate = open(paths, "maintenance.lock")?;
        gate.lock_shared()?;
        let writer = open(paths, "capture.lock")?;
        writer
            .try_lock()
            .context("Another daemon owns this data directory")?;
        let failed = paths.data_dir.join("flush.failed");
        let _ = fs::remove_file(&failed);
        gate.unlock()?;
        Ok(Self {
            gate,
            writer,
            failed,
        })
    }

    pub fn yield_if_requested(&self, flush: impl FnOnce() -> Result<Option<i64>>) -> Result<()> {
        match self.gate.try_lock_shared() {
            Ok(()) => self.gate.unlock()?,
            Err(TryLockError::WouldBlock) => {
                if let Err(err) = flush() {
                    fs::write(&self.failed, b"failed")?;
                    eprintln!("[capyd] maintenance flush failed: {err:#}");
                }
                self.writer.unlock()?;
                self.gate.lock_shared()?;
                self.writer.lock()?;
                self.gate.unlock()?;
                let _ = fs::remove_file(&self.failed);
            }
            Err(e) => return Err(e.into()),
        }
        Ok(())
    }
}
