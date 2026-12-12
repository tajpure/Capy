use crate::bridge::{decode_hex, CaptureProvider};
use crate::config::{CapyConfig, CapyPaths};
use crate::db::{compress_ocr_boxes, CapyDb, NewFrame};
use crate::pipeline::CleaningPipeline;
use crate::privacy::{evaluate_privacy, extract_context_anchor, PrivacyDecision};
use anyhow::{Context, Result};
use chrono::{DateTime, Local};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

static SHOULD_TERMINATE: AtomicBool = AtomicBool::new(false);
static FLUSH_REQUESTED: AtomicBool = AtomicBool::new(false);
static RELOAD_REQUESTED: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_termination_signal(_sig: libc::c_int) {
    SHOULD_TERMINATE.store(true, Ordering::SeqCst);
}

extern "C" fn handle_flush_signal(_sig: libc::c_int) {
    FLUSH_REQUESTED.store(true, Ordering::SeqCst);
}

extern "C" fn handle_reload_signal(_sig: libc::c_int) {
    RELOAD_REQUESTED.store(true, Ordering::SeqCst);
}

pub fn install_signal_handlers() {
    SHOULD_TERMINATE.store(false, Ordering::SeqCst);
    FLUSH_REQUESTED.store(false, Ordering::SeqCst);
    RELOAD_REQUESTED.store(false, Ordering::SeqCst);
    unsafe {
        libc::signal(
            libc::SIGTERM,
            handle_termination_signal as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGINT,
            handle_termination_signal as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGUSR1,
            handle_flush_signal as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGHUP,
            handle_reload_signal as *const () as libc::sighandler_t,
        );
    }
}

/// Signal the running `capyd` daemon via `SIGUSR1` to immediately flush any buffered L4 session
/// into SQLite before an MCP or CLI read, ensuring zero-latency visibility of recent screens.
pub fn request_daemon_flush(pid_file: &Path) {
    if let Some(pid) = read_running_pid(pid_file) {
        let rc = unsafe { libc::kill(pid, libc::SIGUSR1) };
        if rc == 0 {
            thread::sleep(Duration::from_millis(75));
        }
    }
}

/// Signal the running `capyd` daemon via `SIGHUP` to immediately hot-reload `config.toml`
/// (retention days, monitoring schedule, privacy rules, etc.). Returns `true` if signaled.
pub fn request_daemon_reload(pid_file: &Path) -> bool {
    if let Some(pid) = read_running_pid(pid_file) {
        let rc = unsafe { libc::kill(pid, libc::SIGHUP) };
        return rc == 0;
    }
    false
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TickOutcome {
    Captured {
        boxes_count: usize,
        flushed_sessions: usize,
    },
    SkippedIdle,
    SkippedPrivacy(&'static str),
    PausedPrivacy(&'static str),
    SkippedStaticDiff,
    SkippedFullscreenVideo,
    SkippedHighMotionBackoff,
    PermissionDenied,
}

pub struct DaemonEngine<P: CaptureProvider> {
    pub config: CapyConfig,
    pub paths: CapyPaths,
    pub db: CapyDb,
    pub provider: P,
    pipeline: CleaningPipeline,
    prev_signature: Option<Vec<u8>>,
    last_window_key: Option<(String, String)>,
    same_window_ocr_streak: u32,
    high_motion_streak: u32,
    backoff_remaining: u32,
    last_purge_ts: i64,
    last_wal_checkpoint_ts: i64,
    last_config_mtime: Option<SystemTime>,
}

impl<P: CaptureProvider> DaemonEngine<P> {
    pub fn new(config: CapyConfig, paths: CapyPaths, db: CapyDb, provider: P) -> Self {
        let last_config_mtime = fs::metadata(&paths.config_file)
            .and_then(|m| m.modified())
            .ok();
        Self {
            config,
            paths,
            db,
            provider,
            pipeline: CleaningPipeline::new(),
            prev_signature: None,
            last_window_key: None,
            same_window_ocr_streak: 0,
            high_motion_streak: 0,
            backoff_remaining: 0,
            last_purge_ts: 0,
            last_wal_checkpoint_ts: 0,
            last_config_mtime,
        }
    }

    /// Hot-reload `config.toml` if its modification time changed or when `force` is true (e.g. SIGHUP).
    /// If `retention_days` decreased, immediately purges newly expired visual/audio chunks.
    pub fn reload_config_if_needed(&mut self, force: bool, now_ts: i64) -> bool {
        let current_mtime = fs::metadata(&self.paths.config_file)
            .and_then(|m| m.modified())
            .ok();
        if !force && current_mtime == self.last_config_mtime {
            return false;
        }
        if !self.paths.config_file.exists() {
            return false;
        }
        match CapyConfig::load_or_create(&self.paths.config_file) {
            Ok(new_cfg) => {
                let prev_retention = self.config.retention_days;
                self.config = new_cfg;
                self.last_config_mtime = current_mtime;
                eprintln!(
                    "[capyd] reloaded config (retention={}d, schedule_enabled={}, hours={}-{}, weekdays_only={})",
                    self.config.retention_days,
                    self.config.work_schedule.enabled,
                    self.config.work_schedule.start_time,
                    self.config.work_schedule.end_time,
                    self.config.work_schedule.weekdays_only
                );
                if self.config.retention_days < prev_retention {
                    let _ = self
                        .db
                        .purge_expired_media(self.config.retention_days, now_ts);
                    self.last_purge_ts = now_ts;
                }
                true
            }
            Err(err) => {
                self.last_config_mtime = current_mtime;
                eprintln!("[capyd] failed to reload config (keeping active config): {:#}", err);
                false
            }
        }
    }

    /// Execute one deterministic sampling cycle:
    /// Metadata Poll -> Privacy Circuit Breaker -> Idle Gate -> L1 Frame Diff / Motion Backoff -> Vision OCR -> L2/L3/L4 -> SQLite
    pub fn tick(&mut self, now: DateTime<Local>) -> Result<TickOutcome> {
        let now_ts = now.timestamp();

        // Hot-reload config.toml if modified on disk
        self.reload_config_if_needed(false, now_ts);

        // Run configurable auto-wipe loop on startup and every 30 minutes
        if now_ts - self.last_purge_ts >= 1800 {
            let _ = self
                .db
                .purge_expired_media(self.config.retention_days, now_ts);
            self.last_purge_ts = now_ts;
        }

        // Run passive WAL checkpoint every 5 minutes so capy.db-wal stays compact
        if now_ts - self.last_wal_checkpoint_ts >= 300 {
            self.db.checkpoint_wal_passive();
            self.last_wal_checkpoint_ts = now_ts;
        }

        let ctx = self.provider.poll_context()?;

        // 1. Paranoid Privacy & Security Circuit Breaker (runs BEFORE capturing a single pixel!)
        match evaluate_privacy(&self.config, &ctx, now) {
            PrivacyDecision::Pause(reason) => {
                self.flush_to_db(now_ts)?;
                self.prev_signature = None;
                self.same_window_ocr_streak = 0;
                self.backoff_remaining = 0;
                return Ok(TickOutcome::PausedPrivacy(reason));
            }
            PrivacyDecision::Skip(reason) => {
                self.flush_to_db(now_ts)?;
                self.prev_signature = None;
                self.same_window_ocr_streak = 0;
                self.backoff_remaining = 0;
                return Ok(TickOutcome::SkippedPrivacy(reason));
            }
            PrivacyDecision::Allow => {}
        }

        // Reset same-window adaptive backoff immediately whenever user switches app or window
        let cur_window_key = (
            ctx.app_bundle_id.clone(),
            ctx.window_title.clone().unwrap_or_default(),
        );
        if self.last_window_key.as_ref() != Some(&cur_window_key) {
            self.last_window_key = Some(cur_window_key);
            self.same_window_ocr_streak = 0;
            self.high_motion_streak = 0;
            self.backoff_remaining = 0;
            self.prev_signature = None;
        }

        // 2. L1 User Idle Event Gating (0 CPU/OCR when staring / away from Mac)
        if ctx.idle_seconds >= self.config.idle_threshold_secs {
            self.flush_to_db(now_ts)?;
            return Ok(TickOutcome::SkippedIdle);
        }

        // 3. L1 Adaptive Backoff (cools down CPU/ANE on continuously refreshing windows like Activity Monitor or logs)
        if self.backoff_remaining > 0 {
            self.backoff_remaining -= 1;
            return Ok(TickOutcome::SkippedHighMotionBackoff);
        }

        let snapshot_path: Option<PathBuf> = if self.config.retention_days > 0 {
            let day_folder = now.format("%Y-%m-%d").to_string();
            let file_name = format!("frame_{}_{}.heic", now_ts, now.timestamp_subsec_millis());
            Some(self.paths.chunks_dir.join(day_folder).join(file_name))
        } else {
            None
        };

        let use_fast_ocr = self.config.ocr_level.eq_ignore_ascii_case("fast");

        let capture = self.provider.capture_and_ocr(
            self.prev_signature.as_deref(),
            self.config.min_frame_diff_ratio,
            self.config.fullscreen_video_diff_ratio,
            ctx.is_fullscreen,
            use_fast_ocr,
            ctx.window_bounds,
            snapshot_path.as_deref(),
        )?;

        if !capture.signature_hex.is_empty() {
            self.prev_signature = decode_hex(&capture.signature_hex);
        }

        match capture.status.as_str() {
            "permission_denied" => {
                return Ok(TickOutcome::PermissionDenied);
            }
            "skipped_static" => {
                self.high_motion_streak = 0;
                self.same_window_ocr_streak = 0;
                // Auto-flush buffered content after 20s of quiet reading on the same screen
                if self.pipeline.secs_since_last_update(now_ts).unwrap_or(0) >= 20 {
                    self.flush_to_db(now_ts)?;
                }
                return Ok(TickOutcome::SkippedStaticDiff);
            }
            "skipped_fullscreen_video" => {
                self.high_motion_streak = self.high_motion_streak.saturating_add(1);
                self.backoff_remaining = 2;
                return Ok(TickOutcome::SkippedFullscreenVideo);
            }
            "ok" => {}
            _ => {
                return Ok(TickOutcome::SkippedStaticDiff);
            }
        }

        // Track consecutive OCR runs on the same window (e.g. Activity Monitor / tailing logs) for adaptive L1 backoff
        self.same_window_ocr_streak = self.same_window_ocr_streak.saturating_add(1);
        if self.same_window_ocr_streak >= 6 {
            self.backoff_remaining = 3; // Stretch 3s -> 12s while same noisy window keeps refreshing
        } else if self.same_window_ocr_streak >= 3 {
            self.backoff_remaining = 2; // Stretch 3s -> 9s
        } else if capture.diff_ratio > 0.50 {
            self.high_motion_streak = self.high_motion_streak.saturating_add(1);
            if self.high_motion_streak >= 2 {
                self.backoff_remaining = 1;
            }
        } else {
            self.high_motion_streak = 0;
        }

        let boxes_count = capture.boxes.len();
        let anchor = extract_context_anchor(&ctx);

        let frame_record = if self.config.retention_days > 0 {
            if let Some(snap_path) = snapshot_path {
                let zstd_boxes = if capture.boxes.is_empty() {
                    None
                } else {
                    compress_ocr_boxes(&capture.boxes).ok()
                };
                let recorded_path = if capture.snapshot_saved {
                    snap_path.to_string_lossy().into_owned()
                } else {
                    String::new()
                };
                if !recorded_path.is_empty() || zstd_boxes.is_some() {
                    Some(NewFrame {
                        video_chunk_path: recorded_path,
                        frame_offset_ms: 0,
                        ocr_boxes_zstd: zstd_boxes,
                        captured_at: now_ts,
                    })
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        let batches = self.pipeline.ingest_frame(
            now_ts,
            &ctx.app_bundle_id,
            &ctx.app_name,
            ctx.window_title.as_deref(),
            ctx.url.as_deref(),
            anchor.as_deref(),
            &capture.boxes,
            frame_record,
        );

        let mut flushed_count = 0;
        for batch in batches {
            self.db
                .insert_session_with_frames(&batch.session, &batch.frames)?;
            flushed_count += 1;
        }

        Ok(TickOutcome::Captured {
            boxes_count,
            flushed_sessions: flushed_count,
        })
    }

    pub fn flush_to_db(&mut self, now_ts: i64) -> Result<Option<i64>> {
        if let Some(batch) = self.pipeline.flush(now_ts) {
            let id = self
                .db
                .insert_session_with_frames(&batch.session, &batch.frames)?;
            return Ok(Some(id));
        }
        Ok(None)
    }

    pub fn run_forever(&mut self) -> Result<()> {
        install_signal_handlers();
        self.paths.ensure_dirs()?;

        let my_pid = std::process::id();
        fs::write(&self.paths.pid_file, format!("{}\n", my_pid))
            .with_context(|| format!("Failed to write PID file {}", self.paths.pid_file.display()))?;

        let interval = Duration::from_millis(self.config.capture_interval_ms.max(2000));
        eprintln!(
            "[capyd] started (pid={}, interval={}ms, retention={}d, db={})",
            my_pid,
            interval.as_millis(),
            self.config.retention_days,
            self.paths.db_file.display()
        );

        let mut warned_permission = false;

        while !SHOULD_TERMINATE.load(Ordering::SeqCst) {
            if RELOAD_REQUESTED.swap(false, Ordering::SeqCst) {
                self.reload_config_if_needed(true, Local::now().timestamp());
            }
            if FLUSH_REQUESTED.swap(false, Ordering::SeqCst) {
                let _ = self.flush_to_db(Local::now().timestamp());
            }

            let interval = Duration::from_millis(self.config.capture_interval_ms.max(2000));
            let tick_start = Instant::now();
            match self.tick(Local::now()) {
                Ok(TickOutcome::PermissionDenied) => {
                    if !warned_permission {
                        eprintln!(
                            "[capyd] Screen Recording permission not yet granted. Waiting silently..."
                        );
                        warned_permission = true;
                    }
                }
                Ok(_) => {
                    warned_permission = false;
                }
                Err(err) => {
                    eprintln!("[capyd] tick error: {:#}", err);
                }
            }

            let elapsed = tick_start.elapsed();
            if elapsed < interval {
                let remaining = interval - elapsed;
                let slice = Duration::from_millis(50);
                let mut slept = Duration::ZERO;
                while slept < remaining && !SHOULD_TERMINATE.load(Ordering::SeqCst) {
                    if RELOAD_REQUESTED.swap(false, Ordering::SeqCst) {
                        self.reload_config_if_needed(true, Local::now().timestamp());
                    }
                    if FLUSH_REQUESTED.swap(false, Ordering::SeqCst) {
                        let _ = self.flush_to_db(Local::now().timestamp());
                    }
                    let step = slice.min(remaining - slept);
                    thread::sleep(step);
                    slept += step;
                }
            }
        }

        let shutdown_ts = Local::now().timestamp();
        if let Ok(Some(flushed_id)) = self.flush_to_db(shutdown_ts) {
            eprintln!("[capyd] flushed active session #{} on shutdown", flushed_id);
        }
        let _ = fs::remove_file(&self.paths.pid_file);
        eprintln!("[capyd] stopped cleanly");
        Ok(())
    }
}

/// Check if `capyd` is currently alive; cleans up stale PID file if process exited.
pub fn read_running_pid(pid_file: &Path) -> Option<i32> {
    let raw = fs::read_to_string(pid_file).ok()?;
    let pid: i32 = raw.trim().parse().ok()?;
    if pid <= 0 {
        return None;
    }
    let alive = unsafe { libc::kill(pid, 0) == 0 };
    if alive {
        Some(pid)
    } else {
        let _ = fs::remove_file(pid_file);
        None
    }
}

/// Query exact resident memory (RSS in bytes) of a running macOS process via `proc_pidinfo`.
pub fn process_rss_bytes(pid: i32) -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        unsafe {
            let mut info: libc::proc_taskinfo = std::mem::zeroed();
            let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
            let ret = libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTASKINFO,
                0,
                &mut info as *mut _ as *mut libc::c_void,
                size,
            );
            if ret == size {
                return Some(info.pti_resident_size);
            }
        }
        None
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = pid;
        None
    }
}
