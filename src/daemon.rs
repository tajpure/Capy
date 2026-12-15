mod process;
pub use process::{
    active_daemon_pid, process_resource_usage, process_rss_bytes, read_running_pid,
    rotate_log_if_oversized, ProcessResourceUsage, MAX_DAEMON_LOG_BYTES,
};
mod control;
mod metrics;
mod status;
use crate::bridge::{CaptureProvider, CaptureRequest, VisibleText};
use crate::config::{CaptureMode, CapyConfig, CapyPaths};
use crate::db::{compress_ocr_boxes, dir_size_bytes, CapyDb, NewFrame};
use crate::pipeline::{CleaningPipeline, FlushedSessionBatch, Observation};
use crate::privacy::{evaluate_privacy, PrivacyDecision};
use anyhow::{Context, Result};
use chrono::{DateTime, Local, TimeZone};
pub use metrics::CaptureMetrics;
use serde::{Deserialize, Serialize};
use status::{Heartbeat, State, StatusOverview};
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

static SHOULD_TERMINATE: AtomicBool = AtomicBool::new(false);
static FLUSH_REQUESTED: AtomicBool = AtomicBool::new(false);
static RELOAD_REQUESTED: AtomicBool = AtomicBool::new(false);
static REQUEST_SCREEN_PERMISSION: AtomicBool = AtomicBool::new(false);
static REQUEST_AX_PERMISSION: AtomicBool = AtomicBool::new(false);
static CHECK_PERMISSIONS: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_termination_signal(_sig: libc::c_int) {
    SHOULD_TERMINATE.store(true, Ordering::SeqCst);
    control::wake();
}

extern "C" fn handle_flush_signal(_sig: libc::c_int) {
    FLUSH_REQUESTED.store(true, Ordering::SeqCst);
    control::wake();
}

extern "C" fn handle_reload_signal(_sig: libc::c_int) {
    RELOAD_REQUESTED.store(true, Ordering::SeqCst);
    control::wake();
}

fn install_signal_handlers() {
    SHOULD_TERMINATE.store(false, Ordering::SeqCst);
    FLUSH_REQUESTED.store(false, Ordering::SeqCst);
    RELOAD_REQUESTED.store(false, Ordering::SeqCst);
    REQUEST_SCREEN_PERMISSION.store(false, Ordering::SeqCst);
    REQUEST_AX_PERMISSION.store(false, Ordering::SeqCst);
    CHECK_PERMISSIONS.store(false, Ordering::SeqCst);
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

/// Ask the running daemon to immediately flush any buffered L4 session
/// into SQLite before a CLI read. Read-only MCP queries leave the active session intact.
pub fn request_daemon_flush(pid_file: &Path) {
    if let Some(pid) = read_running_pid(pid_file) {
        if let Err(err) = control::request(pid_file, pid) {
            eprintln!("Capy could not confirm a flush ({err}). Showing committed history only.");
        }
    }
}

/// Ask the running daemon to immediately hot-reload `config.toml`
/// (retention days, monitoring schedule, privacy rules, etc.). Returns `true` if signaled.
pub fn request_daemon_reload(pid_file: &Path) -> bool {
    read_running_pid(pid_file).is_some() && control::send(pid_file, b'R').is_ok()
}
pub fn request_daemon_stop(pid_file: &Path) -> Result<()> {
    control::send(pid_file, b'S')
}
pub fn request_daemon_accessibility_permission(pid_file: &Path) -> Result<()> {
    control::send(pid_file, b'A')
}
pub fn request_daemon_screen_permission(pid_file: &Path) -> Result<()> {
    control::send(pid_file, b'P')
}
pub fn request_daemon_permission_check(pid_file: &Path) -> Result<()> {
    control::send(pid_file, b'C')
}
pub(crate) fn wake_for_maintenance(pid_file: &Path) -> Result<()> {
    control::send(pid_file, b'M')
}

pub use status::{read_daemon_permissions, DaemonStatusSnapshot};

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
    NoText,
    SkippedFullscreenVideo,
    SkippedHighMotionBackoff,
    PermissionDenied,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartupPermissionMode {
    None,
    CheckOnly,
    PromptAll,
}

/// Shared startup path for capyd, services and capy start --foreground.
pub fn run_capture(paths: CapyPaths, request_permissions: bool) -> Result<()> {
    run_capture_with_mode(
        paths,
        if request_permissions {
            StartupPermissionMode::PromptAll
        } else {
            StartupPermissionMode::None
        },
    )
}

pub fn run_capture_with_mode(paths: CapyPaths, mode: StartupPermissionMode) -> Result<()> {
    crate::macos_apps::ensure_menu_bar(&paths);
    let mut status = Heartbeat::default();
    status.publish(&paths.data_dir, State::Starting, 0, None);
    let init = || -> Result<_> { Ok((paths.initialize_config()?, CapyDb::open(&paths.db_file)?)) };
    let (config, db) = init().inspect_err(|_| {
        status.publish(&paths.data_dir, State::StartupFailed, 0, None);
    })?;
    let provider = crate::bridge::MacOSCaptureProvider::new();
    DaemonEngine::new(config, paths, db, provider).run_loop(mode)
}

type WindowKey = (String, String, Option<String>, Option<u32>, Option<String>);

pub struct DaemonEngine<P: CaptureProvider> {
    pub config: CapyConfig,
    pub paths: CapyPaths,
    pub db: CapyDb,
    pub provider: P,
    pipeline: CleaningPipeline,
    // At most two finished segments per tick. Retry before sampling again.
    pending: VecDeque<FlushedSessionBatch>,
    prev_signature: Option<Vec<u8>>,
    last_window_key: Option<WindowKey>,
    pub metrics: CaptureMetrics,
    ax_retry: Option<Instant>,
    last_capture: Option<Instant>,
    last_metrics: Option<Instant>,
    save_failed: bool,
    last_tick_idle: bool,
    empty_retry_at: Option<i64>,
    last_visible: Option<u64>,
    stable_text: u8,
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
            pending: VecDeque::new(),
            metrics: CaptureMetrics::default(),
            ax_retry: None,
            last_capture: None,
            last_metrics: None,
            save_failed: false,
            last_tick_idle: false,
            empty_retry_at: None,
            last_visible: None,
            stable_text: 0,
            prev_signature: None,
            last_window_key: None,
            high_motion_streak: 0,
            backoff_remaining: 0,
            last_purge_ts: 0,
            last_wal_checkpoint_ts: 0,
            last_config_mtime,
        }
    }

    /// Hot-reload `config.toml` if its modification time changed or when `force` is true (e.g. SIGHUP).
    /// If `retention_days` decreased, immediately purges newly expired visual chunks.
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
                let previous_image_days = self.config.image_days();
                if let Err(err) = self.flush_to_db(now_ts) {
                    eprintln!("[capyd] configuration flush failed: {err}");
                }
                self.reset_sampling();
                self.config = new_cfg;
                self.last_config_mtime = current_mtime;
                eprintln!(
                    "[capyd] reloaded config (retention={}d, schedule_enabled={}, hours={}-{}, weekdays_only={}, allow_apps={}, deny_apps={}, deny_titles={}, deny_urls={})",
                    self.config.retention_days,
                    self.config.work_schedule.enabled,
                    self.config.work_schedule.start_time,
                    self.config.work_schedule.end_time,
                    self.config.work_schedule.weekdays_only,
                    self.config.allow_apps.len(),
                    self.config.deny_apps.len(),
                    self.config.deny_window_titles.len(),
                    self.config.deny_url_keywords.len()
                );
                if self.config.image_days() < previous_image_days {
                    if let Err(err) = self.run_maintenance(now_ts) {
                        eprintln!("[capyd] retention failed: {err:#}");
                    }
                }
                self.last_purge_ts = 0;
                true
            }
            Err(err) => {
                self.last_config_mtime = current_mtime;
                eprintln!(
                    "[capyd] failed to reload config (keeping active config): {:#}",
                    err
                );
                false
            }
        }
    }

    fn reset_sampling(&mut self) {
        self.last_window_key = None;
        self.prev_signature = None;
        self.high_motion_streak = 0;
        self.backoff_remaining = 0;
        self.empty_retry_at = None;
        self.last_visible = None;
        self.stable_text = 0;
        self.ax_retry = None;
        self.last_capture = None;
    }

    fn pause(&mut self, ts: i64, outcome: TickOutcome) -> Result<TickOutcome> {
        self.reset_sampling();
        self.flush_to_db(ts)?;
        Ok(outcome)
    }

    fn commit_segments(&mut self) -> Result<Option<i64>> {
        let mut last = None;
        while let Some(batch) = self.pending.front() {
            let start = Instant::now();
            last = Some(
                self.db
                    .merge_or_write_capture(batch.existing, &batch.session, &batch.frames)
                    .inspect_err(|_| self.save_failed = true)?,
            );
            self.save_failed = false;
            self.pending.pop_front();
            self.metrics.commit.elapsed(start);
        }
        Ok(last)
    }

    fn checkpoint(&mut self) -> Result<Option<i64>> {
        let last = self.commit_segments()?;
        let start = Instant::now();
        let id = self
            .pipeline
            .checkpoint(&mut self.db)
            .inspect_err(|_| self.save_failed = true)?;
        if id.is_some() {
            self.save_failed = false;
            self.metrics.commit.elapsed(start);
        }
        Ok(id.or(last))
    }

    pub fn tick(&mut self, now: DateTime<Local>) -> Result<TickOutcome> {
        self.metrics.ticks += 1;
        let result = self.sample(now);
        self.last_tick_idle = matches!(
            result,
            Ok(TickOutcome::SkippedIdle
                | TickOutcome::PausedPrivacy(_)
                | TickOutcome::SkippedPrivacy(_))
        );
        match &result {
            Ok(TickOutcome::SkippedIdle) => self.metrics.idle += 1,
            Ok(TickOutcome::PausedPrivacy(_) | TickOutcome::SkippedPrivacy(_)) => {
                self.metrics.blocked += 1
            }
            Ok(TickOutcome::SkippedStaticDiff) => self.metrics.unchanged += 1,
            Ok(TickOutcome::NoText) => self.metrics.no_text += 1,
            Ok(TickOutcome::SkippedHighMotionBackoff | TickOutcome::SkippedFullscreenVideo) => {
                self.metrics.backoffs += 1
            }
            Ok(TickOutcome::PermissionDenied) => self.metrics.permission_denied += 1,
            Err(_) => {
                // An unsuccessful write or recognition must not make the
                // next identical observation look like a saved one.
                self.prev_signature = None;
                self.last_visible = None;
                self.metrics.failed += 1;
            }
            _ => {}
        }
        result
    }

    fn sample(&mut self, now: DateTime<Local>) -> Result<TickOutcome> {
        self.commit_segments()?;
        let now_ts = now.timestamp();
        if self.config.checkpoint_secs > 0
            && self.pipeline.dirty_since().is_some_and(|(first, _)| {
                now_ts.saturating_sub(first) >= self.config.checkpoint_secs as i64
            })
        {
            self.checkpoint()?;
        }

        // Hot-reload config.toml if modified on disk
        self.reload_config_if_needed(false, now_ts);

        // Run configurable auto-wipe loop on startup and every 30 minutes
        if now_ts - self.last_purge_ts >= 1800 {
            if let Err(err) = self.run_maintenance(now_ts) {
                eprintln!("[capyd] maintenance failed: {err:#}");
            }
            self.last_purge_ts = now_ts;
        }

        // Run passive WAL checkpoint every 5 minutes so capy.db-wal stays compact
        if now_ts - self.last_wal_checkpoint_ts >= 300 {
            self.db.checkpoint_wal_passive();
            self.last_wal_checkpoint_ts = now_ts;
        }

        if !crate::privacy::is_within_work_schedule(&self.config.work_schedule, now) {
            return self.pause(now_ts, TickOutcome::PausedPrivacy("outside_work_hours"));
        }
        let start = Instant::now();
        let state = self.provider.light_state();
        self.metrics.light_state.elapsed(start);
        if let Some((locked, idle)) = state {
            if locked {
                return self.pause(now_ts, TickOutcome::PausedPrivacy("screen_locked"));
            }
            if idle >= self.config.idle_threshold_secs {
                return self.pause(now_ts, TickOutcome::SkippedIdle);
            }
        }
        let start = Instant::now();
        let ctx = if self.config.capture_mode == CaptureMode::Lite {
            self.provider.poll_lite_context()?
        } else {
            self.provider.poll_context()?
        };
        self.metrics.window.elapsed(start);
        let browser = self.provider.timings()[0];
        if browser > 0 {
            self.metrics.browser.observe(browser);
        }
        match evaluate_privacy(&self.config, &ctx, now) {
            PrivacyDecision::Pause(reason) => {
                return self.pause(now_ts, TickOutcome::PausedPrivacy(reason))
            }
            PrivacyDecision::Skip(reason) => {
                return self.pause(now_ts, TickOutcome::SkippedPrivacy(reason))
            }
            PrivacyDecision::Allow => {}
        }
        if ctx.idle_seconds >= self.config.idle_threshold_secs {
            return self.pause(now_ts, TickOutcome::SkippedIdle);
        }
        let id = self.provider.window_id();
        if id == Some(0) {
            self.metrics.scope_skips += 1;
            return self.pause(now_ts, TickOutcome::SkippedPrivacy("window_unavailable"));
        }
        let key = (
            ctx.app_bundle_id.clone(),
            ctx.window_title.clone().unwrap_or_default(),
            ctx.url.clone(),
            id,
            ctx.document_path.clone(),
        );
        if self.last_window_key.as_ref() != Some(&key) {
            if self.last_window_key.is_some() {
                self.flush_to_db(now_ts)?;
            }
            self.reset_sampling();
            self.last_window_key = Some(key);
        }
        if self.backoff_remaining > 0 {
            self.backoff_remaining -= 1;
            return Ok(TickOutcome::SkippedHighMotionBackoff);
        }

        let mode = self.config.capture_mode;
        let regional = mode == CaptureMode::Balanced && self.config.balanced_region_ocr;
        let spatial = mode == CaptureMode::Full || regional;
        let mut ax_text = None;
        if mode != CaptureMode::Legacy && self.ax_retry.is_none_or(|next| Instant::now() >= next) {
            let start = Instant::now();
            let result = if spatial {
                self.provider.visible_layout()?
            } else {
                self.provider.visible_text()?
            };
            self.metrics.ax.elapsed(start);
            match &result {
                VisibleText::Text(text) if !text.trim().is_empty() => ax_text = Some(result),
                VisibleText::Layout(layout)
                    if layout.lines.iter().any(|l| !l.text.trim().is_empty()) =>
                {
                    ax_text = Some(result)
                }
                VisibleText::Blocked => {
                    return self.pause(now_ts, TickOutcome::SkippedPrivacy("ax_scope"))
                }
                VisibleText::Timeout => {
                    self.metrics.ax_timeouts += 1;
                    self.ax_retry = Some(Instant::now() + Duration::from_secs(30))
                }
                _ => {}
            }
        }
        let ax_hash = ax_text.as_ref().map(VisibleText::fingerprint);
        if !spatial && mode != CaptureMode::Legacy {
            if let Some(text) = ax_text.as_ref() {
                if !self.provider.context_valid(&ctx)? {
                    return self.pause(now_ts, TickOutcome::SkippedPrivacy("window_changed"));
                }
                self.metrics.ax_hits += 1;
                if self.last_visible == ax_hash {
                    self.stable_text = self.stable_text.saturating_add(1);
                    self.pipeline.observe_static(now_ts);
                    return Ok(TickOutcome::SkippedStaticDiff);
                }
                self.last_visible = ax_hash;
                self.stable_text = 0;
                self.prev_signature = None;
                self.high_motion_streak = 0;
                self.empty_retry_at = None;
                self.last_capture = Some(Instant::now());
                return self.ingest(now_ts, &ctx, &[], None, Some(text));
            }
            self.stable_text = 0;
            self.last_visible = None;
            if mode == CaptureMode::Lite {
                self.metrics.scope_skips += 1;
                return Ok(TickOutcome::SkippedPrivacy("ax_unavailable"));
            }
        }

        let mut covered_rects = Vec::new();
        if let Some(VisibleText::Layout(layout)) = &ax_text {
            if regional && ctx.app_bundle_id == "com.apple.TextEdit" {
                covered_rects.extend(
                    layout
                        .lines
                        .iter()
                        .filter(|l| l.coverage_safe)
                        .filter_map(|l| l.rect),
                );
            }
        }
        let snapshot_path: Option<PathBuf> = if self.config.save_images() {
            let day_folder = now.format("%Y-%m-%d").to_string();
            let file_name = format!("frame_{}_{}.heic", now_ts, now.timestamp_subsec_millis());
            Some(self.paths.chunks_dir.join(day_folder).join(file_name))
        } else {
            None
        };

        let use_fast_ocr = self.config.ocr_level.eq_ignore_ascii_case("fast");

        let mut snapshot = Vec::new();
        if self.empty_retry_at.is_some_and(|at| now_ts >= at) {
            self.prev_signature = None;
            self.empty_retry_at = None;
        }
        let start = Instant::now();
        self.last_capture = Some(start);
        let capture = self.provider.capture_and_ocr(CaptureRequest {
            prev_signature: self.prev_signature.as_deref(),
            // A motion sample is useful for detecting continued video, but
            // the first settled page still needs its own recognition pass.
            // A one-character edit can fall below the image diff threshold.
            min_diff_ratio: if self.high_motion_streak > 0 || ax_hash != self.last_visible {
                0.0
            } else {
                self.config.min_frame_diff_ratio
            },
            high_motion_ratio: self.config.fullscreen_video_diff_ratio,
            is_fullscreen: ctx.is_fullscreen,
            use_fast_ocr,
            has_visible_text: ax_text.is_some(),
            covered_rects: &covered_rects,
            window_bounds: ctx.window_bounds,
            snapshot: snapshot_path.as_ref().map(|_| &mut snapshot),
        })?;

        self.metrics.capture.elapsed(start);
        let times = self.provider.timings();
        for (stage, elapsed) in [
            &mut self.metrics.screenshot,
            &mut self.metrics.diff,
            &mut self.metrics.vision,
            &mut self.metrics.encoding,
        ]
        .into_iter()
        .zip(&times[1..])
        {
            if *elapsed > 0 {
                stage.observe(*elapsed);
            }
        }

        match capture.status.as_str() {
            "permission_denied" => {
                return self.pause(now_ts, TickOutcome::PermissionDenied);
            }
            "skipped_static" => {
                self.high_motion_streak = 0;
                if self.empty_retry_at.is_some() {
                    return Ok(TickOutcome::NoText);
                }
                if self.pipeline.has_active_buffer() {
                    if !self.provider.context_valid(&ctx)? {
                        return self.pause(now_ts, TickOutcome::SkippedPrivacy("window_changed"));
                    }
                    self.pipeline.observe_static(now_ts);
                }
                // Auto-flush buffered content after 20s of quiet reading on the same screen
                if self.pipeline.secs_since_last_update(now_ts).unwrap_or(0) >= 20 {
                    self.flush_to_db(now_ts)?;
                }
                return Ok(TickOutcome::SkippedStaticDiff);
            }
            "skipped_fullscreen_video" => {
                // One large transition can be a page turn or theme switch.
                // Only sustained fullscreen motion warrants skipping ticks.
                self.prev_signature = self.provider.take_signature();
                self.high_motion_streak = self.high_motion_streak.saturating_add(1);
                if self.high_motion_streak >= 3 {
                    self.backoff_remaining = 1;
                }
                return Ok(TickOutcome::SkippedFullscreenVideo);
            }
            "scope_unavailable" => {
                self.metrics.scope_skips += 1;
                return self.pause(now_ts, TickOutcome::SkippedPrivacy("window_unavailable"));
            }
            "ok_regions" if !covered_rects.is_empty() => self.metrics.region_ocr_hits += 1,
            "ok" if !covered_rects.is_empty() => self.metrics.region_ocr_fallbacks += 1,
            "ok" => {}
            _ => anyhow::bail!("Frame capture failed"),
        }
        if !self.provider.context_valid(&ctx)? {
            return self.pause(now_ts, TickOutcome::SkippedPrivacy("window_changed"));
        }
        // Same document title and window ID do not prove that the visible
        // range or content stayed unchanged during screenshot and OCR.
        if let Some(before @ VisibleText::Layout(_)) = &ax_text {
            let start = Instant::now();
            let after = self.provider.visible_layout()?;
            self.metrics.ax.elapsed(start);
            if before != &after {
                self.metrics.ax_layout_changes += 1;
                return self.pause(now_ts, TickOutcome::SkippedPrivacy("ax_changed"));
            }
        }
        self.high_motion_streak = 0;
        self.prev_signature = self.provider.take_signature();
        self.last_visible = ax_hash;
        if ax_text.is_some() {
            self.metrics.ax_hits += 1;
        } else if capture.boxes.is_empty() {
            // Retry once promptly, then let genuinely blank screens rest.
            if self.empty_retry_at.is_none() {
                self.prev_signature = None;
                self.empty_retry_at = Some(now_ts + 30);
            }
            // Do not split the active session on a missing OCR anchor.
            return Ok(TickOutcome::NoText);
        }
        self.empty_retry_at = None;

        let frame_record = if let Some(snap_path) = snapshot_path {
            let ocr_boxes_zstd = if capture.boxes.is_empty() {
                None
            } else {
                compress_ocr_boxes(&capture.boxes).ok()
            };
            let video_chunk_path = if !snapshot.is_empty() {
                self.db.save_snapshot(&snap_path, &snapshot)?;
                snap_path.to_string_lossy().into_owned()
            } else {
                String::new()
            };
            (!video_chunk_path.is_empty() || ocr_boxes_zstd.is_some()).then_some(NewFrame {
                video_chunk_path,
                frame_offset_ms: 0,
                ocr_boxes_zstd,
                captured_at: now_ts,
            })
        } else {
            None
        };

        self.ingest(now_ts, &ctx, &capture.boxes, frame_record, ax_text.as_ref())
    }

    fn ingest(
        &mut self,
        now_ts: i64,
        ctx: &crate::bridge::ContextSnapshot,
        boxes: &[crate::bridge::OcrBox],
        frame_record: Option<NewFrame>,
        ax_text: Option<&VisibleText>,
    ) -> Result<TickOutcome> {
        let start = Instant::now();
        let stored = frame_record
            .as_ref()
            .map(|f| f.video_chunk_path.clone())
            .filter(|p| !p.is_empty());
        let (anchor, pane_text) = crate::app_ocr::parse(ctx, boxes, &self.config.anchors);
        let boxes_count = boxes.len();
        self.pending.extend(self.pipeline.ingest_with_ax(
            Observation {
                now_ts,
                app_bundle_id: &ctx.app_bundle_id,
                app_name: &ctx.app_name,
                window_title: ctx.window_title.as_deref(),
                url: ctx.url.as_deref(),
                context_anchor: anchor.as_deref(),
                raw_boxes: boxes,
                frame_record,
                visible_text: pane_text.as_deref(),
            },
            ax_text,
        ));
        // A frame containing only filtered UI chrome has no owning session.
        if let Some(path) = stored {
            if !self.pipeline.has_active_buffer()
                && !self
                    .pending
                    .iter()
                    .any(|b| b.frames.iter().any(|f| f.video_chunk_path == path))
            {
                fs::remove_file(path)?;
            }
        }
        self.metrics.clean.elapsed(start);

        let flushed_count = self.pending.len();
        self.commit_segments()?;

        Ok(TickOutcome::Captured {
            boxes_count,
            flushed_sessions: flushed_count,
        })
    }

    pub fn flush_to_db(&mut self, now_ts: i64) -> Result<Option<i64>> {
        self.pipeline.finish_visit();
        let id = self.checkpoint()?;
        self.pipeline.flush(now_ts);
        Ok(id)
    }

    fn scheduled_backup(&mut self, now: i64) -> Result<()> {
        let hours = self.config.backup.interval_hours;
        if hours == 0 {
            return Ok(());
        }
        let dir = self
            .config
            .backup
            .directory
            .clone()
            .context("Set backup.directory")?;
        anyhow::ensure!(dir.is_absolute(), "backup.directory must be absolute");
        let stamp = self.paths.data_dir.join("last-backup");
        if let Ok(last) = fs::read_to_string(&stamp) {
            if let Ok(ts) = last.trim().parse::<i64>() {
                if now.saturating_sub(ts) < i64::from(hours) * 3600 {
                    return Ok(());
                }
            }
        }
        let password = std::env::var("CAPY_BACKUP_PASSWORD")
            .context("Scheduled backups require CAPY_BACKUP_PASSWORD in the daemon environment")?;
        self.flush_to_db(now)?;
        let target = dir.join(format!("capy-{now}.capybak"));
        self.db.backup(&self.paths, &target, Some(&password))?;
        fs::write(stamp, now.to_string())?;
        Ok(())
    }

    fn run_maintenance(&mut self, now: i64) -> Result<()> {
        if let Err(err) = self.scheduled_backup(now) {
            eprintln!("[capyd] scheduled backup failed: {err:#}");
        }
        let policy = &self.config.retention;
        if policy.log_days > 0 {
            let rotated = self.paths.log_file.with_extension("log.1");
            if rotated.try_exists()?
                && fs::metadata(&rotated)?.modified()?.elapsed()?.as_secs()
                    >= u64::from(policy.log_days) * 86400
            {
                fs::remove_file(rotated)?;
            }
        }
        self.db.apply_retention(
            self.config.image_days(),
            policy.text_days,
            u64::from(policy.max_storage_gb) * (1 << 30),
            now,
        )?;
        let _ = self.db.compact_cold_tier(policy.cold_after_days, now);
        Ok(())
    }

    pub fn run_forever(&mut self) -> Result<()> {
        self.run_loop(StartupPermissionMode::None)
    }

    fn collect_status_overview(&self, pid: u32) -> StatusOverview {
        let today_naive = Local::now()
            .date_naive()
            .and_hms_opt(0, 0, 0)
            .expect("valid midnight");
        let today_start_ts = Local
            .from_local_datetime(&today_naive)
            .earliest()
            .map(|dt| dt.timestamp())
            .unwrap_or(0);
        let stats = self
            .db
            .get_stats(today_start_ts, &self.paths.chunks_dir)
            .ok();
        let proc_usage = process_resource_usage(pid as i32);
        let log_bytes = fs::metadata(&self.paths.log_file)
            .map(|m| m.len())
            .unwrap_or(0);
        let db_total_bytes = stats
            .as_ref()
            .map(|s| s.db_size_bytes.saturating_add(s.db_wal_bytes))
            .unwrap_or(0);
        let visual_cache_bytes = stats.as_ref().map(|s| s.visual_cache_bytes).unwrap_or(0);
        let media_cache_bytes = stats.as_ref().map(|s| s.media_cache_bytes).unwrap_or(0);
        let total_storage_bytes = dir_size_bytes(&self.paths.data_dir).max(
            db_total_bytes
                .saturating_add(media_cache_bytes)
                .saturating_add(log_bytes),
        );
        StatusOverview {
            capture_mode: self.config.capture_mode.label().to_string(),
            schedule_enabled: self.config.work_schedule.enabled,
            schedule_weekdays_only: self.config.work_schedule.weekdays_only,
            schedule_start: self.config.work_schedule.start_time.clone(),
            schedule_end: self.config.work_schedule.end_time.clone(),
            today_sessions: stats.as_ref().map(|s| s.today_sessions).unwrap_or(0),
            today_chars: stats.as_ref().map(|s| s.today_chars).unwrap_or(0),
            today_tokens: stats.as_ref().map(|s| s.today_tokens).unwrap_or(0),
            total_sessions: stats.as_ref().map(|s| s.total_sessions).unwrap_or(0),
            db_total_bytes,
            visual_cache_bytes,
            total_storage_bytes,
            phys_footprint_bytes: proc_usage.as_ref().and_then(|u| u.phys_footprint_bytes),
            rss_bytes: proc_usage.as_ref().map(|u| u.rss_bytes),
            cpu_percent_avg: proc_usage.as_ref().and_then(|u| u.cpu_percent_avg),
            uptime_secs: proc_usage
                .as_ref()
                .and_then(|u| u.uptime_secs.map(|s| s.max(0.0) as u64)),
        }
    }

    fn run_loop(&mut self, permission_mode: StartupPermissionMode) -> Result<()> {
        self.paths.ensure_dirs()?;
        let lease = crate::maintenance::CaptureLease::acquire(&self.paths)?;
        install_signal_handlers();
        let wakeup = control::Wakeup::new(&self.paths.pid_file)?;
        let my_pid = std::process::id();

        let interval = Duration::from_millis(self.config.capture_interval_ms.max(2000));
        eprintln!(
            "[capyd] started (pid={}, interval={}ms, retention={}d, db={})",
            my_pid,
            interval.as_millis(),
            self.config.retention_days,
            self.paths.db_file.display()
        );

        let mut heartbeat = Heartbeat::default();
        let mut overview = self.collect_status_overview(my_pid);
        let mut last_overview_at = Instant::now();
        let mut last_overview_commits = self.metrics.commit.calls;
        heartbeat.publish(&self.paths.data_dir, State::Starting, 0, Some(&overview));
        // Only the winning owner may prompt. Background launches, status
        // polling and permission retries must never present a system dialog.
        let mut state = match permission_mode {
            StartupPermissionMode::PromptAll => State::start(
                true,
                crate::bridge::MacOSCaptureProvider::request_permission_status,
            ),
            StartupPermissionMode::CheckOnly => match self.provider.check_permissions() {
                Ok(perms) if !perms.all_granted() => State::PermissionDenied(Some(perms)),
                _ => State::Starting,
            },
            StartupPermissionMode::None => State::Starting,
        };
        if state.waiting_for_permission() {
            heartbeat.publish(&self.paths.data_dir, state, 0, Some(&overview));
            eprintln!("[capyd] Waiting for capture permission.");
        }
        let mut next_tick = Instant::now();
        let mut retrying_transient = false;
        let mut event_due = None;
        let mut retry = Instant::now();
        let started = Instant::now();
        let diagnostic = self.paths.data_dir.join("capture-metrics.json");
        let _ = fs::remove_file(&diagnostic);

        while !SHOULD_TERMINATE.load(Ordering::SeqCst) {
            // Acknowledge CLI flushes only after the corresponding transaction.
            if FLUSH_REQUESTED.swap(false, Ordering::SeqCst) {
                let nonce = fs::read_to_string(self.paths.pid_file.with_extension("request")).ok();
                let result = self.checkpoint();
                if let Some(nonce) = nonce {
                    let _ = control::acknowledge(&self.paths.pid_file, nonce, result.is_ok());
                }
                if let Err(err) = result {
                    eprintln!("[capyd] flush failed: {err}");
                }
            }
            lease.yield_if_requested(|| self.flush_to_db(Local::now().timestamp()))?;
            if RELOAD_REQUESTED.swap(false, Ordering::SeqCst) {
                self.reload_config_if_needed(true, Local::now().timestamp());
                overview = self.collect_status_overview(my_pid);
                last_overview_at = Instant::now();
                next_tick = Instant::now();
            }
            let ask_ax = REQUEST_AX_PERMISSION.swap(false, Ordering::SeqCst);
            let ask_screen = REQUEST_SCREEN_PERMISSION.swap(false, Ordering::SeqCst);
            let check_perms = CHECK_PERMISSIONS.swap(false, Ordering::SeqCst);
            if ask_ax || ask_screen || check_perms {
                if ask_ax {
                    let _ = crate::bridge::MacOSCaptureProvider::request_accessibility_permission();
                }
                if ask_screen {
                    let _ = crate::bridge::MacOSCaptureProvider::request_screen_permission();
                }
                if let Ok(perms) = self.provider.check_permissions() {
                    if !perms.all_granted() {
                        state = State::PermissionDenied(Some(perms));
                        heartbeat.publish(
                            &self.paths.data_dir,
                            state,
                            self.metrics.commit.calls,
                            Some(&overview),
                        );
                    }
                }
                next_tick = Instant::now();
            }
            let now = Instant::now();
            if now >= next_tick || event_due.is_some_and(|time| now >= time) {
                event_due = None;
                let tick = self.tick(Local::now());
                let previously_missing = state.waiting_for_permission();
                state = state.observe(State::from_tick(&tick), || {
                    self.provider.check_permissions()
                });
                if let Err(err) = &tick {
                    eprintln!("[capyd] tick error: {err:#}");
                }
                if state.waiting_for_permission() && !previously_missing {
                    eprintln!("[capyd] Waiting for capture permission.");
                }
                let mut ms = self.config.capture_interval_ms.clamp(2000, 300_000);
                if self.config.event_capture
                    && self.stable_text >= 3
                    && self.provider.change_notifications_ready()
                {
                    ms = ms.max(10_000);
                }
                // macOS adaptive throttling: ease cadence on battery / low-power mode or active meeting apps
                if !state.waiting_for_permission() {
                    let active_bundle = self.last_window_key.as_ref().map(|k| k.0.as_str());
                    ms = apply_adaptive_throttle(
                        ms,
                        active_bundle,
                        &self.config.anchors.meeting_apps,
                    );
                }
                if state.waiting_for_permission() {
                    ms = ms.min(1000);
                }
                // Give a Space switch, transient overlay or page transition
                // one chance to settle without increasing steady-state polling.
                let transient = !state.waiting_for_permission()
                    && matches!(
                        tick,
                        Ok(
                            TickOutcome::SkippedPrivacy("window_unavailable" | "window_changed")
                                | TickOutcome::NoText
                                | TickOutcome::SkippedFullscreenVideo
                        )
                    );
                if transient && !retrying_transient {
                    ms = ms.min(500);
                }
                retrying_transient = transient;
                next_tick = (now + Duration::from_millis(ms))
                    .max(Instant::now() + Duration::from_millis(100));
            }
            let mut deadline = event_due.map_or(next_tick, |d: Instant| d.min(next_tick));
            if let Some((_, since)) = self.pipeline.dirty_since() {
                if self.config.checkpoint_secs > 0 {
                    let due = (since + Duration::from_secs(self.config.checkpoint_secs)).max(retry);
                    if Instant::now() >= due {
                        if let Err(err) = self.checkpoint() {
                            eprintln!("[capyd] checkpoint failed: {err}");
                            retry = Instant::now() + Duration::from_secs(1);
                            deadline = deadline.min(retry);
                        }
                    } else {
                        deadline = deadline.min(due);
                    }
                }
            }
            if last_overview_at.elapsed() >= Duration::from_secs(30)
                || self.metrics.commit.calls != last_overview_commits
            {
                overview = self.collect_status_overview(my_pid);
                last_overview_at = Instant::now();
                last_overview_commits = self.metrics.commit.calls;
            }
            heartbeat.publish(
                &self.paths.data_dir,
                if self.save_failed {
                    State::SaveFailed
                } else {
                    state
                },
                self.metrics.commit.calls,
                Some(&overview),
            );
            if self.config.capture_diagnostics {
                if self
                    .last_metrics
                    .is_none_or(|t| t.elapsed() >= Duration::from_secs(10))
                {
                    let tmp = diagnostic.with_extension("tmp");
                    let data = serde_json::json!({
                        "pid":my_pid, "elapsed_ms":started.elapsed().as_millis(),
                        "pending_ms": self.pipeline.dirty_since().map(|(_,t)|t.elapsed().as_millis()),
                        "counters":self.metrics
                    });
                    let _ = fs::remove_file(&tmp);
                    if let Ok(mut file) = fs::File::create_new(&tmp) {
                        crate::config::set_private_file_perms(&tmp);
                        if serde_json::to_writer(&mut file, &data).is_ok() {
                            let _ = fs::rename(tmp, &diagnostic);
                        }
                    }
                    self.last_metrics = Some(Instant::now());
                }
            } else if self.last_metrics.take().is_some() {
                let _ = fs::remove_file(&diagnostic);
            }
            // A bounded recheck also supports older maintenance clients.
            let duration = deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_secs(2));
            if duration.is_zero() {
                continue;
            }
            let change = wakeup.wait(duration, self.config.event_capture && !self.last_tick_idle);
            self.metrics.wakeups += 1;
            if change > 0 {
                if change == 2 && self.pipeline.dirty_since().is_some() {
                    if let Err(err) = self.checkpoint() {
                        eprintln!("[capyd] switch checkpoint failed: {err}");
                    }
                }
                let delay = if change == 2 { 200 } else { 700 };
                let mut due = Instant::now() + Duration::from_millis(delay);
                if change == 1 {
                    if let Some(t) = self.last_capture {
                        due = due.max(t + Duration::from_secs(2));
                    }
                }
                event_due = Some(due.min(next_tick));
            }
        }

        let shutdown_ts = Local::now().timestamp();
        let result = self.flush_to_db(shutdown_ts);
        overview = self.collect_status_overview(my_pid);
        heartbeat.publish(
            &self.paths.data_dir,
            if result.is_ok() {
                State::Stopped
            } else {
                State::SaveFailed
            },
            self.metrics.commit.calls,
            Some(&overview),
        );
        if let Some(flushed_id) = result.context("Failed to save final capture")? {
            eprintln!("[capyd] flushed active session #{} on shutdown", flushed_id);
        }
        eprintln!("[capyd] stopped cleanly");
        Ok(())
    }
}

fn apply_adaptive_throttle(
    base_ms: u64,
    active_bundle: Option<&str>,
    meeting_apps: &[String],
) -> u64 {
    let mut ms = base_ms;
    if let Some(bundle) = active_bundle {
        let bl = bundle.to_ascii_lowercase();
        let in_meeting = meeting_apps
            .iter()
            .any(|m| !m.is_empty() && bl.contains(&m.to_ascii_lowercase()))
            || bl.contains("zoom")
            || bl.contains("tencent.meeting")
            || bl.contains("teams")
            || bl.contains("facetime");
        if in_meeting {
            ms = ms.saturating_mul(2).clamp(8_000, 60_000);
        }
    }

    #[cfg(target_os = "macos")]
    {
        match cached_battery_tier() {
            BatteryTier::LowPower => {
                ms = ms.saturating_mul(3).clamp(12_000, 60_000);
            }
            BatteryTier::OnBattery => {
                ms = (ms.saturating_mul(3) / 2).clamp(5_000, 60_000);
            }
            BatteryTier::AcPower => {}
        }
    }

    ms
}

#[cfg(target_os = "macos")]
#[derive(Clone, Copy)]
enum BatteryTier {
    AcPower,
    OnBattery,
    LowPower,
}

#[cfg(target_os = "macos")]
fn cached_battery_tier() -> BatteryTier {
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<(Instant, BatteryTier)>> = OnceLock::new();
    let lock = CACHE.get_or_init(|| {
        Mutex::new((
            Instant::now() - Duration::from_secs(60),
            BatteryTier::AcPower,
        ))
    });
    let Ok(mut guard) = lock.lock() else {
        return BatteryTier::AcPower;
    };
    if guard.0.elapsed() < Duration::from_secs(30) {
        return guard.1;
    }
    let tier = probe_macos_battery_tier();
    *guard = (Instant::now(), tier);
    tier
}

#[cfg(target_os = "macos")]
fn probe_macos_battery_tier() -> BatteryTier {
    let Ok(out) = std::process::Command::new("pmset")
        .args(["-g", "batt"])
        .output()
    else {
        return BatteryTier::AcPower;
    };
    if !out.status.success() {
        return BatteryTier::AcPower;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    if !text.contains("Battery Power") {
        return BatteryTier::AcPower;
    }
    for tok in text.split_whitespace() {
        if let Some(pct_str) = tok.strip_suffix("%;") {
            if let Ok(pct) = pct_str.parse::<u32>() {
                if pct <= 20 {
                    return BatteryTier::LowPower;
                }
            }
        }
    }
    BatteryTier::OnBattery
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_process_resource_usage_for_self() {
        let pid = std::process::id() as i32;
        let usage = process_resource_usage(pid).expect("resource usage for current process");
        assert_eq!(usage.pid, pid);
        assert!(usage.rss_bytes > 0, "RSS should be > 0");
        assert!(usage.threads >= 1, "Thread count should be >= 1");
        assert!(usage.cpu_time_secs >= 0.0);
        #[cfg(target_os = "macos")]
        {
            assert!(
                usage.phys_footprint_bytes.unwrap_or(0) > 0,
                "macOS physical footprint should be > 0"
            );
            assert!(usage.uptime_secs.is_some());
        }
    }

    #[test]
    fn test_rotate_log_if_oversized() {
        let dir = std::env::temp_dir().join(format!("capy_log_rot_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let log = dir.join("capyd.log");
        fs::write(&log, vec![b'a'; 128]).unwrap();

        assert!(!rotate_log_if_oversized(&log, 256));
        assert!(log.exists());

        assert!(rotate_log_if_oversized(&log, 64));
        assert!(!log.exists());
        assert!(dir.join("capyd.log.1").exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
