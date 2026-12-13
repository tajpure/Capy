//! Run explicitly with cargo test --release --test daemon_stress -- --ignored --nocapture.
//! No desktop access. Each allowed window produces a distinct synthetic OCR frame.
use anyhow::Result;
use capy::bridge::{
    CaptureFrameResponse, CaptureProvider, ContextSnapshot, OcrBox, PermissionStatus,
};
use capy::config::{CapyConfig, CapyPaths};
use capy::daemon::{DaemonEngine, TickOutcome};
use capy::db::CapyDb;
use chrono::{Duration, Local};
use std::{fs, path::PathBuf, time::Instant};

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Synthetic {
    tick: i64,
}

impl CaptureProvider for Synthetic {
    fn check_permissions(&self) -> Result<PermissionStatus> {
        Ok(PermissionStatus {
            screen_capture: true,
            accessibility: true,
        })
    }

    fn poll_context(&mut self) -> Result<ContextSnapshot> {
        self.tick += 1;
        let n = self.tick;
        Ok(ContextSnapshot {
            is_locked: n % 10 == 0,
            is_incognito: n % 10 == 5,
            app_name: format!("Editor{}", n % 40),
            app_bundle_id: format!("test.editor{}", n % 40),
            window_title: Some(format!("Task {n}")),
            url: None,
            document_path: None,
            idle_seconds: 1.0,
            is_fullscreen: false,
            window_bounds: None,
        })
    }

    fn capture_and_ocr(
        &mut self,
        _: capy::bridge::CaptureRequest<'_>,
    ) -> Result<CaptureFrameResponse> {
        assert_ne!(self.tick % 5, 0, "capture attempted in a private window");
        let boxes = (0..120)
            .map(|i| OcrBox {
                text: format!("构建记录 {:08x} 行 {i}", (self.tick * 120 + i) * 7919),
                x: (i % 3) as f32 * 0.32,
                y: (i / 3) as f32 * 0.024,
                w: 0.29,
                h: 0.018,
                confidence: 0.98,
            })
            .collect();
        Ok(CaptureFrameResponse {
            status: "ok".into(),
            diff_ratio: 0.25,
            width: 1920,
            height: 1080,
            boxes,
            error: None,
        })
    }
}

#[test]
#[ignore = "synthetic 2500-tick release benchmark"]
fn privacy_and_encrypted_writes_under_window_churn() -> Result<()> {
    let path = std::env::temp_dir().join(format!(
        "capy-ticks-{}-{}",
        std::process::id(),
        Local::now().timestamp_micros()
    ));
    fs::create_dir(&path)?;
    let tmp = Temp(path);
    let paths = CapyPaths::resolve(Some(&tmp.0.join("config.toml")), Some(&tmp.0))?;
    paths.ensure_dirs()?;
    let key = "ab".repeat(32);
    let db = CapyDb::open_with_key(&paths.db_file, &key)?;
    let mut engine = DaemonEngine::new(
        CapyConfig::default(),
        paths.clone(),
        db,
        Synthetic { tick: 0 },
    );
    let start = Local::now() - Duration::seconds(7500);
    let mut captured = Vec::new();
    let clock = Instant::now();
    for i in 1..=2500 {
        let t = Instant::now();
        let outcome = engine.tick(start + Duration::seconds(i * 3))?;
        let micros = t.elapsed().as_micros();
        match i % 10 {
            0 => assert_eq!(outcome, TickOutcome::PausedPrivacy("screen_locked")),
            5 => assert_eq!(outcome, TickOutcome::SkippedPrivacy("incognito_window")),
            _ => {
                assert!(matches!(
                    outcome,
                    TickOutcome::Captured {
                        boxes_count: 120,
                        ..
                    }
                ));
                captured.push(micros);
            }
        }
    }
    let elapsed = clock.elapsed().as_secs_f64();
    drop(engine);
    let db = CapyDb::open_with_key(&paths.db_file, &key)?;
    let stats = db.get_stats(start.timestamp(), &paths.chunks_dir)?;
    assert_eq!((stats.total_sessions, stats.active_frames), (2000, 2000));
    for id in 1..=2000 {
        let i = id + (id - 1) / 4;
        let row = db.read_session_detail(id)?.unwrap();
        assert_eq!(row.session.window_title, Some(format!("Task {i}")));
        assert_eq!(row.frames.len(), 1);
        assert!(row.frames[0].has_ocr_boxes);
        assert_eq!(row.frames[0].captured_at, start.timestamp() + 3 * i);
    }
    captured.sort_unstable();
    println!("ticks=2500 allowed=2000 denied=500 seconds={elapsed:.3} allowed_us p50={} p95={} p99={} max={}",
        captured[999], captured[1899], captured[1979], captured[1999]);
    Ok(())
}
