use anyhow::Result;
use capy::{
    bridge::{
        AxLayout, AxLine, CaptureFrameResponse, CaptureProvider, ContextSnapshot, OcrBox,
        PermissionStatus, VisibleText,
    },
    config::{CaptureMode, CapyConfig, CapyPaths},
    daemon::{DaemonEngine, TickOutcome},
    db::CapyDb,
};
use chrono::{Duration, Local};
use std::fs;

#[derive(Default)]
struct Fake {
    title: Option<&'static str>,
    app: Option<&'static str>,
    boxes: Option<Vec<OcrBox>>,
    idle: bool,
    changed: bool,
    denied: bool,
    static_after_first: bool,
    fullscreen_change: bool,
    force_static: bool,
    permission_missing: bool,
    polls: u32,
    shots: u32,
    ax: u32,
    writes: u32,
    visible: Option<String>,
    page: Option<AxLayout>,
    next_page: Option<AxLayout>,
    region_count: usize,
    ax_blocked: bool,
    ax_timeout: bool,
    url: Option<String>,
    saw_previous: bool,
    text: String,
}

impl CaptureProvider for Fake {
    fn light_state(&mut self) -> Option<(bool, f64)> {
        Some((false, if self.idle { 190. } else { 0. }))
    }
    fn check_permissions(&self) -> Result<PermissionStatus> {
        unreachable!()
    }
    fn poll_context(&mut self) -> Result<ContextSnapshot> {
        self.polls += 1;
        Ok(ContextSnapshot {
            is_locked: false,
            idle_seconds: 0.,
            app_bundle_id: self
                .app
                .map_or_else(|| "com.apple.TextEdit".into(), |app| format!("qa.{app}")),
            app_name: self.app.unwrap_or("TextEdit").into(),
            window_title: Some(self.title.unwrap_or("same title").into()),
            url: self.url.clone(),
            document_path: None,
            is_incognito: self.denied,
            is_fullscreen: false,
            window_bounds: Some([0., 0., 800., 600.]),
        })
    }
    fn visible_layout(&mut self) -> Result<VisibleText> {
        if self.shots > 0 {
            if let Some(page) = &self.next_page {
                return Ok(VisibleText::Layout(page.clone()));
            }
        }
        if let Some(page) = &self.page {
            return Ok(VisibleText::Layout(page.clone()));
        }
        self.visible_text()
    }
    fn visible_text(&mut self) -> Result<VisibleText> {
        self.ax += 1;
        if self.ax_blocked {
            return Ok(VisibleText::Blocked);
        }
        if self.ax_timeout {
            return Ok(VisibleText::Timeout);
        }
        Ok(self
            .visible
            .clone()
            .map_or(VisibleText::Unavailable, VisibleText::Text))
    }
    fn context_valid(&mut self, _: &ContextSnapshot) -> Result<bool> {
        Ok(!self.changed)
    }
    fn take_signature(&mut self) -> Option<Vec<u8>> {
        Some(vec![0x11])
    }
    fn capture_and_ocr(
        &mut self,
        request: capy::bridge::CaptureRequest<'_>,
    ) -> Result<CaptureFrameResponse> {
        self.region_count = request.covered_rects.len();
        let prev = request.prev_signature;
        let image = request.snapshot;
        self.shots += 1;
        self.saw_previous = prev.is_some();
        if let Some(image) = image {
            self.writes += 1;
            if request.has_visible_text {
                image.extend_from_slice(b"synthetic frame");
            }
        }
        let skip = self.static_after_first && self.shots > 1
            || self.force_static && prev.is_some() && request.min_diff_ratio > 0.;
        Ok(CaptureFrameResponse {
            status: if self.permission_missing {
                "permission_denied"
            } else if self.fullscreen_change && prev.is_some() {
                "skipped_fullscreen_video"
            } else if skip {
                "skipped_static"
            } else {
                "ok"
            }
            .into(),
            diff_ratio: 0.25,
            width: 800,
            height: 600,
            error: None,
            boxes: self.boxes.clone().unwrap_or_else(|| {
                vec![OcrBox {
                    text: self.text.clone(),
                    x: 0.2,
                    y: 0.3,
                    w: 0.3,
                    h: 0.1,
                    confidence: 1.,
                }]
            }),
        })
    }
}

#[test]
fn returning_to_a_window_keeps_its_first_identical_body() -> Result<()> {
    let (_tmp, mut e) = engine(CaptureMode::Full)?;
    let t = Local::now();
    for i in 0..3 {
        e.provider.idle = false;
        e.tick(t + Duration::seconds(6 * i))?;
        e.provider.idle = true;
        e.tick(t + Duration::seconds(6 * i + 3))?;
    }
    assert_eq!(
        e.db.search_sessions("shipping", None, None, 10, 160)?.len(),
        3
    );
    Ok(())
}

#[test]
fn blank_screen_retries_are_bounded_and_do_not_split_text() -> Result<()> {
    let (_tmp, mut e) = engine(CaptureMode::Full)?;
    let t = Local::now();
    e.tick(t)?;
    e.provider.boxes = Some(vec![]);
    assert_eq!(e.tick(t + Duration::seconds(3))?, TickOutcome::NoText);
    e.provider.force_static = true;
    assert_eq!(e.tick(t + Duration::seconds(6))?, TickOutcome::NoText);
    assert!(!e.provider.saw_previous);
    assert_eq!(e.tick(t + Duration::seconds(9))?, TickOutcome::NoText);
    assert!(e.provider.saw_previous);
    e.provider.boxes = None;
    e.provider.text = "continuation".into();
    assert!(matches!(
        e.tick(t + Duration::seconds(34))?,
        TickOutcome::Captured { .. }
    ));
    assert!(!e.provider.saw_previous);
    e.flush_to_db(t.timestamp() + 36)?;
    let saved = e.db.read_session_detail(1)?.unwrap();
    assert!(
        saved.session.content.contains("PASS") && saved.session.content.contains("continuation")
    );
    assert_eq!(saved.frames.len(), 2);
    Ok(())
}

#[test]
fn sustained_motion_backs_off_but_never_loses_the_final_frame() -> Result<()> {
    let (_tmp, mut e) = engine(CaptureMode::Full)?;
    let t = Local::now();
    e.tick(t)?;
    e.provider.fullscreen_change = true;
    for i in 1..=3 {
        assert_eq!(
            e.tick(t + Duration::seconds(i * 3))?,
            TickOutcome::SkippedFullscreenVideo
        );
    }
    assert_eq!(
        e.tick(t + Duration::seconds(12))?,
        TickOutcome::SkippedHighMotionBackoff
    );
    e.provider.fullscreen_change = false;
    e.provider.force_static = true;
    assert!(matches!(
        e.tick(t + Duration::seconds(15))?,
        TickOutcome::Captured { .. }
    ));
    Ok(())
}

#[test]
fn fullscreen_page_turn_is_read_once_motion_stops() -> Result<()> {
    let (_tmp, mut e) = engine(CaptureMode::Full)?;
    let t = Local::now();
    e.tick(t)?;
    e.provider.fullscreen_change = true;
    assert_eq!(
        e.tick(t + Duration::seconds(3))?,
        TickOutcome::SkippedFullscreenVideo
    );
    e.provider.fullscreen_change = false;
    e.provider.force_static = true;
    e.provider.text = "Newly settled slide".into();
    assert!(matches!(
        e.tick(t + Duration::seconds(6))?,
        TickOutcome::Captured { .. }
    ));
    assert_eq!(
        e.tick(t + Duration::seconds(9))?,
        TickOutcome::SkippedStaticDiff
    );
    e.flush_to_db(t.timestamp() + 12)?;
    assert_eq!(
        e.db.search_sessions("settled", None, None, 10, 160)?.len(),
        1
    );
    Ok(())
}

#[test]
fn continuously_changing_text_keeps_the_configured_sampling_cadence() -> Result<()> {
    let (_tmp, mut e) = engine(CaptureMode::Full)?;
    let t = Local::now();
    e.provider.app = Some("iTerm2");
    for i in 0..10 {
        e.provider.text = format!("step {i} {}", if i == 4 { "TRANSIENT" } else { "running" });
        e.tick(t + Duration::seconds(i * 3))?;
    }
    assert_eq!(e.provider.shots, 10);
    e.flush_to_db(t.timestamp() + 30)?;
    assert_eq!(
        e.db.search_sessions("TRANSIENT", None, None, 10, 160)?
            .len(),
        1
    );
    Ok(())
}

#[test]
fn empty_ocr_and_permission_loss_do_not_poison_the_static_cache() -> Result<()> {
    let (_tmp, mut e) = engine(CaptureMode::Full)?;
    let t = Local::now();
    e.provider.force_static = true;
    e.provider.boxes = Some(vec![]);
    e.tick(t)?;
    e.provider.boxes = None;
    assert!(matches!(
        e.tick(t + Duration::seconds(3))?,
        TickOutcome::Captured { .. }
    ));
    e.provider.permission_missing = true;
    assert_eq!(
        e.tick(t + Duration::seconds(6))?,
        TickOutcome::PermissionDenied
    );
    e.provider.permission_missing = false;
    assert!(matches!(
        e.tick(t + Duration::seconds(9))?,
        TickOutcome::Captured { .. }
    ));
    Ok(())
}

struct Tmp(std::path::PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn isolated_paths() -> Result<(Tmp, CapyPaths)> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let tmp = Tmp(std::env::temp_dir().join(format!(
        "capy-policy-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )));
    let paths = CapyPaths::resolve(Some(&tmp.0.join("config.toml")), Some(&tmp.0))?;
    paths.ensure_dirs()?;
    Ok((tmp, paths))
}

fn engine(mode: CaptureMode) -> Result<(Tmp, DaemonEngine<Fake>)> {
    let (tmp, paths) = isolated_paths()?;
    let db = CapyDb::open_with_key(&paths.db_file, &"a1".repeat(32))?;
    let config = CapyConfig {
        capture_mode: mode,
        ..Default::default()
    };
    let provider = Fake {
        text: "订单 shipping.js PASS".into(),
        ..Default::default()
    };
    Ok((tmp, DaemonEngine::new(config, paths, db, provider)))
}

#[test]
fn deadlines_preserve_session_id_fts_frames_and_observation_time() -> Result<()> {
    for quiet in [true, false] {
        let (_tmp, mut e) = engine(CaptureMode::Full)?;
        e.provider.static_after_first = quiet;
        let t = Local::now();
        e.tick(t)?;
        e.tick(t + Duration::seconds(3))?;
        assert!(e.db.read_session_detail(1)?.is_none());
        e.tick(t + Duration::seconds(6))?;
        let before = e.db.read_session_detail(1)?.unwrap();
        assert!(before.session.content.contains("PASS"));
        assert_eq!(
            before.session.ended_at,
            t.timestamp() + if quiet { 0 } else { 3 }
        );
        assert_eq!(before.frames.len(), if quiet { 1 } else { 2 });
        e.provider.static_after_first = false;
        e.provider.text = "运费测试 shipping.js FAIL".into();
        for i in 3..=7 {
            e.tick(t + Duration::seconds(i * 3))?;
        }
        e.flush_to_db(t.timestamp() + 100)?;
        let after = e.db.read_session_detail(1)?.unwrap();
        assert_eq!(after.session.content.matches("PASS").count(), 1);
        assert_eq!(after.session.content.matches("FAIL").count(), 1);
        assert!(after.session.ended_at < t.timestamp() + 100);
        assert!(e.db.read_session_detail(2)?.is_none());
        for term in ["运费", "FAIL", "PASS", "订单"] {
            assert_eq!(
                e.db.search_sessions(term, None, None, 10, 160)?[0].session_id,
                1
            );
        }
        assert_eq!(
            after.frames.len(),
            (e.provider.shots - u32::from(quiet) * 2) as usize
        );
    }
    Ok(())
}
#[test]
fn idle_and_privacy_checks_precede_expensive_work() -> Result<()> {
    let (_tmp, mut e) = engine(CaptureMode::Balanced)?;
    e.provider.idle = true;
    assert_eq!(e.tick(Local::now())?, TickOutcome::SkippedIdle);
    assert_eq!(e.provider.polls, 0);
    e.provider.idle = false;
    e.provider.denied = true;
    assert!(matches!(
        e.tick(Local::now())?,
        TickOutcome::SkippedPrivacy(_)
    ));
    assert_eq!((e.provider.ax, e.provider.shots), (0, 0));
    Ok(())
}
#[test]
fn lite_never_falls_back_or_creates_coordinates_and_races_are_discarded() -> Result<()> {
    let (_tmp, mut e) = engine(CaptureMode::Lite)?;
    let t = Local::now();
    e.tick(t)?;
    e.provider.visible = Some("wrong window".into());
    e.provider.changed = true;
    e.tick(t + Duration::seconds(1))?;
    e.provider.visible = Some("可见文字\nsecond line".into());
    e.provider.changed = false;
    e.tick(t + Duration::seconds(2))?;
    e.flush_to_db(t.timestamp() + 8)?;
    let d = e.db.read_session_detail(1)?.unwrap();
    assert_eq!(d.session.content, "可见文字\nsecond line");
    assert!(d.frames.is_empty());
    assert_eq!(e.provider.shots, 0);
    let stats = serde_json::to_string(&e.metrics)?;
    for label in ["可见", "wrong window", "TextEdit", "same title"] {
        assert!(!stats.contains(label));
    }
    Ok(())
}
#[test]
fn full_indexes_ax_first_and_keeps_ocr_supplements_and_replay() -> Result<()> {
    let (_tmp, mut e) = engine(CaptureMode::Full)?;
    let t = Local::now();
    e.provider.visible = Some("if size <= limit {\n    commit_file();".into());
    e.provider.text = "IF size < limit\n图中说明".into();
    e.tick(t)?;
    // A changed image still matters when the focused text is identical.
    e.provider.text = "更新后的图片".into();
    e.tick(t + Duration::seconds(3))?;
    e.flush_to_db(t.timestamp() + 6)?;
    let d = e.db.read_session_detail(1)?.unwrap();
    assert_eq!(
        d.session.content,
        "if size <= limit {\n    commit_file();\n图中说明\n更新后的图片"
    );
    assert_eq!(d.frames.len(), 2);
    for frame in &d.frames {
        assert!(frame.has_ocr_boxes);
        assert_eq!(e.db.frame_bytes(frame.id)?, b"synthetic frame");
    }
    assert_eq!((e.provider.ax, e.provider.shots), (2, 2));
    Ok(())
}

#[test]
fn full_keeps_ax_and_replay_when_vision_is_empty_and_detects_small_edits() -> Result<()> {
    let (_tmp, mut e) = engine(CaptureMode::Full)?;
    let t = Local::now();
    e.provider.visible = Some("size < limit".into());
    e.provider.boxes = Some(vec![]);
    e.provider.force_static = true;
    e.tick(t)?;
    assert_eq!(
        e.tick(t + Duration::seconds(3))?,
        TickOutcome::SkippedStaticDiff
    );
    e.provider.visible = Some("size <= limit".into());
    e.tick(t + Duration::seconds(6))?;
    e.flush_to_db(t.timestamp() + 9)?;
    let d = e.db.read_session_detail(1)?.unwrap();
    assert_eq!(d.session.content, "size < limit\nsize <= limit");
    assert_eq!(d.frames.len(), 2);
    for frame in &d.frames {
        assert!(!frame.has_ocr_boxes);
        assert_eq!(e.db.frame_bytes(frame.id)?, b"synthetic frame");
    }
    Ok(())
}

#[test]
fn full_rejects_blocked_ax_and_discards_both_sources_on_window_change() -> Result<()> {
    let (_tmp, mut e) = engine(CaptureMode::Full)?;
    let t = Local::now();
    e.provider.ax_blocked = true;
    assert_eq!(e.tick(t)?, TickOutcome::SkippedPrivacy("ax_scope"));
    assert_eq!(e.provider.shots, 0);
    e.provider.ax_blocked = false;
    e.provider.visible = Some("private text".into());
    e.provider.changed = true;
    assert_eq!(
        e.tick(t + Duration::seconds(3))?,
        TickOutcome::SkippedPrivacy("window_changed")
    );
    e.flush_to_db(t.timestamp() + 6)?;
    assert!(e.db.read_session_detail(1)?.is_none());
    assert!(fs::read_dir(&e.paths.chunks_dir)?.next().is_none());
    Ok(())
}

#[test]
fn full_falls_back_on_timeout_and_other_modes_keep_their_policies() -> Result<()> {
    for mode in [
        CaptureMode::Full,
        CaptureMode::Balanced,
        CaptureMode::Legacy,
    ] {
        let (_tmp, mut e) = engine(mode)?;
        let t = Local::now();
        e.provider.ax_timeout = mode == CaptureMode::Full;
        e.provider.visible = Some("visible only".into());
        e.provider.text = "ocr only".into();
        e.tick(t)?;
        e.tick(t + Duration::seconds(3))?;
        e.flush_to_db(t.timestamp() + 6)?;
        let d = e.db.read_session_detail(1)?.unwrap();
        if mode == CaptureMode::Balanced {
            assert_eq!(e.provider.shots, 0);
            assert_eq!(d.session.content, "visible only");
            assert!(d.frames.is_empty());
        } else {
            assert_eq!(e.provider.ax, u32::from(mode == CaptureMode::Full));
            assert_eq!(d.session.content, "ocr only");
            assert_eq!(d.frames.len(), 2);
        }
    }
    Ok(())
}

#[test]
fn balanced_no_images_same_title_tab_switch_and_full_race() -> Result<()> {
    let (_tmp, mut e) = engine(CaptureMode::Balanced)?;
    let t = Local::now();
    e.provider.url = Some("https://example.com/one".into());
    for i in 0..3 {
        e.tick(t + Duration::seconds(i * 3))?;
    }
    assert!(e.provider.saw_previous);
    e.provider.url = Some("https://example.com/two".into());
    assert!(matches!(
        e.tick(t + Duration::seconds(9))?,
        TickOutcome::Captured { .. }
    ));
    assert!(!e.provider.saw_previous);
    assert_eq!(e.provider.writes, 0);
    e.config.capture_mode = CaptureMode::Full;
    e.provider.text = "private race".into();
    e.provider.changed = true;
    assert_eq!(
        e.tick(t + Duration::seconds(12))?,
        TickOutcome::SkippedPrivacy("window_changed")
    );
    assert!(e
        .db
        .search_sessions("private", None, None, 10, 160)?
        .is_empty());
    assert_eq!(e.provider.writes, 1);
    Ok(())
}
#[test]
fn checkpoints_do_not_revive_deleted_history() -> Result<()> {
    let (_tmp, mut e) = engine(CaptureMode::Lite)?;
    let t = Local::now();
    e.provider.visible = Some("first record".into());
    e.tick(t)?;
    e.tick(t + Duration::seconds(6))?;
    e.flush_to_db(t.timestamp() + 7)?;
    e.db.burn_since(t.timestamp() - 1)?;
    e.provider.visible = Some("second record".into());
    e.tick(t + Duration::seconds(9))?;
    e.flush_to_db(t.timestamp() + 10)?;
    assert!(e
        .db
        .search_sessions("first", None, None, 10, 160)?
        .is_empty());
    Ok(())
}

#[test]
fn control_signal_wakes_sleeping_writer_and_reports_aggregates() -> Result<()> {
    use std::process::{Child, Command};
    use std::time::{Duration as Wait, Instant};
    struct ChildGuard(Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let (_tmp, e) = engine(CaptureMode::Lite)?;
    let paths = e.paths.clone();
    drop(e);
    // Choose a valid future minute outside this test. The sampling gate never
    // queries the desktop, even on a machine granting screen permissions.
    let mut cfg = CapyConfig {
        capture_diagnostics: true,
        capture_interval_ms: 60_000,
        ..Default::default()
    };
    cfg.work_schedule.enabled = true;
    let later = (Local::now() + Duration::hours(6))
        .format("%H:%M")
        .to_string();
    cfg.work_schedule.start_time = later.clone();
    cfg.work_schedule.end_time = later;
    cfg.save_with_comments(&paths.config_file)?;
    let command = |bin: &str| {
        let mut c = Command::new(bin);
        c.arg("--config")
            .arg(&paths.config_file)
            .arg("--data-dir")
            .arg(&paths.data_dir)
            .env("CAPY_DB_KEY", "a1".repeat(32));
        c
    };
    let mut daemon = ChildGuard(command(env!("CARGO_BIN_EXE_capyd")).spawn()?);
    let wait = |ready: &dyn Fn() -> bool| {
        let start = Instant::now();
        while !ready() {
            assert!(start.elapsed() < Wait::from_secs(5));
            std::thread::sleep(Wait::from_millis(15));
        }
    };
    wait(&|| paths.data_dir.join("capture-metrics.json").exists());
    let snapshot = || -> Result<serde_json::Value> {
        Ok(serde_json::from_slice(&fs::read(
            paths.data_dir.join("capyd-status.json"),
        )?)?)
    };
    assert_eq!(snapshot()?["state"], "outside_schedule");
    assert_eq!(snapshot()?["pid"], daemon.0.id());
    assert!(snapshot()?["last_saved_at"].is_null());
    let run = |args: &[&str]| -> Result<serde_json::Value> {
        let out = command(env!("CARGO_BIN_EXE_capy")).args(args).output()?;
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!String::from_utf8_lossy(&out.stderr).contains("could not confirm"));
        Ok(serde_json::from_slice(&out.stdout)?)
    };
    let status = run(&["status", "--json"])?;
    assert_eq!(status["capture_metrics"]["counters"]["blocked"], 1);
    assert_eq!(status["capture_metrics"]["counters"]["window"]["calls"], 0);
    std::thread::sleep(Wait::from_millis(100));
    let start = Instant::now();
    for _ in 0..2 {
        run(&["search", "nothing", "--json"])?;
        assert_eq!(
            fs::read(paths.pid_file.with_extension("ack"))?,
            fs::read(paths.pid_file.with_extension("request"))?
        );
    }
    assert!(
        start.elapsed() < Wait::from_millis(1800),
        "signal did not wake sleep"
    );
    let quick = run(&["mode", "balanced", "--json"])?;
    assert_eq!(quick["capture_mode"], "balanced");
    assert_eq!(quick["daemon_reloaded"], true);
    let mode = run(&[
        "config",
        "set",
        "--mode",
        "lite",
        "--event-capture",
        "on",
        "--checkpoint-secs",
        "2",
        "--capture-diagnostics",
        "off",
        "--json",
    ])?;
    assert_eq!(mode["capture_mode"], "lite");
    assert_eq!(mode["save_images"], false);
    wait(&|| !paths.data_dir.join("capture-metrics.json").exists());
    let _lock = capy::maintenance::Maintenance::enter(&paths)?;
    drop(_lock);
    assert!(command(env!("CARGO_BIN_EXE_capy"))
        .arg("stop")
        .output()?
        .status
        .success());
    wait(&|| !paths.pid_file.exists());
    assert!(daemon.0.wait()?.success());
    assert_eq!(snapshot()?["state"], "stopped");
    Ok(())
}

#[test]
fn long_verdict_changes_survive_fuzzy_filter() {
    let mut dedup = capy::pipeline::FuzzyLineDeduplicator::new();
    for status in ["PASS", "FAIL", "PASS"] {
        let line=format!("cargo test --locked --test shipping::check_fifty_dollar_boundary --features europe --profile release {status}");
        assert_eq!(dedup.accept_line(&line).as_deref(), Some(line.as_str()));
        assert!(dedup.accept_line(&line).is_none());
    }
}

#[test]
fn opt_out_preserves_old_buffering_and_event_mode_checks_continuous_output() -> Result<()> {
    let (_tmp, mut e) = engine(CaptureMode::Balanced)?;
    e.config.event_capture = true;
    e.config.checkpoint_secs = 0;
    let t = Local::now();
    for i in 0..8 {
        e.tick(t + Duration::seconds(i * 3))?;
    }
    assert_eq!(e.provider.shots, 8);
    assert!(e.db.read_session_detail(1)?.is_none());
    e.config.checkpoint_secs = 5;
    e.tick(t + Duration::seconds(27))?;
    assert!(e.db.read_session_detail(1)?.is_some());
    Ok(())
}

// Run the real loop in a separate process so signal handlers and the macOS
// run loop never touch another test. The capture provider is synthetic.
#[test]
fn deadline_is_independent_of_next_sample() -> Result<()> {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration as Wait, Instant};
    const MARKER: &str = "CAPY_TEST_MOCK_CHECKPOINT_ROOT";
    if let Some(dir) = std::env::var_os(MARKER) {
        let base = std::path::PathBuf::from(dir);
        let paths = CapyPaths::resolve(Some(&base.join("config.toml")), Some(&base))?;
        let cfg = CapyConfig {
            capture_interval_ms: 60_000,
            capture_mode: CaptureMode::Legacy,
            retention_days: 0,
            ..Default::default()
        };
        let db = CapyDb::open_with_key(&paths.db_file, &"a1".repeat(32))?;
        return DaemonEngine::new(
            cfg,
            paths,
            db,
            Fake {
                text: "capy_timestamp_confirmed".into(),
                ..Default::default()
            },
        )
        .run_forever();
    }
    struct Guard(Child);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let (tmp, e) = engine(CaptureMode::Legacy)?;
    let paths = e.paths.clone();
    drop(e);
    let mut server = Guard(
        Command::new(env!("CARGO_BIN_EXE_capy"))
            .arg("--config")
            .arg(&paths.config_file)
            .arg("--data-dir")
            .arg(&paths.data_dir)
            .arg("mcp")
            .env("CAPY_DB_KEY", "a1".repeat(32))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?,
    );
    let mut reader = BufReader::new(server.0.stdout.take().unwrap());
    let start = Instant::now();
    let mut daemon = Guard(
        Command::new(std::env::current_exe()?)
            .args(["--exact", "deadline_is_independent_of_next_sample"])
            .env(MARKER, &tmp.0)
            .stdout(Stdio::null())
            .spawn()?,
    );
    for i in 0.. {
        let req = serde_json::json!({"jsonrpc":"2.0","id":i,"method":"tools/call","params":{
            "name":"search_memory","arguments":{"query":"timestamp_confirmed"}
        }});
        writeln!(server.0.stdin.as_mut().unwrap(), "{req}")?;
        let mut reply = String::new();
        reader.read_line(&mut reply)?;
        let reply: serde_json::Value = serde_json::from_str(&reply)?;
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        if reply.to_string().contains("capy_timestamp_confirmed") {
            break;
        }
        assert!(
            start.elapsed() < Wait::from_secs(10),
            "checkpoint was not visible via the same MCP reader"
        );
        std::thread::sleep(Wait::from_millis(200));
    }
    println!("MCP first hit after {:?}", start.elapsed());
    assert!(
        start.elapsed() >= Wait::from_millis(4800),
        "MCP read unexpectedly forced a write"
    );
    unsafe {
        libc::kill(daemon.0.id() as i32, libc::SIGTERM);
    }
    assert!(daemon.0.wait()?.success());
    let snapshot = fs::read_to_string(paths.data_dir.join("capyd-status.json"))?;
    assert!(!snapshot.contains("capy_timestamp_confirmed"));
    let snapshot: serde_json::Value = serde_json::from_str(&snapshot)?;
    assert_eq!(snapshot["state"], "stopped");
    assert!(snapshot["last_saved_at"].is_number());
    Ok(())
}

#[test]
fn automatic_segments_survive_failed_commits() -> Result<()> {
    for by_time in [true, false] {
        let (_tmp, mut engine) = engine(CaptureMode::Lite)?;
        engine.config.checkpoint_secs = 0;
        let t = Local::now();
        engine.provider.visible = Some("original observation".into());
        engine.tick(t)?;
        let injector = rusqlite::Connection::open(&engine.paths.db_file)?;
        injector.execute_batch(&format!("PRAGMA key = \"x'{}'\"; CREATE TRIGGER reject_insert BEFORE INSERT ON sessions BEGIN SELECT RAISE(FAIL, 'simulated failure'); END;", "a1".repeat(32)))?;
        engine.provider.visible = Some(if by_time {
            "next observation".into()
        } else {
            "long observation ".repeat(300)
        });
        let next = t + Duration::seconds(if by_time { 301 } else { 3 });
        assert!(engine.tick(next).is_err());
        assert!(engine.flush_to_db(next.timestamp()).is_err());
        injector.execute_batch("DROP TRIGGER reject_insert")?;
        engine.flush_to_db(next.timestamp())?;
        engine.flush_to_db(next.timestamp())?;
        let first = engine.db.read_session_detail(1)?.unwrap().session.content;
        assert_eq!(first.matches("original observation").count(), 1);
        if by_time {
            assert_eq!(
                engine.db.read_session_detail(2)?.unwrap().session.content,
                "next observation"
            );
        } else {
            assert!(first.contains("long observation"));
            assert!(engine.db.read_session_detail(2)?.is_none());
        }
        assert!(engine.db.read_session_detail(3)?.is_none());
    }
    Ok(())
}

#[test]
fn fresh_install_runs_full_ocr_with_replay() -> Result<()> {
    let (_tmp, paths) = isolated_paths()?;
    let config = paths.initialize_config()?;
    assert_eq!(config.capture_mode, CaptureMode::Full);
    assert_eq!(config.image_days(), 7);
    assert_eq!(paths.effective_config()?.capture_mode, CaptureMode::Full);
    let db = CapyDb::open_with_key(&paths.db_file, &"a1".repeat(32))?;
    let mut engine = DaemonEngine::new(
        config,
        paths,
        db,
        Fake {
            text: "first run".into(),
            ..Default::default()
        },
    );
    let now = Local::now();
    engine.tick(now)?;
    engine.flush_to_db(now.timestamp())?;
    let detail = engine.db.read_session_detail(1)?.unwrap();
    assert_eq!(detail.session.content, "first run");
    assert_eq!(detail.frames.len(), 1);
    assert_eq!((engine.provider.shots, engine.provider.writes), (1, 1));
    Ok(())
}

#[test]
fn failed_frame_append_retries_the_whole_segment_once() -> Result<()> {
    let (_tmp, mut engine) = engine(CaptureMode::Full)?;
    let start = Local::now();
    engine.tick(start)?;
    engine.provider.text = "second observation ".repeat(250);
    let injector = rusqlite::Connection::open(&engine.paths.db_file)?;
    injector.execute_batch(&format!(
        "PRAGMA key = \"x'{}'\";
         CREATE TRIGGER reject_append BEFORE INSERT ON frames WHEN NEW.captured_at > {}
         BEGIN SELECT RAISE(FAIL, 'simulated frame failure'); END;",
        "a1".repeat(32),
        start.timestamp()
    ))?;

    // The scheduled checkpoint saves frame one before observing the long second frame.
    let next = start + Duration::seconds(6);
    assert!(engine.tick(next).is_err());
    let before = engine.db.read_session_detail(1)?.unwrap();
    assert_eq!(before.frames.len(), 1);
    assert!(!before.session.content.contains("second observation"));
    injector.execute_batch("DROP TRIGGER reject_append")?;
    assert_eq!(engine.flush_to_db(next.timestamp())?, Some(1));
    assert_eq!(engine.flush_to_db(next.timestamp())?, None);
    let after = engine.db.read_session_detail(1)?.unwrap();
    assert_eq!(after.frames.len(), 2);
    assert_eq!(
        after.session.content.matches("second observation").count(),
        250
    );
    assert!(engine.db.read_session_detail(2)?.is_none());
    Ok(())
}

#[test]
fn project_headers_split_same_window_and_exclude_wrong_terminal_in_both_orders() -> Result<()> {
    fn block(text: &str, x: f32, y: f32) -> OcrBox {
        OcrBox {
            text: text.into(),
            x,
            y,
            w: 0.3,
            h: 0.03,
            confidence: 0.98,
        }
    }
    for mode in [CaptureMode::Full, CaptureMode::Balanced] {
        for reverse in [false, true] {
            let (_tmp, mut e) = engine(mode)?;
            let t = Local::now() - Duration::seconds(120);
            e.provider.app = Some("Claude");
            e.provider.boxes = Some(vec![
                block("Project: aurora", 0.32, 0.04),
                block("Verify shipping.js", 0.32, 0.36),
            ]);
            e.tick(t)?;
            e.provider.app = Some("Terminal");
            for i in 0..2 {
                let (dir, output) = if (i == 0) ^ reverse {
                    ("aurora", "shipping.js FAIL expected 0 got 5")
                } else {
                    ("other", "shipping.js PASS unrelated")
                };
                e.provider.boxes = Some(vec![
                    block(&format!("~/work/{dir} % npm test"), 0.02, 0.76),
                    block(output, 0.02, 0.82),
                ]);
                e.tick(t + Duration::seconds(10 + i * 10))?;
            }
            let now = t.timestamp() + 40;
            e.flush_to_db(now)?;
            for id in 1..=3 {
                let detail = e.db.read_session_detail(id)?.unwrap();
                assert_eq!(detail.frames.len(), usize::from(mode == CaptureMode::Full));
                assert!(detail
                    .session
                    .context_anchor
                    .unwrap()
                    .starts_with("ocr-project:"));
            }
            let bundle = e.db.resume_from("Claude", "", 1, 10, now)?;
            assert_eq!(bundle.companion_sessions.len(), 1, "{bundle:?}");
            assert!(bundle.companion_sessions[0].excerpt.contains("FAIL"));
            assert!(bundle.companion_sessions[0].warning.is_some());
            assert!(!serde_json::to_string(&bundle)?.contains("unrelated"));
            let topic = e.db.resume_context("shipping.js", 1, 10, now)?;
            assert_eq!(topic.context_anchors.len(), 1, "{topic:?}");
        }
    }
    Ok(())
}

// Same filename, opposite outcomes. The oracle is the saved session ID, never
// a marker inside the OCR text. Alternate which project passes and runs first.
#[test]
fn auto_handoff_from_project_frames() -> Result<()> {
    use capy::mcp::handle_jsonrpc_message;
    use serde_json::json;
    fn block(text: &str, x: f32, y: f32) -> OcrBox {
        OcrBox {
            text: text.into(),
            x,
            y,
            w: 0.4,
            h: 0.025,
            confidence: 0.95,
        }
    }
    // Export the exact inputs for macOS Vision or replay its actual output.
    // Both paths keep the same assertions, file names and session IDs.
    let export = std::env::var_os("CAPY_VISION_EXPORT");
    let replay: Option<std::collections::HashMap<String, Vec<OcrBox>>> =
        std::env::var_os("CAPY_VISION_REPLAY")
            .map(|path| -> Result<_> { Ok(serde_json::from_slice(&fs::read(path)?)?) })
            .transpose()?;
    let mut frames = Vec::new();
    let mut capture = |id: String, dark: bool, terminal: bool, boxes: Vec<OcrBox>| {
        let id = format!("{id}-{dark}");
        if export.is_some() {
            frames.push(json!({"id":id,"dark":dark,"terminal":terminal,"boxes":boxes}));
        }
        replay
            .as_ref()
            .map_or(boxes, |observations| observations[&id].clone())
    };
    let mut total = 0;
    let mut failures = Vec::new();
    for (app, source, header, mode) in [
        ("Claude", "Claude", "Project: aurora", CaptureMode::Balanced),
        ("Codex", "Codex", "工作区：aurora", CaptureMode::Full),
        ("Safari", "ChatGPT", "Workspace: aurora", CaptureMode::Full),
    ] {
        for (file, command) in [
            ("shipping.js", "npm test"),
            ("main.rs", "cargo test"),
            ("运费校验.py", "pytest"),
            ("CheckoutView.swift", "swift test"),
        ] {
            for variant in 0..8 {
                let first = variant & 1 == 0;
                let long = variant & 2 != 0;
                let passing = variant & 4 != 0;
                let (_tmp, mut e) = engine(mode)?;
                let t = Local::now() - Duration::seconds(120);
                e.provider.app = Some(app);
                e.provider.title = Some("Chat");
                let web = app == "Safari";
                e.provider.url = web.then(|| "https://chatgpt.com/c/sample".to_string());
                let request = format!("Verify {file}");
                let dark = !first;
                e.provider.boxes = Some(capture(
                    format!("{app}-{file}"),
                    dark,
                    false,
                    vec![
                        block(header, 0.3, if web { 0.14 } else { 0.04 }),
                        block(&request, 0.3, 0.35),
                    ],
                ));
                e.tick(t)?;
                e.provider.url = None;
                e.provider.app = Some("Terminal");
                e.provider.title = Some("zsh");
                for i in 0..2 {
                    let related = first == (i == 0);
                    let dir = if related { "aurora" } else { "aurora-old" };
                    let line = match (long, command) {
                        (true, "pytest") => format!("rootdir: /work/{dir}"),
                        (true, "npm test") => format!("RUN  v2.1.5 /work/{dir}"),
                        _ => format!("~/work/{dir} % {command}"),
                    };
                    let verdict = if passing == related { "PASS" } else { "FAIL" };
                    let y = if long { 0.10 } else { 0.75 };
                    let mut boxes = vec![
                        block(&line, 0.02, y),
                        block(&format!("{file} {verdict}"), 0.02, y + 0.04),
                    ];
                    if long {
                        for n in 0..16 {
                            boxes.push(block(
                                &format!("completed suite {n} for case {}", n * n),
                                0.02,
                                0.20 + n as f32 * 0.04,
                            ));
                        }
                    }
                    e.provider.boxes = Some(capture(
                        format!("{dir}-{file}-{verdict}-{long}"),
                        dark,
                        true,
                        boxes,
                    ));
                    e.tick(t + Duration::seconds(15 + 15 * i))?;
                }
                e.provider.app = Some("Messages");
                e.provider.title = Some("Family");
                e.provider.boxes = Some(capture(
                    "private".into(),
                    dark,
                    false,
                    vec![block("Private dinner", 0.3, 0.4)],
                ));
                e.tick(t + Duration::seconds(45))?;
                e.flush_to_db(t.timestamp() + 50)?;
                let reply = handle_jsonrpc_message(
                    &e.db,
                    &json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                   "params":{"name":"resume_context","arguments":{"source_app":source}}}),
                )
                .unwrap();
                let result = &reply["result"];
                let text = result["content"][0]["text"].as_str().unwrap();
                let id = if first { 2 } else { 3 };
                let expected = if passing { "PASS" } else { "FAIL" };
                let wrong = if passing { "FAIL" } else { "PASS" };
                total += 1;
                assert!(
                    !text.contains("Family") && !text.contains("Private dinner"),
                    "{text}"
                );
                if result["isError"] != false
                    || result["structuredContent"]["requires_confirmation"] == true
                    || !text.contains("[session_id=1]")
                    || !text.contains(&request)
                    || text.matches("[session_id=").count() != 2
                    || !text.contains(&format!("[session_id={id}]"))
                    || !text.contains(&format!("{file} {expected}"))
                    || text.contains(&format!("{file} {wrong}"))
                    || text.contains("aurora-old")
                {
                    if failures.is_empty() {
                        println!("First failure: {text}");
                    }
                    failures.push((source, file, variant));
                }
            }
        }
    }
    if let Some(path) = export {
        fs::write(path, serde_json::to_vec(&frames)?)?;
    }
    let clean = total - failures.len();
    println!("Automatic OCR handoffs: {clean}/{total}");
    assert_eq!(total, 96);
    assert!(clean * 100 >= 98 * total, "{failures:?}");
    Ok(())
}

#[test]
fn chat_layouts_separate_conversations_before_indexing_and_preserve_frame_ocr() -> Result<()> {
    use capy::mcp::handle_jsonrpc_message;
    use serde_json::json;
    let block = |text: &str, x, y| OcrBox {
        text: text.into(),
        x,
        y,
        w: 0.08,
        h: 0.028,
        confidence: 0.5,
    };
    for (app, label) in [("微信", "Q 搜索"), ("DingTalk", "消息")] {
        for mode in [CaptureMode::Full, CaptureMode::Balanced] {
            let (_tmp, mut e) = engine(mode)?;
            let t = Local::now() - Duration::seconds(30);
            e.provider.app = Some(app);
            e.provider.title = Some(app);
            if mode == CaptureMode::Full {
                e.provider.visible = Some("侧栏摘要".into());
            }
            for (i, title) in ["甲方•1群（12）", "乙方群(3)"].iter().enumerate() {
                e.provider.boxes = Some(vec![
                    block(label, 0.089, 0.042),
                    block(title, 0.347, 0.021),
                    block(if i == 0 { "甲方 1群" } else { "乙方群" }, 0.346, 0.057),
                    block("其他会话", 0.129, 0.129),
                    block("侧栏摘要", 0.128, 0.385),
                    block("确认上线", 0.417, 0.369),
                    block("已读", 0.6, 0.49),
                    block("未读的消息请核对", 0.874, 0.65),
                ]);
                e.tick(t + Duration::seconds(5 * i as i64))?;
            }
            e.flush_to_db(t.timestamp() + 10)?;
            assert!(e
                .db
                .search_sessions("侧栏摘要", None, None, 5, 100)?
                .is_empty());
            assert_eq!(
                e.db.search_sessions("确认上线", None, None, 5, 100)?.len(),
                2
            );
            for (id, room) in [(1, "甲方•1群"), (2, "乙方群")] {
                let saved = e.db.read_session_detail(id)?.unwrap();
                assert_eq!(
                    saved.session.context_anchor,
                    Some(format!("chat:{app}:{room}"))
                );
                let text = saved.session.content;
                assert!(
                    text.starts_with(room) && text.contains("未读的消息请核对"),
                    "{text}"
                );
                assert!(!text.contains("甲方 1群"));
                assert_eq!(text.lines().any(|s| s == "已读"), app == "微信");
                assert_eq!(saved.frames.len(), usize::from(mode == CaptureMode::Full));
                if mode == CaptureMode::Full && cfg!(target_os = "macos") {
                    let view = |name| {
                        let request = json!({
                            "jsonrpc":"2.0", "id":1, "method":"tools/call",
                            "params":{"name":"read_session_detail","arguments":{"session_id":id,"view":name}}
                        });
                        handle_jsonrpc_message(&e.db, &request).unwrap()["result"]
                            ["structuredContent"]["blocks"]
                            .to_string()
                    };
                    assert!(view("frame").contains("侧栏摘要"));
                    assert!(!view("session").contains("侧栏摘要"));
                    assert!(view("session").contains("确认上线"));
                }
            }
        }
    }
    Ok(())
}

#[test]
fn static_confirmation_survives_switch_without_extra_content_or_frames() -> Result<()> {
    for mode in [CaptureMode::Full, CaptureMode::Balanced, CaptureMode::Lite] {
        let (_tmp, mut e) = engine(mode)?;
        e.provider.app = Some("ChatGPT");
        e.provider.text = "FINAL separate grants per client".into();
        e.provider.static_after_first = true;
        e.provider.visible = Some(e.provider.text.clone());
        let t = Local::now();
        e.tick(t)?;
        for offset in [3, 6, 10] {
            assert_eq!(
                e.tick(t + Duration::seconds(offset))?,
                TickOutcome::SkippedStaticDiff
            );
        }
        e.provider.app = Some("Codex");
        e.provider.static_after_first = false;
        e.provider.text = "ECHO implement the last decision".into();
        e.provider.visible = Some(e.provider.text.clone());
        e.tick(t + Duration::seconds(13))?;
        let saved = e.db.read_session_detail(1)?.unwrap();
        assert_eq!(
            saved.session.ended_at - saved.session.started_at,
            10,
            "{mode:?}"
        );
        assert_eq!(saved.session.content.matches("FINAL").count(), 1);
        assert_eq!(saved.frames.len(), usize::from(mode == CaptureMode::Full));
        let bundle =
            e.db.resume_recent_focus(None, 10, Some("codex-mcp-client"), t.timestamp() + 14)?;
        assert_eq!(bundle.status(), "resolved");
        assert_eq!(bundle.primary_sessions[0].id, 1);
    }
    Ok(())
}

#[test]
fn unverified_time_cannot_turn_a_glance_into_a_task() -> Result<()> {
    for mode in [CaptureMode::Full, CaptureMode::Lite] {
        for exit in ["idle", "privacy", "changed"] {
            let (_tmp, mut e) = engine(mode)?;
            e.provider.static_after_first = true;
            e.provider.visible = Some("PRIVATE transient text".into());
            let t = Local::now();
            e.tick(t)?;
            e.tick(t + Duration::seconds(2))?;
            e.provider.idle = exit == "idle";
            e.provider.denied = exit == "privacy";
            e.provider.changed = exit == "changed";
            e.tick(t + Duration::seconds(12))?;
            e.flush_to_db(t.timestamp() + 45)?;
            let saved = e.db.read_session_detail(1)?.unwrap();
            assert!(saved.session.ended_at <= t.timestamp() + 2);
            let bundle =
                e.db.resume_recent_focus(None, 10, None, t.timestamp() + 45)?;
            assert_eq!(bundle.status(), "not_found");
        }
    }
    Ok(())
}

fn layout(lines: &[&str]) -> AxLayout {
    AxLayout {
        start: 0,
        length: lines.join("\n").encode_utf16().count(),
        lines: lines
            .iter()
            .enumerate()
            .map(|(i, text)| AxLine {
                text: text.to_string(),
                rect: Some([0.1, 0.1 + i as f32 * 0.1, 0.45, 0.04]),
                coverage_safe: true,
            })
            .collect(),
    }
}

#[test]
fn spatial_fusion_retains_every_reference_line_in_the_vision_fixtures() -> Result<()> {
    use unicode_normalization::UnicodeNormalization;
    let normalize = |line: &str| {
        line.nfkc()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
    };
    let mut total = 0;
    let mut strict = 0;
    let mut pictures = 0;
    let mut failures = Vec::new();
    for json in include_str!("fixtures/ax_vision.jsonl").lines() {
        #[derive(serde::Deserialize)]
        struct Example {
            title: String,
            size: u32,
            dark: bool,
            ax: Vec<String>,
            rects: Vec<[f32; 4]>,
            image: Vec<String>,
            boxes: Vec<OcrBox>,
        }
        let sample: Example = serde_json::from_str(json)?;
        let (_tmp, mut e) = engine(CaptureMode::Full)?;
        let t = Local::now();
        let mut page = layout(&sample.ax.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(page.lines.len(), sample.rects.len());
        for (line, r) in page.lines.iter_mut().zip(sample.rects) {
            line.rect = Some(r);
        }
        e.provider.page = Some(page);
        e.provider.boxes = Some(sample.boxes);
        e.tick(t)?;
        e.flush_to_db(t.timestamp() + 2)?;
        let saved = e.db.read_session_detail(1)?.unwrap();
        assert_eq!(saved.frames.len(), 1);
        assert!(saved.frames[0].has_ocr_boxes);
        let expected = sample
            .ax
            .iter()
            .chain(&sample.image)
            .map(String::as_str)
            .collect::<Vec<_>>();
        let actual = saved.session.content.lines().collect::<Vec<_>>();
        total += expected.len();
        strict += expected.iter().zip(&actual).filter(|(a, b)| a == b).count();
        pictures += sample.image.len();
        if !expected
            .iter()
            .map(|s| normalize(s))
            .eq(actual.iter().map(|s| normalize(s)))
        {
            failures.push(format!(
                "{} {} {}: {:?}",
                sample.title, sample.size, sample.dark, actual
            ));
        }
    }
    assert_eq!((total, pictures), (228, 28));
    assert!(failures.is_empty(), "{failures:#?}");
    assert!(strict >= 220, "strict: {strict}");
    Ok(())
}

#[test]
fn changed_ax_range_is_discarded_before_snapshot_write() -> Result<()> {
    let (_tmp, mut e) = engine(CaptureMode::Full)?;
    let mut page = layout(&["first"]);
    e.provider.page = Some(page.clone());
    page.start += 8;
    e.provider.next_page = Some(page);
    assert_eq!(
        e.tick(Local::now())?,
        TickOutcome::SkippedPrivacy("ax_changed")
    );
    assert!(e.db.read_session_detail(1)?.is_none());
    assert!(fs::read_dir(&e.paths.chunks_dir)?.next().is_none());
    Ok(())
}

#[test]
fn balanced_region_sampling_is_opt_in_and_full_keeps_whole_frame_ocr() -> Result<()> {
    for mode in [
        CaptureMode::Full,
        CaptureMode::Balanced,
        CaptureMode::Lite,
        CaptureMode::Legacy,
    ] {
        let (_tmp, mut e) = engine(mode)?;
        e.config.balanced_region_ocr = true;
        e.provider.visible = Some("plain text".into());
        e.provider.page = Some(layout(&["visible AX"]));
        e.provider.text = "from image".to_owned();
        let t = Local::now();
        e.tick(t)?;
        e.flush_to_db(t.timestamp() + 3)?;
        let saved = e.db.read_session_detail(1)?.unwrap();
        assert_eq!(
            e.provider.region_count,
            usize::from(mode == CaptureMode::Balanced)
        );
        assert_eq!(
            saved.frames.len(),
            usize::from(matches!(mode, CaptureMode::Full | CaptureMode::Legacy))
        );
        if mode == CaptureMode::Lite {
            assert_eq!(e.provider.shots, 0);
            assert_eq!(saved.session.content, "plain text");
        } else if mode == CaptureMode::Legacy {
            assert_eq!(saved.session.content, "from image");
        } else {
            assert_eq!(saved.session.content, "visible AX\nfrom image");
        }
    }
    Ok(())
}

#[test]
fn spatial_rows_keep_repeated_code_and_reversions_across_frames() -> Result<()> {
    let (_tmp, mut e) = engine(CaptureMode::Full)?;
    let t = Local::now();
    e.provider.boxes = Some(Vec::new());
    for (i, status) in ["PASS", "PASS", "FAIL", "PASS"].iter().enumerate() {
        e.provider.page = Some(layout(&[
            "if (n <= 1) {",
            "    run();",
            "    run();",
            "}",
            "",
            status,
        ]));
        e.tick(t + Duration::seconds(i as i64 * 3))?;
    }
    e.flush_to_db(t.timestamp() + 15)?;
    let saved = e.db.read_session_detail(1)?.unwrap();
    assert_eq!(
        saved.session.content,
        "if (n <= 1) {\n    run();\n    run();\n}\n\nPASS\nFAIL\nPASS"
    );
    assert_eq!(saved.frames.len(), 4);
    Ok(())
}
