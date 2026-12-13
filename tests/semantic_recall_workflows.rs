use anyhow::Result;
use capy::db::{CapyDb, NewFrame, NewSession};
use capy::mcp::handle_jsonrpc_message;
use capy::pipeline::estimate_tokens;
use chrono::{Duration, Local, TimeZone};
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static WORKFLOW_TEST_COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_workflow_dir(label: &str) -> PathBuf {
    let seq = WORKFLOW_TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "capy_wf_test_{}_{}_{}",
        label,
        std::process::id(),
        seq
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp workflow test dir");
    dir
}

fn insert_session(
    db: &mut CapyDb,
    (source_type, bundle, app): (&str, &str, &str),
    (title, url, anchor): (Option<&str>, Option<&str>, Option<&str>),
    content: &str,
    started_at: i64,
    duration_secs: i64,
) -> Result<i64> {
    db.insert_session_with_frames(
        &NewSession {
            source_type: source_type.to_string(),
            app_bundle_id: bundle.to_string(),
            app_name: app.to_string(),
            window_title: title.map(str::to_string),
            url: url.map(str::to_string),
            context_anchor: anchor.map(str::to_string),
            content: content.to_string(),
            token_estimate: estimate_tokens(content),
            started_at,
            ended_at: started_at + duration_secs,
        },
        &[],
    )
}

fn wf_fx() -> serde_json::Value {
    serde_json::from_str(include_str!("fixtures/semantic_recall_cjk.json"))
        .expect("valid semantic_recall_cjk.json")
}

// ============================================================================
// Scenario 1: Long-horizon (120 days + 220 noise sessions) fuzzy semantic recall, relevance ranking & MCP budget control
// ============================================================================
#[test]
fn test_long_horizon_fuzzy_semantic_recall() -> Result<()> {
    let fx = wf_fx();
    let dir = temp_workflow_dir("long_horizon_fuzzy");
    let mut db = CapyDb::open(&dir.join("capy.db"))?;
    let now_ts = Local::now().timestamp();

    // 1. Seed 220 daily noise sessions across 120 days to simulate months of high-frequency activity
    for i in 0..220_i64 {
        let ts = now_ts - (i % 120) * 86_400 - (i * 317 % 28_800);
        insert_session(
            &mut db,
            ("screen", "com.google.Chrome", "Google Chrome"),
            (
                Some(&format!("Daily Feed #{}", i)),
                Some(&format!("https://news.example.com/post/{}", i)),
                Some("domain:news.example.com"),
            ),
            &format!(
                "{} {} {}",
                fx["s1_noise_prefix"].as_str().unwrap(),
                i,
                fx["s1_noise_suffix"].as_str().unwrap()
            ),
            ts,
            45,
        )?;
    }

    // 2. 95 days ago: English terminal log with 504 Gateway Timeout (no Chinese keywords)
    let ts_95d_ago = now_ts - 95 * 86_400;
    let gateway_timeout_id = insert_session(
        &mut db,
        ("screen",
        "com.googlecode.iterm2",
        "iTerm2",),
(        Some("prod-gateway-cluster — ssh"),
        None,
        Some("app:iTerm2"),),
        "upstream connect error: 504 Gateway Timeout; context deadline exceeded on envoy edge proxy. Fix: raise idle_timeout to 65s.",
        ts_95d_ago,
        120,
    )?;

    // 3. 1 day ago: weak noise containing only a single timeout term without gateway context
    let ts_1d_ago = now_ts - 86_400;
    let _weak_recent_id = insert_session(
        &mut db,
        ("screen", "com.tencent.xinWeChat", "WeChat"),
        (
            Some(fx["s1_weak_title"].as_str().unwrap()),
            None,
            Some(fx["s1_weak_anchor"].as_str().unwrap()),
        ),
        fx["s1_weak_content"].as_str().unwrap(),
        ts_1d_ago,
        30,
    )?;

    // 4. 60 days ago: WeChat session with non-adjacent quote & contract terms
    let ts_60d_ago = now_ts - 60 * 86_400;
    let quote_contract_id = insert_session(
        &mut db,
        ("screen", "com.tencent.xinWeChat", "WeChat"),
        (
            Some(fx["s1_quote_title"].as_str().unwrap()),
            None,
            Some(fx["s1_quote_anchor"].as_str().unwrap()),
        ),
        fx["s1_quote_content"].as_str().unwrap(),
        ts_60d_ago,
        90,
    )?;

    // 5. 45 days ago: English performance investigation (no Chinese keywords)
    let ts_45d_ago = now_ts - 45 * 86_400;
    let oom_id = insert_session(
        &mut db,
        ("screen",
        "com.todesktop.230313mzl4w4u92",
        "Cursor",),
(        Some("memory_profile.rs — core-engine"),
        None,
        Some("project:core-engine"),),
        "Found steady memory leak in worker cache causing OOM after 48h; p99 latency dropped from 420ms to 38ms after bounding LRU.",
        ts_45d_ago,
        180,
    )?;

    // Check A: cross-lingual fuzzy recall — CJK query recalls 95-day-old English 504 Gateway Timeout
    // and ranks it above 1-day-old weak delivery-timeout noise.
    let hits_gateway = db.search_sessions(
        fx["s1_query_gateway_timeout"].as_str().unwrap(),
        None,
        None,
        10,
        140,
    )?;
    assert!(
        !hits_gateway.is_empty(),
        "Fuzzy bilingual gateway+timeout query must recall 95-day-old 504 Gateway Timeout session"
    );
    assert_eq!(
        hits_gateway[0].session_id,
        gateway_timeout_id,
        "95-day-old high-relevance gateway+timeout hit must outrank 1-day-old weak noise: {:?}",
        hits_gateway
            .iter()
            .map(|h| (h.session_id, &h.window_title))
            .collect::<Vec<_>>()
    );
    assert!(
        hits_gateway[0].snippet.to_lowercase().contains("gateway")
            || hits_gateway[0].snippet.to_lowercase().contains("timeout"),
        "Snippet should center around matched semantic term: {}",
        hits_gateway[0].snippet
    );

    // Check B: non-adjacent multi-term recall in WeChat history
    let hits_quote = db.search_sessions(
        fx["s1_query_quote_contract"].as_str().unwrap(),
        None,
        Some("WeChat"),
        10,
        140,
    )?;
    assert_eq!(hits_quote.len(), 1);
    assert_eq!(hits_quote[0].session_id, quote_contract_id);
    assert!(hits_quote[0].snippet.contains("180,000"));

    // Check C: cross-lingual synonym recall matching 45-day-old Cursor OOM/memory leak session
    let hits_perf = db.search_sessions(
        fx["s1_query_perf_leak"].as_str().unwrap(),
        None,
        None,
        10,
        140,
    )?;
    assert!(
        hits_perf.iter().any(|h| h.session_id == oom_id),
        "Synonym query must recall 45-day-old memory leak / OOM session"
    );

    // Check D: MCP search_memory strictly enforces the < 2k token budget under heavy matches
    let mcp_resp = handle_jsonrpc_message(
        &db,
        &json!({
            "jsonrpc": "2.0",
            "id": 101,
            "method": "tools/call",
            "params": {
                "name": "search_memory",
                "arguments": {
                    "query": fx["s1_noise_query"].as_str().unwrap(),
                    "time_range": "all",
                    "limit": 50
                }
            }
        }),
    )
    .expect("MCP response");
    let text = mcp_resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("");
    let est_tokens = estimate_tokens(text);
    assert!(
        est_tokens <= 2000,
        "MCP search_memory must strictly enforce <2k token budget over long history, got {} tokens",
        est_tokens
    );

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

// ============================================================================
// Scenario 2: Daily & weekly report generation (same-day merge + multi-day aggregation)
// ============================================================================
#[test]
fn test_workflow_daily_and_weekly_report_generation() -> Result<()> {
    let dir = temp_workflow_dir("daily_weekly_report");
    let mut db = CapyDb::open(&dir.join("capy.db"))?;

    let today = Local::now().date_naive();
    let base_day_ts = |days_ago: i64, hour: u32, min: u32| -> i64 {
        let d = today - Duration::days(days_ago);
        let naive = d.and_hms_opt(hour, min, 0).expect("valid hms");
        Local
            .from_local_datetime(&naive)
            .earliest()
            .expect("valid local dt")
            .timestamp()
    };

    let fx = wf_fx();
    // Build today's workflow across 5 apps (including two Cursor sessions 60s apart to verify merging)
    insert_session(
        &mut db,
        ("screen", "com.todesktop.230313mzl4w4u92", "Cursor"),
        (Some("db.rs — capy"), None, Some("git:capy")),
        fx["s2_cursor_part1"].as_str().unwrap(),
        base_day_ts(0, 9, 30),
        180,
    )?;
    insert_session(
        &mut db,
        ("screen", "com.todesktop.230313mzl4w4u92", "Cursor"),
        (Some("db.rs — capy"), None, Some("git:capy")),
        fx["s2_cursor_part2"].as_str().unwrap(),
        base_day_ts(0, 9, 34), // 60s after previous end -> should merge into one TimelineItem
        240,
    )?;
    insert_session(
        &mut db,
        ("screen", "com.google.Chrome", "Google Chrome"),
        (
            Some("SQLite FTS5 Trigram Docs"),
            Some("https://www.sqlite.org/fts5.html"),
            Some("domain:sqlite.org"),
        ),
        fx["s2_chrome_fts5"].as_str().unwrap(),
        base_day_ts(0, 10, 15),
        300,
    )?;
    insert_session(
        &mut db,
        ("audio", "com.capy.rec", "Capy Rec"),
        (
            Some(fx["s2_meeting_title"].as_str().unwrap()),
            None,
            Some(fx["s2_meeting_anchor"].as_str().unwrap()),
        ),
        fx["s2_meeting_transcript"].as_str().unwrap(),
        base_day_ts(0, 14, 0),
        1800,
    )?;
    insert_session(
        &mut db,
        ("screen", "com.tencent.xinWeChat", "WeChat"),
        (
            Some(fx["s2_chat_title"].as_str().unwrap()),
            None,
            Some(fx["s2_chat_anchor"].as_str().unwrap()),
        ),
        fx["s2_chat_content"].as_str().unwrap(),
        base_day_ts(0, 16, 40),
        120,
    )?;

    // Seed key work records for the previous 4 days to verify 5-day weekly aggregation
    for d in 1..=4_i64 {
        insert_session(
            &mut db,
            ("screen", "com.todesktop.230313mzl4w4u92", "Cursor"),
            (
                Some(&format!("day{}_feature.rs — capy", d)),
                None,
                Some("git:capy"),
            ),
            &format!(
                "{}{} {}",
                fx["s2_prev_day_prefix"].as_str().unwrap(),
                d,
                fx["s2_prev_day_suffix"].as_str().unwrap()
            ),
            base_day_ts(d, 11, 0),
            900,
        )?;
    }

    // 1. Verify single-day timeline overview via MCP get_timeline_overview
    let today_str = today.format("%Y-%m-%d").to_string();
    let tl_today = db.get_timeline_overview(&today_str)?;
    assert_eq!(
        tl_today.total_sessions, 5,
        "Today should have 5 raw sessions"
    );
    assert_eq!(
        tl_today.items.len(),
        4,
        "Adjacent Cursor sessions within 120s must merge into 1 timeline block"
    );
    assert_eq!(tl_today.items[0].app_name, "Cursor");
    assert_eq!(tl_today.items[0].session_ids.len(), 2);
    assert!(tl_today.items.iter().any(|i| i.source_type == "audio"));
    assert!(tl_today
        .items
        .iter()
        .any(|i| i.url.as_deref() == Some("https://www.sqlite.org/fts5.html")));

    let mcp_tl = handle_jsonrpc_message(
        &db,
        &json!({
            "jsonrpc": "2.0",
            "id": 201,
            "method": "tools/call",
            "params": {
                "name": "get_timeline_overview",
                "arguments": { "date": today_str }
            }
        }),
    )
    .expect("MCP timeline response");
    let tl_md = mcp_tl["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("");
    assert!(tl_md.contains("Cursor") && tl_md.contains("Capy Rec") && tl_md.contains("WeChat"));

    // 2. Verify 5-day weekly aggregation produces structured timelines with complete durations & counts
    let mut weekly_sessions = 0usize;
    let mut weekly_active_secs = 0_i64;
    for d in 0..5_i64 {
        let ds = (today - Duration::days(d)).format("%Y-%m-%d").to_string();
        let overview = db.get_timeline_overview(&ds)?;
        weekly_sessions += overview.total_sessions;
        weekly_active_secs += overview.total_active_secs;
    }
    assert_eq!(
        weekly_sessions, 9,
        "5-day weekly rollup must capture all 9 sessions"
    );
    assert!(
        weekly_active_secs >= 6000,
        "Weekly active duration must aggregate accurately"
    );

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

// ============================================================================
// Scenario 3: Context resume after multi-day interruption (fuzzy topic + lateral cross-app stitching)
// ============================================================================
#[test]
fn test_workflow_context_resume_after_interruption() -> Result<()> {
    let dir = temp_workflow_dir("context_resume");
    let mut db = CapyDb::open(&dir.join("capy.db"))?;
    let now_ts = Local::now().timestamp();

    // Working on gateway refactor 5 days ago, then interrupted for 5 days
    let anchor_ts = now_ts - 5 * 86_400;

    // Companion context 1 (-6 min): Chrome reading Envoy circuit-breaker docs
    insert_session(
        &mut db,
        ("screen",
        "com.google.Chrome",
        "Google Chrome",),
(        Some("Envoy Circuit Breaking Configuration"),
        Some("https://www.envoyproxy.io/docs/envoy/latest/intro/arch_overview/upstream/circuit_breaking"),
        Some("domain:envoyproxy.io"),),
        "max_connections = 1024, max_pending_requests = 256, retry_budget = 20%.",
        anchor_ts - 360,
        120,
    )?;

    let fx = wf_fx();
    // Primary tail session (English title gateway-service + long body to verify fuzzy match & tail truncation)
    let long_prefix = fx["s3_debug_line"].as_str().unwrap().repeat(450);
    let ide_content = format!("{}\n{}", long_prefix, fx["s3_todo_line"].as_str().unwrap());
    insert_session(
        &mut db,
        ("screen", "com.todesktop.230313mzl4w4u92", "Cursor"),
        (
            Some("circuit_breaker.rs — gateway-service"),
            None,
            Some("git:gateway-service"),
        ),
        &ide_content,
        anchor_ts,
        240,
    )?;

    // Companion context 2 (+4 min): WeChat confirmation of canary circuit-breaker threshold
    insert_session(
        &mut db,
        ("screen", "com.tencent.xinWeChat", "WeChat"),
        (
            Some(fx["s3_oncall_title"].as_str().unwrap()),
            None,
            Some(fx["s3_oncall_anchor"].as_str().unwrap()),
        ),
        fx["s3_oncall_content"].as_str().unwrap(),
        anchor_ts + 260,
        60,
    )?;

    // Companion context 3 (+7 min): Terminal load-test run
    insert_session(
        &mut db,
        ("screen", "com.googlecode.iterm2", "iTerm2"),
        (
            Some("wrk-bench — gateway-service"),
            None,
            Some("app:iTerm2"),
        ),
        "wrk -t8 -c200 -d30s http://127.0.0.1:8080/health => 14,200 req/s, p99=11.4ms",
        anchor_ts + 420,
        60,
    )?;

    // Unrelated interruption noise (2 days ago)
    insert_session(
        &mut db,
        ("screen", "com.apple.Notes", "Notes"),
        (
            Some(fx["s3_notes_title"].as_str().unwrap()),
            None,
            Some("app:Notes"),
        ),
        fx["s3_notes_content"].as_str().unwrap(),
        now_ts - 2 * 86_400,
        60,
    )?;

    // Invoke resume_context with a fuzzy CJK topic (DB layer + MCP layer)
    let topic = fx["s3_resume_topic"].as_str().unwrap();
    let bundle = db.resume_context(topic, 14, 10, now_ts)?;
    assert!(
        bundle.found,
        "Fuzzy CJK topic must locate 5-day-old gateway-service tail session"
    );
    assert!(
        bundle
            .primary_sessions
            .iter()
            .any(|s| s.app_name == "Cursor"),
        "Primary session must include Cursor gateway-service"
    );
    // Verify long primary session preserves tail TODO while staying within context budget
    let cursor_primary = bundle
        .primary_sessions
        .iter()
        .find(|s| s.app_name == "Cursor")
        .unwrap();
    assert!(
        cursor_primary
            .content
            .contains(fx["s3_todo_needle"].as_str().unwrap()),
        "Tail-preservation truncation must keep the latest TODO at the end of long session"
    );
    assert!(
        cursor_primary.content.chars().count() <= 2500,
        "Long primary session must be bounded for token discipline"
    );

    // Verify lateral companion context covers Chrome + WeChat + iTerm2 and excludes unrelated Notes
    assert!(bundle.involved_apps.iter().any(|a| a == "Google Chrome"));
    assert!(bundle.involved_apps.iter().any(|a| a == "WeChat"));
    assert!(bundle.involved_apps.iter().any(|a| a == "iTerm2"));
    assert!(!bundle.involved_apps.iter().any(|a| a == "Notes"));
    assert!(bundle.key_urls.iter().any(|u| u.contains("envoyproxy.io")));

    // End-to-end verification of MCP resume_context Markdown output
    let mcp_resume = handle_jsonrpc_message(
        &db,
        &json!({
            "jsonrpc": "2.0",
            "id": 301,
            "method": "tools/call",
            "params": {
                "name": "resume_context",
                "arguments": {
                    "topic": topic,
                    "lookback_days": 14,
                    "window_minutes": 10
                }
            }
        }),
    )
    .expect("MCP resume_context response");
    let resume_md = mcp_resume["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("");
    assert!(resume_md.contains("Context Resume"));
    assert!(resume_md.contains("envoyproxy.io"));
    assert!(resume_md.contains(fx["s3_oncall_needle"].as_str().unwrap()));

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

// ============================================================================
// Scenario 4: Cross-quarter requirement traceability & change evidence chain
// ============================================================================
#[test]
fn test_workflow_requirement_traceability_across_months() -> Result<()> {
    let dir = temp_workflow_dir("req_traceability");
    let chunks_dir = dir.join("chunks");
    fs::create_dir_all(&chunks_dir)?;
    let mut db = CapyDb::open(&dir.join("capy.db"))?;
    let now_ts = Local::now().timestamp();

    let fx = wf_fx();
    // Node 1 (90 days ago): initial WeChat requirement with an expired snapshot (verify text survives media purge)
    let old_img = chunks_dir.join("req_origin_90d.heic");
    fs::write(&old_img, b"fake-heic-90-days-old")?;
    let n1_ts = now_ts - 90 * 86_400;
    let n1_id = db.insert_session_with_frames(
        &NewSession {
            source_type: "screen".to_string(),
            app_bundle_id: "com.tencent.xinWeChat".to_string(),
            app_name: "WeChat".to_string(),
            window_title: Some(fx["s4_req_title"].as_str().unwrap().to_string()),
            url: None,
            context_anchor: Some(fx["s4_req_anchor"].as_str().unwrap().to_string()),
            content: fx["s4_req_origin_content"].as_str().unwrap().to_string(),
            token_estimate: 28,
            started_at: n1_ts,
            ended_at: n1_ts + 60,
        },
        &[NewFrame {
            video_chunk_path: old_img.to_string_lossy().into_owned(),
            frame_offset_ms: 0,
            ocr_boxes_zstd: None,
            captured_at: n1_ts,
        }],
    )?;

    // Node 2 (45 days ago): review meeting transcript recording scope change
    let n2_ts = now_ts - 45 * 86_400;
    let n2_id = insert_session(
        &mut db,
        ("audio", "com.capy.rec", "Capy Rec"),
        (
            Some(fx["s4_review_title"].as_str().unwrap()),
            None,
            Some(fx["s4_review_anchor"].as_str().unwrap()),
        ),
        fx["s4_review_content"].as_str().unwrap(),
        n2_ts,
        900,
    )?;

    // Node 3 (10 days ago): Cursor code implementation (English file names & code)
    let n3_ts = now_ts - 10 * 86_400;
    let n3_id = insert_session(
        &mut db,
        ("screen",
        "com.todesktop.230313mzl4w4u92",
        "Cursor",),
(        Some("export_pdf_watermark.rs — billing-web"),
        None,
        Some("git:billing-web"),),
        "pub fn render_pdf_with_watermark(report: &Report, watermark_text: &str) -> Result<Vec<u8>>",
        n3_ts,
        300,
    )?;

    // Node 4 (2 days ago): last-minute WeChat watermark copy change
    let n4_ts = now_ts - 2 * 86_400;
    let n4_id = insert_session(
        &mut db,
        ("screen", "com.tencent.xinWeChat", "WeChat"),
        (
            Some(fx["s4_req_title"].as_str().unwrap()),
            None,
            Some(fx["s4_req_anchor"].as_str().unwrap()),
        ),
        fx["s4_tweak_content"].as_str().unwrap(),
        n4_ts,
        45,
    )?;

    // Run 7-day media purge to simulate physical deletion of the 90-day-old snapshot
    let purge = db.purge_expired_media(7, now_ts)?;
    assert_eq!(purge.deleted_frame_files, 1);
    assert!(
        !old_img.exists(),
        "90-day-old screenshot must be wiped after 7d retention"
    );

    // Fuzzy search across 3 months to reconstruct the full 4-node requirement chain
    let mut hits =
        db.search_sessions(fx["s4_trace_query"].as_str().unwrap(), None, None, 20, 160)?;
    let hit_ids: Vec<i64> = hits.iter().map(|h| h.session_id).collect();
    assert!(
        hit_ids.contains(&n1_id)
            && hit_ids.contains(&n2_id)
            && hit_ids.contains(&n3_id)
            && hit_ids.contains(&n4_id),
        "Requirement traceability must recall all 4 cross-app milestones across 90 days (got {:?})",
        hit_ids
    );

    // Sort chronologically to verify evolution: initial spec -> review change -> implementation -> pre-release tweak
    hits.sort_by_key(|h| h.started_at);
    let ordered_ids: Vec<i64> = hits.iter().map(|h| h.session_id).collect();
    assert_eq!(ordered_ids, vec![n1_id, n2_id, n3_id, n4_id]);

    // Verify stage-2 detail read: 90-day-old text remains intact while expired frames are purged
    let origin_detail = db
        .read_session_detail(n1_id)?
        .expect("origin session detail");
    assert!(origin_detail
        .session
        .content
        .contains(fx["s4_req_origin_needle"].as_str().unwrap()));
    assert!(origin_detail.frames.is_empty());

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

// ============================================================================
// Scenario 5: Dynamic drop-in locale/domain rule extension via `<config_dir>/locales/*.toml`
// ============================================================================
#[test]
fn test_dynamic_locale_overlay_extension() -> Result<()> {
    let dir = temp_workflow_dir("dynamic_locale_overlay");
    let cfg_path = dir.join("config.toml");
    let locales_dir = dir.join("locales");
    fs::create_dir_all(&locales_dir)?;

    // Drop in a custom team/locale overlay without recompiling
    fs::write(
        locales_dir.join("team-custom.toml"),
        r#"
deny_apps = ["SecretVaultApp"]
deny_window_titles = ["*TopSecretBoard*"]
meeting_apps = ["CustomMeet"]
synonym_groups = [
  ["phoenix", "billing-v2", "ledger-migration"],
]
"#,
    )?;

    let cfg = capy::config::CapyConfig::load_or_create(&cfg_path)?;
    assert!(cfg.deny_apps.iter().any(|a| a == "SecretVaultApp"));
    assert!(cfg
        .deny_window_titles
        .iter()
        .any(|t| t == "*TopSecretBoard*"));
    assert!(cfg.anchors.meeting_apps.iter().any(|m| m == "CustomMeet"));

    let mut db = CapyDb::open(&dir.join("capy.db"))?;
    db.set_synonym_groups(cfg.search.synonym_groups.clone());
    let now_ts = Local::now().timestamp();
    let sid = insert_session(
        &mut db,
        ("screen", "com.todesktop.cursor", "Cursor"),
        (
            Some("ledger_migration.rs — core"),
            None,
            Some("project:core"),
        ),
        "Completed ledger-migration schema validation and dry-run.",
        now_ts - 120,
        60,
    )?;

    let hits = db.search_sessions("phoenix", None, None, 10, 140)?;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].session_id, sid);

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}
