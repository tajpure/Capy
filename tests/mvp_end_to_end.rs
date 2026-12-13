use anyhow::Result;
use capy::bridge::{
    CaptureFrameResponse, CaptureProvider, ContextSnapshot, MacOSCaptureProvider, OcrBox,
    PermissionStatus,
};
use capy::config::{parse_duration_secs, CapyConfig, CapyPaths};
use capy::daemon::{DaemonEngine, TickOutcome};
use capy::db::{compress_ocr_boxes, decompress_ocr_boxes, CapyDb, NewFrame, NewSession};
use capy::init::{configure_mcp_clients, discover_mcp_clients};
use capy::mcp::handle_jsonrpc_message;
use capy::pipeline::{estimate_tokens, CleaningPipeline};
use chrono::{Local, TimeZone};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_test_dir(label: &str) -> PathBuf {
    let seq = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "capy_test_{}_{}_{}",
        label,
        std::process::id(),
        seq
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

fn box_at(text: &str, x: f32, y: f32) -> OcrBox {
    OcrBox {
        text: text.to_string(),
        x,
        y,
        w: 0.2,
        h: 0.02,
        confidence: 0.98,
    }
}

fn mvp_fx() -> Value {
    serde_json::from_str(include_str!("fixtures/mvp_cjk.json")).expect("valid mvp_cjk.json")
}

#[test]
fn test_l2_l3_l4_cleaning_pipeline_and_short_cjk_handling() {
    let fx = mvp_fx();
    let mut pipeline = CleaningPipeline::new();
    let base_ts = 1_765_450_000_i64;

    // Simulate 4 consecutive frames in WeChat:
    // - Static UI chrome at identical grid positions: sidebar headers at (0.05, 0.02) and (0.08, 0.20)
    // - Scrolling chat content with OCR punctuation jitter + distinct 2-char CJK headers
    for i in 0..4 {
        let dynamic_line = match i {
            0 => fx["l2_quote_line_a"].as_str().unwrap(),
            1 => fx["l2_quote_line_b"].as_str().unwrap(), // Single punctuation OCR jitter (>0.85 trigram Jaccard)
            2 => fx["short_term_quote"].as_str().unwrap(),
            _ => fx["short_term_contract"].as_str().unwrap(),
        };
        let boxes = vec![
            box_at(fx["static_topbar"].as_str().unwrap(), 0.05, 0.01),
            box_at(fx["static_sidebar"].as_str().unwrap(), 0.08, 0.20),
            box_at(dynamic_line, 0.45, 0.35 + (i as f32 * 0.05)),
        ];

        let flushed = pipeline.ingest(capy::pipeline::Observation {
            now_ts: base_ts + i * 3,
            app_bundle_id: "com.tencent.xinWeChat",
            app_name: "WeChat",
            window_title: Some(fx["chat_group_title"].as_str().unwrap()),
            url: None,
            context_anchor: Some(fx["chat_group_anchor"].as_str().unwrap()),
            raw_boxes: &boxes,
            frame_record: None,
            visible_text: None,
        });
        assert!(
            flushed.is_empty(),
            "Should stay in L4 buffer within 5m & <4000 chars"
        );
    }

    // Now simulate a 5th frame where static sidebar item appears again alongside a new message;
    // L2 must strip the static sidebar item (streak >= 3), while keeping the new message.
    let mut temp_l2_check = pipeline
        .flush(base_ts + 15)
        .expect("Expected flushed WeChat session");

    // Verify L3 deduplicated the jittered duplicate sentence while keeping both distinct 2-char CJK titles.
    let lines: Vec<&str> = temp_l2_check.session.content.lines().collect();
    let quote_sentence_count = lines.iter().filter(|l| l.contains("128,000")).count();
    assert_eq!(
        quote_sentence_count, 1,
        "L3 trigram Jaccard must collapse OCR jitter duplicate: {:?}",
        lines
    );
    assert!(
        lines.contains(&fx["short_term_quote"].as_str().unwrap())
            && lines.contains(&fx["short_term_contract"].as_str().unwrap()),
        "L3 short-line rule must preserve distinct 2-char CJK titles: {:?}",
        lines
    );

    // Explicitly verify L2 spatial UI filter drops static chrome after 2 frames (streak >= 3)
    let mut l2 = capy::pipeline::SpatialUiFilter::new();
    let chrome = vec![
        box_at("100% Fri 20:30", 0.90, 0.01),
        box_at("Dynamic Body Line 1", 0.40, 0.50),
    ];
    assert_eq!(l2.filter_boxes("com.google.Chrome", &chrome).len(), 2);
    assert_eq!(
        l2.filter_boxes(
            "com.google.Chrome",
            &[
                box_at("100% Fri 20:30", 0.90, 0.01),
                box_at("Dynamic Body Line 2", 0.40, 0.50)
            ]
        )
        .len(),
        2
    );
    let frame3_filtered = l2.filter_boxes(
        "com.google.Chrome",
        &[
            box_at("100% Fri 20:30", 0.90, 0.01),
            box_at("Dynamic Body Line 3", 0.40, 0.50),
        ],
    );
    assert_eq!(
        frame3_filtered.len(),
        1,
        "L2 must strip persistent top-bar chrome on 3rd consecutive frame at identical grid coordinate"
    );
    assert_eq!(frame3_filtered[0].text, "Dynamic Body Line 3");

    // Verify L4 flushes automatically when switching URL / App or exceeding 5 minutes
    let _ = pipeline.ingest(capy::pipeline::Observation {
        now_ts: base_ts + 20,
        app_bundle_id: "com.google.Chrome",
        app_name: "Google Chrome",
        window_title: Some("Capy Architecture"),
        url: Some("https://github.com/capy-ai/capy"),
        context_anchor: Some("url:github.com/capy-ai/capy"),
        raw_boxes: &[box_at(
            "Local cross-window context sharing tool for macOS",
            0.3,
            0.3,
        )],
        frame_record: None,
        visible_text: None,
    });
    let switched = pipeline.ingest(capy::pipeline::Observation {
        now_ts: base_ts + 25,
        app_bundle_id: "com.todesktop.230313mzl4w4u92",
        app_name: "Cursor",
        window_title: Some("pipeline.rs — capy"),
        url: None,
        context_anchor: Some("project:capy"),
        raw_boxes: &[box_at("pub struct CleaningPipeline", 0.3, 0.4)],
        frame_record: None,
        visible_text: None,
    });
    assert_eq!(
        switched.len(),
        1,
        "Switching app/URL must immediately flush previous L4 session"
    );
    assert_eq!(switched[0].session.app_name, "Google Chrome");
    temp_l2_check.session.content.clear();
}

#[test]
fn test_sqlite_fts5_cjk_fallback_7day_wipe_and_burn() -> Result<()> {
    let dir = temp_test_dir("db_fts_wipe");
    let db_path = dir.join("capy.db");
    let chunks_dir = dir.join("chunks");
    let audio_dir = dir.join("audio");
    fs::create_dir_all(&chunks_dir)?;
    fs::create_dir_all(&audio_dir)?;

    let mut db = CapyDb::open(&db_path)?;
    let now_ts = Local::now().timestamp();
    let eight_days_ago = now_ts - 8 * 86_400;
    let ten_mins_ago = now_ts - 600;

    let fx = mvp_fx();
    // 1. Test zstd OCR bounding box compression roundtrip
    let sample_boxes = vec![
        box_at(fx["ocr_quote_doc"].as_str().unwrap(), 0.12, 0.25),
        box_at("Total: $49 one-time", 0.12, 0.30),
    ];
    let zstd_blob = compress_ocr_boxes(&sample_boxes)?;
    let decoded_boxes = decompress_ocr_boxes(&zstd_blob)?;
    assert_eq!(sample_boxes, decoded_boxes);

    // 2. Insert an 8-day-old session with a real visual snapshot file on disk
    let old_snap = chunks_dir.join("old_frame.heic");
    fs::write(&old_snap, b"fake-heic-8days-old")?;
    db.insert_session_with_frames(
        &NewSession {
            source_type: "screen".to_string(),
            app_bundle_id: "com.tencent.xinWeChat".to_string(),
            app_name: "WeChat".to_string(),
            window_title: Some(fx["supplier_title"].as_str().unwrap().to_string()),
            url: None,
            context_anchor: Some(fx["supplier_anchor"].as_str().unwrap().to_string()),
            content: fx["supplier_content"].as_str().unwrap().to_string(),
            token_estimate: 28,
            started_at: eight_days_ago,
            ended_at: eight_days_ago + 60,
        },
        &[NewFrame {
            video_chunk_path: old_snap.to_string_lossy().into_owned(),
            frame_offset_ms: 0,
            ocr_boxes_zstd: Some(zstd_blob.clone()),
            captured_at: eight_days_ago,
        }],
    )?;

    // 3. Insert a recent session (10 mins ago) with a real visual snapshot file on disk
    let new_snap = chunks_dir.join("new_frame.heic");
    fs::write(&new_snap, b"fake-heic-recent")?;
    db.insert_session_with_frames(
        &NewSession {
            source_type: "screen".to_string(),
            app_bundle_id: "com.google.Chrome".to_string(),
            app_name: "Google Chrome".to_string(),
            window_title: Some("Stripe Pricing Spec".to_string()),
            url: Some("https://github.com/capy-ai/capy/issues/12".to_string()),
            context_anchor: Some("url:github.com/capy-ai/capy".to_string()),
            content: fx["pricing_content"].as_str().unwrap().to_string(),
            token_estimate: 32,
            started_at: ten_mins_ago,
            ended_at: ten_mins_ago + 45,
        },
        &[NewFrame {
            video_chunk_path: new_snap.to_string_lossy().into_owned(),
            frame_offset_ms: 0,
            ocr_boxes_zstd: Some(zstd_blob),
            captured_at: ten_mins_ago,
        }],
    )?;

    // 4. Verify >=3 char FTS5 trigram search AND 1-2 char CJK fallback
    let fts_hits = db.search_sessions("brew install", None, None, 10, 150)?;
    assert_eq!(fts_hits.len(), 1);
    assert_eq!(fts_hits[0].app_name, "Google Chrome");

    let short_cjk_hits = db.search_sessions(
        fx["short_term_quote"].as_str().unwrap(),
        None,
        Some("WeChat"),
        10,
        150,
    )?;
    assert_eq!(
        short_cjk_hits.len(),
        1,
        "2-char CJK query must succeed via LIKE fallback"
    );
    assert!(short_cjk_hits[0].snippet.contains("35000"));

    // 5. Run 7-day auto-wipe loop: old frame file & row must be deleted, permanent text must survive!
    let purge = db.purge_expired_media(7, now_ts)?;
    assert_eq!(purge.deleted_frame_rows, 1);
    assert_eq!(purge.deleted_frame_files, 1);
    assert!(
        !old_snap.exists(),
        "8-day-old visual file must be physically unlinked"
    );
    assert!(
        new_snap.exists(),
        "Recent visual file within 7 days must be preserved"
    );

    let still_searchable =
        db.search_sessions(fx["supplier_query"].as_str().unwrap(), None, None, 10, 150)?;
    assert_eq!(
        still_searchable.len(),
        1,
        "Permanent text memory older than 7 days must remain intact after visual wipe"
    );

    // 6. Run `burn` for last 15 minutes: recent session, FTS5 index, and new_snap must all be destroyed!
    let burn = db.burn_since(now_ts - 15 * 60)?;
    assert_eq!(burn.deleted_sessions, 1);
    assert_eq!(burn.deleted_frame_files, 1);
    assert!(
        !new_snap.exists(),
        "Burned visual file must be physically deleted"
    );

    let burned_search = db.search_sessions("brew install", None, None, 10, 150)?;
    assert!(
        burned_search.is_empty(),
        "Burned session must vanish from FTS5 index immediately"
    );

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

struct MockCaptureProvider {
    queue: VecDeque<(ContextSnapshot, CaptureFrameResponse)>,
    capture_calls: usize,
}

impl MockCaptureProvider {
    fn new(items: Vec<(ContextSnapshot, CaptureFrameResponse)>) -> Self {
        Self {
            queue: items.into_iter().collect(),
            capture_calls: 0,
        }
    }
}

impl CaptureProvider for MockCaptureProvider {
    fn check_permissions(&self) -> Result<PermissionStatus> {
        Ok(PermissionStatus {
            screen_capture: true,
            accessibility: true,
        })
    }

    fn poll_context(&mut self) -> Result<ContextSnapshot> {
        Ok(self.queue.front().expect("mock queue not empty").0.clone())
    }

    fn take_signature(&mut self) -> Option<Vec<u8>> {
        Some(vec![0xaa; 1024])
    }
    fn capture_and_ocr(
        &mut self,
        request: capy::bridge::CaptureRequest<'_>,
    ) -> Result<CaptureFrameResponse> {
        let snapshot = request.snapshot;
        self.capture_calls += 1;
        let (_, resp) = self.queue.pop_front().expect("mock queue pop");
        if let Some(out) = snapshot {
            out.extend_from_slice(b"mock-heic");
        }
        Ok(resp)
    }
}

fn pop_front_on_skip(engine: &mut DaemonEngine<MockCaptureProvider>) {
    let _ = engine.provider.queue.pop_front();
}

#[test]
fn test_privacy_circuit_breakers_and_daemon_engine() -> Result<()> {
    let dir = temp_test_dir("privacy_daemon");
    let cfg_path = dir.join("config.toml");
    let data_dir = dir.join("data");
    let paths = CapyPaths::resolve(Some(&cfg_path), Some(&data_dir))?;
    paths.ensure_dirs()?;
    let config = paths.initialize_config()?;
    assert!(config.save_images());
    let db = CapyDb::open(&paths.db_file)?;

    let ok_resp = CaptureFrameResponse {
        status: "ok".to_string(),
        diff_ratio: 0.12,
        width: 1920,
        height: 1080,
        boxes: vec![box_at("Working on Capy Rust engine MVP", 0.2, 0.3)],
        error: None,
    };

    let scenarios = vec![
        // 1. Normal coding window -> Captured
        (
            ContextSnapshot {
                is_locked: false,
                idle_seconds: 1.0,
                app_bundle_id: "com.todesktop.230313mzl4w4u92".to_string(),
                app_name: "Cursor".to_string(),
                window_title: Some("main.rs — capy".to_string()),
                url: None,
                document_path: None,
                is_incognito: false,
                is_fullscreen: false,
                window_bounds: Some([100.0, 100.0, 1200.0, 800.0]),
            },
            ok_resp.clone(),
        ),
        // 2. 1Password foreground -> Privacy circuit breaker must skip BEFORE capture_and_ocr!
        (
            ContextSnapshot {
                is_locked: false,
                idle_seconds: 0.5,
                app_bundle_id: "com.1password.1password".to_string(),
                app_name: "1Password".to_string(),
                window_title: Some("Vault — Passwords".to_string()),
                url: None,
                document_path: None,
                is_incognito: false,
                is_fullscreen: false,
                window_bounds: Some([100.0, 100.0, 1200.0, 800.0]),
            },
            ok_resp.clone(),
        ),
        // 3. Chrome Incognito -> SkippedPrivacy("incognito_window")
        (
            ContextSnapshot {
                is_locked: false,
                idle_seconds: 0.5,
                app_bundle_id: "com.google.Chrome".to_string(),
                app_name: "Google Chrome".to_string(),
                window_title: Some("Secret Research (Incognito)".to_string()),
                url: Some("https://example.com".to_string()),
                document_path: None,
                is_incognito: true,
                is_fullscreen: false,
                window_bounds: Some([100.0, 100.0, 1200.0, 800.0]),
            },
            ok_resp.clone(),
        ),
        // 4. Online banking / payment URL -> SkippedPrivacy("sensitive_url")
        (
            ContextSnapshot {
                is_locked: false,
                idle_seconds: 0.5,
                app_bundle_id: "com.google.Chrome".to_string(),
                app_name: "Google Chrome".to_string(),
                window_title: Some("Payment Checkout".to_string()),
                url: Some("https://excashier.alipay.com/standard/auth.htm".to_string()),
                document_path: None,
                is_incognito: false,
                is_fullscreen: false,
                window_bounds: Some([100.0, 100.0, 1200.0, 800.0]),
            },
            ok_resp.clone(),
        ),
        // 5. Screen locked -> PausedPrivacy("screen_locked")
        (
            ContextSnapshot {
                is_locked: true,
                idle_seconds: 10.0,
                app_bundle_id: "com.apple.loginwindow".to_string(),
                app_name: "loginwindow".to_string(),
                window_title: None,
                url: None,
                document_path: None,
                is_incognito: false,
                is_fullscreen: false,
                window_bounds: Some([100.0, 100.0, 1200.0, 800.0]),
            },
            ok_resp,
        ),
    ];

    let mut engine = DaemonEngine::new(config, paths, db, MockCaptureProvider::new(scenarios));
    let t0 = Local
        .with_ymd_and_hms(2026, 12, 11, 14, 0, 0)
        .single()
        .unwrap();

    // Tick 1: Cursor -> Captured
    let out1 = engine.tick(t0)?;
    assert!(matches!(out1, TickOutcome::Captured { .. }));
    assert_eq!(engine.provider.capture_calls, 1);

    let path = engine
        .paths
        .chunks_dir
        .join("2026-12-11")
        .join(format!("frame_{}_0.heic", t0.timestamp()));
    let ciphertext = fs::read(path)?;
    assert!(ciphertext.starts_with(b"CAPYIMG\x01"));
    assert_eq!(ciphertext.len(), b"mock-heic".len() + 36);
    assert!(!ciphertext.windows(9).any(|v| v == b"mock-heic"));

    // Tick 2: 1Password -> SkippedPrivacy("denied_app"), flushes Cursor session, 0 new capture calls!
    let out2 = engine.tick(t0 + chrono::Duration::seconds(2))?;
    assert_eq!(out2, TickOutcome::SkippedPrivacy("denied_app"));
    assert_eq!(
        engine.provider.capture_calls, 1,
        "Must NEVER capture screen pixels when 1Password is active"
    );
    pop_front_on_skip(&mut engine);

    // Tick 3: Incognito -> SkippedPrivacy("incognito_window")
    let out3 = engine.tick(t0 + chrono::Duration::seconds(4))?;
    assert_eq!(out3, TickOutcome::SkippedPrivacy("incognito_window"));
    assert_eq!(engine.provider.capture_calls, 1);
    pop_front_on_skip(&mut engine);

    // Tick 4: Alipay URL -> SkippedPrivacy("sensitive_url")
    let out4 = engine.tick(t0 + chrono::Duration::seconds(6))?;
    assert_eq!(out4, TickOutcome::SkippedPrivacy("sensitive_url"));
    assert_eq!(engine.provider.capture_calls, 1);
    pop_front_on_skip(&mut engine);

    // Tick 5: Lock screen -> PausedPrivacy("screen_locked")
    let out5 = engine.tick(t0 + chrono::Duration::seconds(8))?;
    assert_eq!(out5, TickOutcome::PausedPrivacy("screen_locked"));
    assert_eq!(engine.provider.capture_calls, 1);

    // Confirm only the clean Cursor session was persisted
    let hits = engine
        .db
        .search_sessions("Capy Rust", None, None, 10, 150)?;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].context_anchor.as_deref(), Some("project:capy"));

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn test_mcp_two_stage_tools_and_context_resume_and_init() -> Result<()> {
    let dir = temp_test_dir("mcp_resume_init");
    let db_path = dir.join("capy.db");
    let mut db = CapyDb::open(&db_path)?;

    // Keep the complete fixture on one local day even when tests run just after midnight.
    let day = Local::now().date_naive().pred_opt().unwrap();
    let base_ts = Local
        .from_local_datetime(&day.and_hms_opt(12, 0, 0).unwrap())
        .single()
        .unwrap()
        .timestamp();

    let fx = mvp_fx();
    // Stitch cross-app workflow around Gateway Refactor topic:
    // 1) Chrome viewing RFC doc
    db.insert_session_with_frames(
        &NewSession {
            source_type: "screen".to_string(),
            app_bundle_id: "com.google.Chrome".to_string(),
            app_name: "Google Chrome".to_string(),
            window_title: Some("Gateway Retry RFC".to_string()),
            url: Some("https://github.com/acme/gateway/pull/88".to_string()),
            context_anchor: Some("url:github.com/acme/gateway".to_string()),
            content: fx["gateway_ruled_out"].as_str().unwrap().to_string(),
            token_estimate: 35,
            started_at: base_ts - 180,
            ended_at: base_ts - 60,
        },
        &[],
    )?;

    // 2) Opt-in meeting audio session ([Me]/[Other] transcript)
    db.insert_session_with_frames(
        &NewSession {
            source_type: "audio".to_string(),
            app_bundle_id: "com.capy.rec".to_string(),
            app_name: "Capy Rec".to_string(),
            window_title: Some(fx["gateway_review_title"].as_str().unwrap().to_string()),
            url: None,
            context_anchor: Some(fx["gateway_review_anchor"].as_str().unwrap().to_string()),
            content: fx["gateway_review_transcript"]
                .as_str()
                .unwrap()
                .to_string(),
            token_estimate: 52,
            started_at: base_ts,
            ended_at: base_ts + 120,
        },
        &[],
    )?;

    // 3) Bulk sessions to verify search_memory < 2,000 token budget enforcement
    for idx in 0..25 {
        let filler = format!(
            "{} #{}: {} {}",
            fx["load_test_prefix"].as_str().unwrap(),
            idx,
            fx["load_test_mid"].as_str().unwrap(),
            fx["load_test_repeat"].as_str().unwrap().repeat(30)
        );
        db.insert_session_with_frames(
            &NewSession {
                source_type: "screen".to_string(),
                app_bundle_id: "com.apple.Terminal".to_string(),
                app_name: "Terminal".to_string(),
                window_title: Some("loadtest".to_string()),
                url: None,
                context_anchor: Some("app:Terminal".to_string()),
                token_estimate: estimate_tokens(&filler),
                content: filler,
                started_at: base_ts - 3600 + idx * 10,
                ended_at: base_ts - 3595 + idx * 10,
            },
            &[],
        )?;
    }

    // Verify MCP `initialize` & `tools/list`
    let init_resp = handle_jsonrpc_message(
        &db,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2024-11-05" }
        }),
    )
    .expect("init response");
    assert_eq!(init_resp["result"]["serverInfo"]["name"], "capy");

    let tools_resp = handle_jsonrpc_message(
        &db,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    )
    .expect("tools/list response");
    let tool_names: Vec<&str> = tools_resp["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        tool_names,
        vec![
            "search_memory",
            "get_timeline_overview",
            "read_session_detail",
            "resume_context"
        ]
    );

    // Verify `search_memory` enforces < 2,000 token cap
    let search_resp = handle_jsonrpc_message(
        &db,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "search_memory",
                "arguments": { "query": fx["gateway_topic"].as_str().unwrap(), "time_range": "7d", "limit": 30 }
            }
        }),
    )
    .unwrap();
    let search_text = search_resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(
        estimate_tokens(search_text) <= 2050,
        "search_memory output must stay within ~2k token budget"
    );

    // Verify `get_timeline_overview`
    let timeline_resp = handle_jsonrpc_message(
        &db,
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "get_timeline_overview",
                "arguments": { "date": day.to_string() }
            }
        }),
    )
    .unwrap();
    let timeline_text = timeline_resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(timeline_text.contains("Capy Rec") && timeline_text.contains("Google Chrome"));

    // Verify `resume_context` stitches primary audio session + lateral Chrome PR URL!
    let resume_resp = handle_jsonrpc_message(
        &db,
        &json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "resume_context",
                "arguments": {
                    "topic": fx["gateway_review_title"].as_str().unwrap(),
                    "lookback_days": 14,
                    "window_minutes": 10
                }
            }
        }),
    )
    .unwrap();
    let resume_text = resume_resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(resume_text.contains("retry middleware"));
    assert!(resume_text.contains("https://github.com/acme/gateway/pull/88"));
    assert!(resume_text.contains(fx["gateway_ruled_out_snippet"].as_str().unwrap()));

    // Verify `capy grant` / `capy revoke` manual MCP opt-in in isolated fake HOME
    let fake_home = dir.join("fake_home");
    fs::create_dir_all(fake_home.join(".claude"))?;
    fs::create_dir_all(fake_home.join(".codex"))?;
    fs::write(
        fake_home.join(".codex").join("config.toml"),
        "model = \"gpt-5-codex\"\n",
    )?;
    fs::create_dir_all(fake_home.join(".gemini").join("antigravity"))?;

    let fake_bin = PathBuf::from("/opt/homebrew/bin/capy");

    // 1. Discover without modifying anything
    let discovered = discover_mcp_clients(&fake_home);
    assert!(discovered
        .iter()
        .any(|c| c.id == "claude-code" && c.detected && !c.mcp_enabled));
    assert!(discovered
        .iter()
        .any(|c| c.id == "codex" && c.detected && !c.mcp_enabled));
    assert!(discovered
        .iter()
        .any(|c| c.id == "antigravity" && c.detected && !c.mcp_enabled));

    // 2. Calling configure with empty grant_ids must leave all configs untouched
    let noop_outcomes = configure_mcp_clients(&fake_home, &fake_bin, None, None, &[], &[], false)?;
    assert!(noop_outcomes.iter().all(|o| o.action != "configured"));
    assert!(!fake_home.join(".claude.json").exists());

    // 3. Manually grant ONLY Claude Code and Codex (Antigravity must remain untouched)
    let outcomes = configure_mcp_clients(
        &fake_home,
        &fake_bin,
        None,
        None,
        &["claude-code".to_string(), "codex".to_string()],
        &[],
        false,
    )?;
    let configured: Vec<&str> = outcomes
        .iter()
        .filter(|o| o.action == "configured")
        .map(|o| o.agent_name.as_str())
        .collect();
    assert_eq!(configured, vec!["Claude Code", "Codex"]);
    assert!(!fake_home
        .join(".gemini")
        .join("antigravity")
        .join("mcp_config.json")
        .exists());

    // Check existing Codex setting was preserved alongside `[mcp_servers.capy]`
    let codex_after = fs::read_to_string(fake_home.join(".codex").join("config.toml"))?;
    assert!(codex_after.contains("gpt-5-codex") && codex_after.contains("[mcp_servers.capy]"));

    let claude_json: Value =
        serde_json::from_str(&fs::read_to_string(fake_home.join(".claude.json"))?)?;
    assert_eq!(
        claude_json["mcpServers"]["capy"]["command"],
        "/opt/homebrew/bin/capy"
    );

    // 4. Revoke Codex while keeping Claude Code enabled
    let revoke_outcomes = configure_mcp_clients(
        &fake_home,
        &fake_bin,
        None,
        None,
        &[],
        &["codex".to_string()],
        false,
    )?;
    assert!(revoke_outcomes
        .iter()
        .any(|o| o.id == "codex" && o.action == "revoked"));
    assert!(revoke_outcomes
        .iter()
        .any(|o| o.id == "claude-code" && o.action == "unchanged_enabled"));
    let codex_revoked = fs::read_to_string(fake_home.join(".codex").join("config.toml"))?;
    assert!(codex_revoked.contains("gpt-5-codex") && !codex_revoked.contains("[mcp_servers.capy]"));

    assert_eq!(parse_duration_secs("15m")?, 900);
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn test_live_macos_swift_bridge_ffi_smoke() -> Result<()> {
    let mut provider = MacOSCaptureProvider::new();
    let perms = provider.check_permissions()?;
    // Should return valid booleans without crashing or leaking
    let _ = (perms.screen_capture, perms.accessibility);

    let ctx = provider.poll_context()?;
    assert!(!ctx.app_bundle_id.is_empty());
    assert!(!ctx.app_name.is_empty());
    assert!(ctx.idle_seconds >= 0.0);

    let apps = MacOSCaptureProvider::list_installed_apps()?;
    assert!(
        !apps.is_empty(),
        "Expected at least one installed macOS app"
    );
    assert!(apps
        .iter()
        .all(|a| !a.name.is_empty() && !a.bundle_id.is_empty()));
    Ok(())
}

#[test]
fn test_capy_status_reports_major_resource_consumption() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("capy_status_res_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let data_dir = dir.join("data");
    let config_file = dir.join("config.toml");
    let today_folder = Local::now().format("%Y-%m-%d").to_string();
    fs::create_dir_all(data_dir.join("chunks").join(&today_folder))?;

    // Seed storage files so breakdown is non-zero
    fs::write(
        data_dir
            .join("chunks")
            .join(&today_folder)
            .join("frame_1.heic"),
        vec![0_u8; 4096],
    )?;
    fs::write(data_dir.join("capyd.log"), "[capyd] started\n")?;
    // Point PID file to current test process so daemon appears running with live metrics
    fs::write(
        data_dir.join("capyd.pid"),
        format!("{}\n", std::process::id()),
    )?;

    let owner = fs::File::open(data_dir.join("capyd.pid"))?;
    owner.try_lock()?;
    let capy_bin = env!("CARGO_BIN_EXE_capy");

    // 1. Verify JSON output
    let json_out = std::process::Command::new(capy_bin)
        .args([
            "--config",
            config_file.to_str().unwrap(),
            "--data-dir",
            data_dir.to_str().unwrap(),
            "status",
            "--json",
        ])
        .output()?;
    assert!(
        json_out.status.success(),
        "capy status --json failed: {}",
        String::from_utf8_lossy(&json_out.stderr)
    );
    let payload: Value = serde_json::from_slice(&json_out.stdout)?;
    assert_eq!(payload["running"], true);
    assert!(
        payload["resources"]["process"]["rss_bytes"]
            .as_u64()
            .unwrap_or(0)
            > 0
    );
    assert!(
        payload["resources"]["process"]["threads"]
            .as_i64()
            .unwrap_or(0)
            >= 1
    );
    let disk_size = data_dir
        .join("chunks")
        .join(&today_folder)
        .join("frame_1.heic")
        .metadata()?
        .len();
    assert_eq!(disk_size, 4096 + 36);
    assert_eq!(
        payload["resources"]["storage"]["visual_cache_bytes"],
        disk_size
    );
    assert_eq!(
        payload["resources"]["storage"]["today_visual_cache_bytes"],
        disk_size
    );
    assert!(
        payload["resources"]["storage"]["log_bytes"]
            .as_u64()
            .unwrap_or(0)
            > 0
    );
    assert!(
        payload["resources"]["storage"]["total_bytes"]
            .as_u64()
            .unwrap_or(0)
            >= 4096
    );

    // 2. Verify human-readable output
    let text_out = std::process::Command::new(capy_bin)
        .args([
            "--config",
            config_file.to_str().unwrap(),
            "--data-dir",
            data_dir.to_str().unwrap(),
            "status",
        ])
        .output()?;
    assert!(text_out.status.success());
    let stdout = String::from_utf8_lossy(&text_out.stdout);
    assert!(stdout.contains("Resources"), "stdout:\n{}", stdout);
    assert!(stdout.contains("Memory (RAM)"), "stdout:\n{}", stdout);
    assert!(stdout.contains("CPU"), "stdout:\n{}", stdout);
    assert!(stdout.contains("Storage"), "stdout:\n{}", stdout);
    assert!(stdout.contains("SQLite Index"), "stdout:\n{}", stdout);
    assert!(stdout.contains("Visual Cache"), "stdout:\n{}", stdout);
    assert!(stdout.contains("Daemon Log"), "stdout:\n{}", stdout);

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn test_cli_whitelist_and_blacklist_config() -> Result<()> {
    let dir = temp_test_dir("cli_allow_deny");
    let config_file = dir.join("config.toml");
    let data_dir = dir.join("data");
    fs::create_dir_all(&data_dir)?;

    let capy_bin = env!("CARGO_BIN_EXE_capy");
    let run_cli = |extra: &[&str]| -> Result<Value> {
        let mut args = vec![
            "--config",
            config_file.to_str().unwrap(),
            "--data-dir",
            data_dir.to_str().unwrap(),
        ];
        args.extend_from_slice(extra);
        let out = std::process::Command::new(capy_bin).args(&args).output()?;
        assert!(
            out.status.success(),
            "capy {:?} failed: {}",
            extra,
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(serde_json::from_slice(&out.stdout)?)
    };

    // 1. Add whitelist apps (with deduplication)
    let added = run_cli(&[
        "config", "allow", "add", "Cursor", "iTerm2", "cursor", "--json",
    ])?;
    assert_eq!(added["allow_apps"], serde_json::json!(["Cursor", "iTerm2"]));

    // 2. Remove one whitelist app
    let removed = run_cli(&["config", "allow", "remove", "iterm2", "--json"])?;
    assert_eq!(removed["allow_apps"], serde_json::json!(["Cursor"]));

    // 3. Add custom blacklist app, title, and URL
    let deny_app = run_cli(&[
        "config",
        "deny",
        "add",
        "WeChat",
        "com.tencent.xinWeChat",
        "--json",
    ])?;
    assert!(deny_app["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "WeChat"));

    let fx = mvp_fx();
    let deny_title_pat = fx["deny_title_pattern"].as_str().unwrap();
    let deny_title = run_cli(&[
        "config",
        "deny",
        "add",
        "--kind",
        "title",
        deny_title_pat,
        "--json",
    ])?;
    assert!(deny_title["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == deny_title_pat));

    let deny_url = run_cli(&[
        "config",
        "deny",
        "add",
        "--kind",
        "url",
        "internal.corp",
        "--json",
    ])?;
    assert!(deny_url["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "internal.corp"));

    // 4. Verify reloaded config + privacy evaluation
    let loaded = CapyConfig::load_or_create(&config_file)?;
    let now = Local::now();

    let cursor_ctx = ContextSnapshot {
        is_locked: false,
        idle_seconds: 1.0,
        app_bundle_id: "com.todesktop.cursor".to_string(),
        app_name: "Cursor".to_string(),
        window_title: Some("main.rs — capy".to_string()),
        url: None,
        document_path: None,
        is_incognito: false,
        is_fullscreen: false,
        window_bounds: None,
    };
    assert_eq!(
        capy::privacy::evaluate_privacy(&loaded, &cursor_ctx, now),
        capy::privacy::PrivacyDecision::Allow
    );

    let notes_ctx = ContextSnapshot {
        app_bundle_id: "com.apple.Notes".to_string(),
        app_name: "Notes".to_string(),
        ..cursor_ctx.clone()
    };
    assert_eq!(
        capy::privacy::evaluate_privacy(&loaded, &notes_ctx, now),
        capy::privacy::PrivacyDecision::Skip("not_in_allow_apps")
    );

    let secret_title_ctx = ContextSnapshot {
        window_title: Some(fx["deny_title_sample"].as_str().unwrap().to_string()),
        ..cursor_ctx.clone()
    };
    assert_eq!(
        capy::privacy::evaluate_privacy(&loaded, &secret_title_ctx, now),
        capy::privacy::PrivacyDecision::Skip("denied_window_title")
    );

    // 5. Batch update via `config set` including direct capture/OCR/idle/threshold flags
    let set_res = run_cli(&[
        "config",
        "set",
        "--capture-interval-ms",
        "4500",
        "--ocr-level",
        "fast",
        "--idle-threshold-secs",
        "240",
        "--min-frame-diff-ratio",
        "0.05",
        "--fullscreen-video-diff-ratio",
        "0.75",
        "--allow-apps-json",
        "[]",
        "--deny-apps-json",
        "[\"WeChat\",\"1Password*\"]",
        "--json",
    ])?;
    assert_eq!(set_res["capture_interval_ms"], serde_json::json!(4500));
    assert_eq!(set_res["ocr_level"], serde_json::json!("fast"));
    assert_eq!(set_res["idle_threshold_secs"], serde_json::json!(240.0));
    assert_eq!(set_res["min_frame_diff_ratio"], serde_json::json!(0.05));
    assert_eq!(
        set_res["fullscreen_video_diff_ratio"],
        serde_json::json!(0.75)
    );
    assert_eq!(set_res["allow_apps"], serde_json::json!([]));
    assert_eq!(
        set_res["deny_apps"],
        serde_json::json!(["WeChat", "1Password*"])
    );

    // 6. Reset blacklist restores defaults
    let reset_res = run_cli(&["config", "deny", "reset", "--kind", "app", "--json"])?;
    assert!(reset_res["deny_apps"].as_array().unwrap().len() >= 10);

    // 7. `config show --json` exposes all updated fields & privacy lists
    let show_res = run_cli(&["config", "show", "--json"])?;
    assert_eq!(show_res["capture_interval_ms"], serde_json::json!(4500));
    assert_eq!(show_res["ocr_level"], serde_json::json!("fast"));
    assert_eq!(show_res["idle_threshold_secs"], serde_json::json!(240.0));
    assert!(show_res["allow_apps"].is_array());
    assert!(show_res["deny_apps"].is_array());
    assert!(show_res["deny_window_titles"].is_array());
    assert!(show_res["deny_url_keywords"].is_array());

    // 8. Validation rejects out-of-range values
    let bad_interval = std::process::Command::new(capy_bin)
        .arg("--config")
        .arg(&config_file)
        .arg("--data-dir")
        .arg(&data_dir)
        .args(["config", "set", "--capture-interval-ms", "500"])
        .output()?;
    assert!(!bad_interval.status.success());

    let bad_ocr = std::process::Command::new(capy_bin)
        .arg("--config")
        .arg(&config_file)
        .arg("--data-dir")
        .arg(&data_dir)
        .args(["config", "set", "--ocr-level", "turbo"])
        .output()?;
    assert!(!bad_ocr.status.success());

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}
