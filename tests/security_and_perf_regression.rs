use capy::bridge::{ContextSnapshot, OcrBox};
use capy::config::{parse_duration_secs, CapyConfig, CapyPaths, WorkScheduleConfig};
use capy::db::{compress_ocr_boxes, decompress_ocr_boxes, CapyDb, NewFrame, NewSession};
use capy::mcp::handle_jsonrpc_message;
use capy::pipeline::{boxes_to_ordered_lines, estimate_tokens, SpatialUiFilter};
use capy::privacy::{evaluate_privacy, wildcard_match_ci, PrivacyDecision};
use chrono::Local;
use serde_json::json;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Instant;

const KEY_A: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn mk_temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "capy_reg_{}_{}_{}",
        tag,
        std::process::id(),
        Local::now().timestamp_nanos_opt().unwrap_or(0)
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn sec_regression_privacy_bypasses_and_fail_closed_schedule() {
    let cfg = CapyConfig::default();
    let now = Local::now();

    let mk_ctx =
        |bundle: &str, app: &str, title: Option<&str>, url: Option<&str>| ContextSnapshot {
            is_locked: false,
            idle_seconds: 1.0,
            app_bundle_id: bundle.to_string(),
            app_name: app.to_string(),
            window_title: title.map(|s| s.to_string()),
            url: url.map(|s| s.to_string()),
            document_path: None,
            is_incognito: false,
            is_fullscreen: false,
            window_bounds: None,
        };

    // Fullwidth app name bypass must be blocked
    assert_eq!(
        evaluate_privacy(
            &cfg,
            &mk_ctx("com.unknown.app", "１Password", None, None),
            now
        ),
        PrivacyDecision::Skip("denied_app")
    );

    // Zero-width character obfuscation in window title must be blocked
    assert_eq!(
        evaluate_privacy(
            &cfg,
            &mk_ctx(
                "com.google.Chrome",
                "Chrome",
                Some("1Pass\u{200B}word Vault"),
                None
            ),
            now
        ),
        PrivacyDecision::Skip("denied_window_title")
    );

    // Percent-encoded and double-encoded sensitive URLs must be blocked
    assert_eq!(
        evaluate_privacy(
            &cfg,
            &mk_ctx(
                "com.google.Chrome",
                "Chrome",
                Some("Pay"),
                Some("https://%61lipay.com/checkout")
            ),
            now
        ),
        PrivacyDecision::Skip("sensitive_url")
    );
    assert_eq!(
        evaluate_privacy(
            &cfg,
            &mk_ctx(
                "com.google.Chrome",
                "Chrome",
                Some("Pay"),
                Some("https://%2561lipay.com/checkout")
            ),
            now
        ),
        PrivacyDecision::Skip("sensitive_url")
    );

    // Zero-width character inside URL must be blocked
    assert_eq!(
        evaluate_privacy(
            &cfg,
            &mk_ctx(
                "com.google.Chrome",
                "Chrome",
                Some("Login"),
                Some("https://user@a\u{200B}lipay.com/")
            ),
            now
        ),
        PrivacyDecision::Skip("sensitive_url")
    );

    // Microsoft Edge InPrivate title without brackets must be blocked
    assert_eq!(
        evaluate_privacy(
            &cfg,
            &mk_ctx(
                "com.microsoft.edgemac",
                "Microsoft Edge",
                Some("Bank - InPrivate"),
                None
            ),
            now
        ),
        PrivacyDecision::Skip("denied_window_title")
    );

    // Work schedule malformed time must Fail-Closed (Pause)
    let bad_sched_cfg = CapyConfig {
        work_schedule: WorkScheduleConfig {
            enabled: true,
            weekdays_only: false,
            start_time: "25:99".to_string(),
            end_time: "18:00".to_string(),
        },
        ..Default::default()
    };
    assert_eq!(
        evaluate_privacy(
            &bad_sched_cfg,
            &mk_ctx("com.apple.Notes", "Notes", Some("Personal"), None),
            now
        ),
        PrivacyDecision::Pause("outside_work_hours")
    );

    // Wildcard ReDoS resistance (< 50ms even on pathological input)
    let pat = format!("{}b", "*a".repeat(200));
    let cand = format!("{}c", "a".repeat(20_000));
    let t0 = Instant::now();
    assert!(!wildcard_match_ci(&pat, &cand));
    assert!(t0.elapsed().as_millis() < 50);
}

#[test]
fn sec_regression_overflow_zstd_bomb_nan_and_permissions() {
    // 1. Duration integer multiplication overflow must error cleanly
    assert!(parse_duration_secs("999999999999999w").is_err());
    assert!(parse_duration_secs("9223372036854775807d").is_err());
    assert_eq!(parse_duration_secs("7d").unwrap(), 7 * 86_400);

    // 2. Zstd decompression bomb (> 8 MiB) must be rejected
    let bomb_raw = format!(
        "[{{\"text\":\"{}\",\"x\":0.0,\"y\":0.0,\"w\":0.1,\"h\":0.1,\"confidence\":1.0}}]",
        " ".repeat(16 * 1024 * 1024)
    );
    let bomb_zstd = zstd::encode_all(bomb_raw.as_bytes(), 3).unwrap();
    assert!(decompress_ocr_boxes(&bomb_zstd).is_err());

    // Normal OCR boxes still round-trip cleanly
    let normal = vec![OcrBox {
        text: "hello".into(),
        x: 0.1,
        y: 0.2,
        w: 0.3,
        h: 0.05,
        confidence: 0.99,
    }];
    let comp = compress_ocr_boxes(&normal).unwrap();
    assert_eq!(decompress_ocr_boxes(&comp).unwrap(), normal);

    // 3. NaN / Infinity coordinates must sort without panic
    let nan_boxes = vec![
        OcrBox {
            text: "A".into(),
            x: f32::NAN,
            y: 0.1,
            w: 0.1,
            h: 0.1,
            confidence: 1.0,
        },
        OcrBox {
            text: "B".into(),
            x: 0.5,
            y: 0.1,
            w: 0.1,
            h: 0.1,
            confidence: 1.0,
        },
        OcrBox {
            text: "C".into(),
            x: f32::NEG_INFINITY,
            y: f32::NAN,
            w: 0.1,
            h: 0.1,
            confidence: 1.0,
        },
        OcrBox {
            text: "D".into(),
            x: f32::INFINITY,
            y: f32::INFINITY,
            w: 0.1,
            h: 0.1,
            confidence: 1.0,
        },
    ];
    assert_eq!(boxes_to_ordered_lines(&nan_boxes).len(), 4);

    // 4. Owner-only Unix file permissions (0700 dirs, 0600 files)
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir = mk_temp_dir("perms");
        let cfg_path = dir.join("config.toml");
        let paths = CapyPaths::resolve(Some(&cfg_path), Some(&dir)).unwrap();
        paths.ensure_dirs().unwrap();
        let _ = CapyConfig::load_or_create(&cfg_path).unwrap();
        let _ = CapyDb::open(&paths.db_file).unwrap();

        let dir_mode = fs::metadata(&paths.data_dir).unwrap().permissions().mode() & 0o777;
        let db_mode = fs::metadata(&paths.db_file).unwrap().permissions().mode() & 0o777;
        let cfg_mode = fs::metadata(&paths.config_file)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700, "data_dir must be 0700");
        assert_eq!(db_mode, 0o600, "capy.db must be 0600");
        assert_eq!(cfg_mode, 0o600, "config.toml must be 0600");
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn sec_regression_sqli_like_injection_burn_forensics_and_path_confinement() {
    let dir = mk_temp_dir("db_sec");
    let outside_file = mk_temp_dir("outside_target").join("do_not_delete.txt");
    fs::write(&outside_file, "precious user file").unwrap();

    let db_path = dir.join("capy.db");
    let mut db = CapyDb::open(&db_path).unwrap();
    let now = Local::now().timestamp();

    let secret = "BURN_FORENSIC_SECRET_TOKEN_9876543210_ABCDEF";
    db.insert_session_with_frames(
        &NewSession {
            source_type: "screen".to_string(),
            app_bundle_id: "com.apple.Safari".to_string(),
            app_name: "Safari".to_string(),
            window_title: Some("Finance".to_string()),
            url: None,
            context_anchor: None,
            content: format!("TOP_SECRET_MARKER {}", secret),
            token_estimate: 20,
            started_at: now - 30,
            ended_at: now - 10,
        },
        &[NewFrame {
            // Attempt path traversal deletion outside data_dir
            video_chunk_path: outside_file.to_string_lossy().into_owned(),
            frame_offset_ms: 0,
            ocr_boxes_zstd: None,
            captured_at: now - 20,
        }],
    )
    .unwrap();

    // NUL byte & FTS5 syntax injection must not error
    for payload in [
        "TOP\0SECRET",
        "' OR 1=1 --",
        "\"; DROP TABLE sessions; --",
        "\"\"\"\"\"\"",
        "NEAR/0 (a b)",
    ] {
        assert!(db.search_sessions(payload, None, None, 10, 150).is_ok());
        assert!(db.resume_context(payload, 7, 10, now).is_ok());
    }

    // app_filter LIKE wildcard injection must NOT bypass filtering
    assert_eq!(
        db.search_sessions("TOP_SECRET_MARKER", None, Some("%"), 10, 150)
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        db.search_sessions("TOP_SECRET_MARKER", None, Some("______"), 10, 150)
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        db.search_sessions("TOP_SECRET_MARKER", None, Some("Safari"), 10, 150)
            .unwrap()
            .len(),
        1
    );

    // Burn must forensically wipe plaintext from capy.db AND must NOT delete outside_file
    let report = db.burn_since(now - 60).unwrap();
    assert_eq!(report.deleted_sessions, 1);
    assert_eq!(
        report.deleted_frame_files, 0,
        "must refuse to delete files outside data_dir"
    );
    assert!(outside_file.exists(), "outside file must remain untouched");
    drop(db);

    let raw_db = fs::read(&db_path).unwrap_or_default();
    let raw_wal = fs::read(dir.join("capy.db-wal")).unwrap_or_default();
    assert!(
        !raw_db.windows(secret.len()).any(|w| w == secret.as_bytes()),
        "burned plaintext must not linger in capy.db"
    );
    assert!(
        !raw_wal
            .windows(secret.len())
            .any(|w| w == secret.as_bytes()),
        "burned plaintext must not linger in capy.db-wal"
    );

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(outside_file.parent().unwrap());
}

#[test]
fn sec_regression_mcp_budget_and_protocol_resilience() {
    let dir = mk_temp_dir("mcp_reg");
    let cfg_path = dir.join("config.toml");
    let db_path = dir.join("capy.db");
    let mut db = CapyDb::open(&db_path).unwrap();
    let now = Local::now().timestamp();

    let fx: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/security_perf_cjk.json")).unwrap();
    // Seed huge window_title & URL to verify strict 2k token budget enforcement
    db.insert_session_with_frames(
        &NewSession {
            source_type: "screen".to_string(),
            app_bundle_id: "com.google.Chrome".to_string(),
            app_name: "Chrome".to_string(),
            window_title: Some(fx["budget_title_unit"].as_str().unwrap().repeat(600)),
            url: Some(format!("https://example.com/{}", "a".repeat(4000))),
            context_anchor: Some("domain:example.com".to_string()),
            content: fx["budget_content"].as_str().unwrap().to_string(),
            token_estimate: 50,
            started_at: now - 30,
            ended_at: now - 10,
        },
        &[],
    )
    .unwrap();

    let req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "search_memory",
            "arguments": {
                "query": "BUDGET_TEST_KEYWORD",
                "time_range": "all",
                "limit": 10
            }
        }
    });
    let resp = handle_jsonrpc_message(&db, &req).unwrap();
    let out_text = resp["result"]["content"][0]["text"].as_str().unwrap();
    let tokens = estimate_tokens(out_text);
    assert!(
        tokens <= 1950,
        "search_memory output exceeded 1950 token budget: got {}",
        tokens
    );
    drop(db);

    // Subprocess MCP framing attack resilience
    let capy_bin = PathBuf::from(env!("CARGO_BIN_EXE_capy"));
    {
        let mut child = Command::new(&capy_bin)
            .args([
                "--config",
                cfg_path.to_str().unwrap(),
                "--data-dir",
                dir.to_str().unwrap(),
                "mcp",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        {
            let stdin = child.stdin.as_mut().unwrap();
            // 1. Malformed JSON-Line
            stdin.write_all(b"{malformed_json\n").unwrap();
            // 2. 1 PB Content-Length OOM attack
            stdin
                .write_all(b"Content-Length: 1000000000000000\r\n\r\n")
                .unwrap();
            // 3. Valid ping after attacks -> server must STILL be alive and respond!
            stdin
                .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":42,\"method\":\"ping\"}\n")
                .unwrap();
        }
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "MCP server must survive malformed JSON & huge Content-Length without crashing; stderr={}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout_str = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout_str.contains("-32700"),
            "Expected -32700 parse error response"
        );
        assert!(
            stdout_str.contains("\"id\":42"),
            "MCP server must still answer valid ping after parse errors"
        );
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn perf_regression_l2_lru_no_thrashing_and_10k_cjk_search_speed() {
    // 1. Verify SpatialUiFilter does NOT thrash with 34 rotating apps
    let mut filter = SpatialUiFilter::new();
    let static_box = vec![OcrBox {
        text: "Persistent Sidebar Item".to_string(),
        x: 0.05,
        y: 0.05,
        w: 0.1,
        h: 0.02,
        confidence: 0.99,
    }];
    let mut kept_in_round_4 = 0usize;
    for round in 0..5 {
        for app_i in 0..34 {
            let kept = filter.filter_boxes(&format!("com.thrash.app{}", app_i), &static_box);
            if round == 4 {
                kept_in_round_4 += kept.len();
            }
        }
    }
    assert_eq!(
        kept_in_round_4, 0,
        "L2 filter must retain static UI state across 34 rotating apps without thrashing"
    );

    // 2. Verify 10k-session CJK long query & resume_context speed after FTS5 fast-path fix
    let dir = mk_temp_dir("perf10k");
    let db_path = dir.join("capy.db");
    let mut db = CapyDb::open(&db_path).unwrap();
    let base_ts = Local::now().timestamp() - 30 * 86_400;

    let fx: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/security_perf_cjk.json")).unwrap();
    let needle_phrase = fx["needle_phrase"].as_str().unwrap();
    let filler_phrase = fx["filler_phrase"].as_str().unwrap();
    let title_prefix = fx["title_prefix"].as_str().unwrap();
    let body_suffix = fx["body_suffix"].as_str().unwrap();
    let search_query = fx["search_query"].as_str().unwrap();
    let resume_topic = fx["resume_topic"].as_str().unwrap();
    let missing_topic = fx["missing_topic"].as_str().unwrap();
    let short_token_prefix = fx["short_token_prefix"].as_str().unwrap();

    for i in 0..10_000 {
        let needle = if i == 4321 {
            needle_phrase
        } else {
            filler_phrase
        };
        let s = NewSession {
            source_type: "screen".to_string(),
            app_bundle_id: "com.test.cursor".to_string(),
            app_name: "Cursor".to_string(),
            window_title: Some(format!("{}{}", title_prefix, i % 50)),
            url: None,
            context_anchor: Some(format!("git:project-{}", i % 10)),
            content: format!("Session #{i} {needle} {body_suffix}"),
            token_estimate: 40,
            started_at: base_ts + i * 200,
            ended_at: base_ts + i * 200 + 120,
        };
        db.insert_session_with_frames(&s, &[]).unwrap();
    }
    let now_ts = base_ts + 10_000 * 200 + 100;

    // Long CJK query (previously ~79-105ms P50/P99)
    let mut cjk_lats = Vec::with_capacity(20);
    for _ in 0..20 {
        let t = Instant::now();
        let hits = db
            .search_sessions(search_query, None, None, 10, 150)
            .unwrap();
        assert!(!hits.is_empty());
        cjk_lats.push(t.elapsed().as_micros());
    }
    cjk_lats.sort_unstable();
    let cjk_p50_ms = cjk_lats[10] as f64 / 1000.0;

    // resume_context hit (previously ~17.2ms P50)
    let mut res_hit_lats = Vec::with_capacity(20);
    for _ in 0..20 {
        let t = Instant::now();
        let b = db.resume_context(resume_topic, 30, 10, now_ts).unwrap();
        assert!(b.found);
        res_hit_lats.push(t.elapsed().as_micros());
    }
    res_hit_lats.sort_unstable();
    let res_hit_p50_ms = res_hit_lats[10] as f64 / 1000.0;

    // resume_context miss (previously ~94.9ms P50)
    let mut res_miss_lats = Vec::with_capacity(20);
    for _ in 0..20 {
        let t = Instant::now();
        let b = db.resume_context(missing_topic, 30, 10, now_ts).unwrap();
        assert!(!b.found);
        res_miss_lats.push(t.elapsed().as_micros());
    }
    res_miss_lats.sort_unstable();
    let res_miss_p50_ms = res_miss_lats[10] as f64 / 1000.0;

    // 180-term Query Amplification DoS (previously ~115.5ms)
    let evil_query = (0..100)
        .map(|i| format!("{}{:01}", short_token_prefix, i % 10))
        .chain((0..80).map(|i| format!("t{}", i)))
        .collect::<Vec<_>>()
        .join(" ");
    let t_dos = Instant::now();
    let _ = db
        .search_sessions(&evil_query, None, None, 10, 150)
        .unwrap();
    let dos_ms = t_dos.elapsed().as_secs_f64() * 1000.0;

    println!(
        "[AFTER_FIX_10K] cjk_long_p50={:.2}ms resume_hit_p50={:.2}ms resume_miss_p50={:.2}ms dos_180term={:.2}ms",
        cjk_p50_ms, res_hit_p50_ms, res_miss_p50_ms, dos_ms
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn sec_regression_sqlcipher_encryption_migration_and_manual_init() {
    use capy::db::is_plaintext_sqlite_file;

    const KEY_B: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

    let dir = mk_temp_dir("sqlcipher_sec");
    let db_path = dir.join("capy.db");
    let now = Local::now().timestamp();

    // 1. SQLCipher AES-256 encryption prevents external processes from reading capy.db or WAL
    {
        let mut db = CapyDb::open_with_key(&db_path, KEY_A).unwrap();
        db.insert_session_with_frames(
            &NewSession {
                source_type: "screen".to_string(),
                app_bundle_id: "com.apple.Terminal".to_string(),
                app_name: "Terminal".to_string(),
                window_title: Some("Confidential".to_string()),
                url: None,
                context_anchor: None,
                content: "ULTRA_SECRET_SCREEN_DATA_42_NEVER_PLAINTEXT".to_string(),
                token_estimate: 12,
                started_at: now - 30,
                ended_at: now - 10,
            },
            &[],
        )
        .unwrap();
    }

    assert!(
        !is_plaintext_sqlite_file(&db_path),
        "Encrypted capy.db must NOT have plaintext SQLite header"
    );

    let raw_db = fs::read(&db_path).unwrap();
    let raw_wal = fs::read(dir.join("capy.db-wal")).unwrap_or_default();
    let needle = b"ULTRA_SECRET_SCREEN_DATA_42_NEVER_PLAINTEXT";
    assert!(
        !raw_db.windows(needle.len()).any(|w| w == needle),
        "Plaintext content must NOT appear in encrypted capy.db"
    );
    assert!(
        !raw_wal.windows(needle.len()).any(|w| w == needle),
        "Plaintext content must NOT appear in encrypted capy.db-wal"
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for name in ["capy.db", "capy.db-wal", "capy.db-shm"] {
            let p = dir.join(name);
            if p.exists() {
                let mode = fs::metadata(&p).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600, "{} must be 0600", name);
            }
        }
    }

    // External process with wrong key MUST fail
    assert!(
        CapyDb::open_with_key(&db_path, KEY_B).is_err(),
        "Opening encrypted capy.db with wrong key must fail"
    );

    // External process using plain sqlite3 CLI (no key) MUST fail
    if let Ok(out) = Command::new("sqlite3")
        .arg(&db_path)
        .arg("SELECT count(*) FROM sessions;")
        .output()
    {
        assert!(
            !out.status.success(),
            "External sqlite3 CLI must NOT be able to read encrypted capy.db"
        );
    }

    // Authorized open with KEY_A succeeds and FTS5 search works
    {
        let db = CapyDb::open_with_key(&db_path, KEY_A).unwrap();
        let hits = db
            .search_sessions("ULTRA_SECRET_SCREEN_DATA_42", None, None, 10, 120)
            .unwrap();
        assert_eq!(hits.len(), 1);
    }

    // 2. Automatic atomic migration from legacy plaintext SQLite DB -> SQLCipher
    let legacy_path = dir.join("legacy.db");
    {
        let plain = rusqlite::Connection::open(&legacy_path).unwrap();
        plain
            .execute_batch(
                "CREATE TABLE sessions (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    source_type TEXT NOT NULL DEFAULT 'screen',
                    app_bundle_id TEXT NOT NULL,
                    app_name TEXT NOT NULL,
                    window_title TEXT,
                    url TEXT,
                    context_anchor TEXT,
                    content TEXT NOT NULL,
                    token_estimate INTEGER NOT NULL,
                    started_at INTEGER NOT NULL,
                    ended_at INTEGER NOT NULL
                );
                INSERT INTO sessions (source_type, app_bundle_id, app_name, window_title, content, token_estimate, started_at, ended_at)
                VALUES ('screen', 'com.apple.Safari', 'Safari', 'Legacy', 'LEGACY_PLAINTEXT_SESSION_99', 8, 1700000000, 1700000060);",
            )
            .unwrap();
    }
    assert!(
        is_plaintext_sqlite_file(&legacy_path),
        "Legacy DB must start as plaintext SQLite"
    );

    {
        let migrated = CapyDb::open_with_key(&legacy_path, KEY_A).unwrap();
        let hits = migrated
            .search_sessions("LEGACY_PLAINTEXT_SESSION_99", None, None, 10, 120)
            .unwrap();
        assert_eq!(
            hits.len(),
            1,
            "Migrated legacy session must be searchable via FTS5"
        );
    }
    assert!(
        !is_plaintext_sqlite_file(&legacy_path),
        "Legacy DB must be encrypted after automatic migration"
    );
    let migrated_raw = fs::read(&legacy_path).unwrap();
    let legacy_needle = b"LEGACY_PLAINTEXT_SESSION_99";
    assert!(
        !migrated_raw
            .windows(legacy_needle.len())
            .any(|w| w == legacy_needle),
        "Migrated DB must not contain plaintext bytes on disk"
    );

    // 3. Configure MCP ONLY for Cursor (pointing to capyd), then revoke via CLI
    let capy_bin = env!("CARGO_BIN_EXE_capy");
    let capyd_bin = std::path::Path::new(env!("CARGO_BIN_EXE_capyd"));
    let fake_home = dir.join("fake_home");
    let init_data = dir.join("init_data");
    let init_cfg = dir.join("init_config.toml");
    fs::create_dir_all(fake_home.join(".claude")).unwrap();
    fs::create_dir_all(fake_home.join(".cursor")).unwrap();
    fs::create_dir_all(fake_home.join(".codex")).unwrap();

    // Non-interactive `capy agents --json` must NOT modify any AI client config
    let out_noop = Command::new(capy_bin)
        .env("HOME", &fake_home)
        .env("CAPY_DB_KEY", KEY_A)
        .args([
            "--config",
            init_cfg.to_str().unwrap(),
            "--data-dir",
            init_data.to_str().unwrap(),
            "agents",
            "--json",
        ])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        out_noop.status.success(),
        "capy agents failed: {}",
        String::from_utf8_lossy(&out_noop.stderr)
    );
    assert!(!fake_home.join(".claude.json").exists());
    assert!(!fake_home.join(".cursor").join("mcp.json").exists());
    assert!(!fake_home.join(".codex").join("config.toml").exists());

    capy::init::configure_mcp_clients(
        &fake_home,
        capyd_bin,
        Some(&init_cfg),
        Some(&init_data),
        &["cursor".to_string()],
        &[],
        false,
    )
    .unwrap();
    let cursor_before = fs::read_to_string(fake_home.join(".cursor").join("mcp.json")).unwrap();
    assert!(cursor_before.contains("capyd"));
    assert!(!fake_home.join(".claude.json").exists());
    assert!(!fake_home.join(".codex").join("config.toml").exists());

    // Revoking cursor removes capy from Cursor's mcp.json
    capy::init::configure_mcp_clients(
        &fake_home,
        capyd_bin,
        Some(&init_cfg),
        Some(&init_data),
        &[],
        &["cursor".to_string()],
        false,
    )
    .unwrap();
    let cursor_after = fs::read_to_string(fake_home.join(".cursor").join("mcp.json")).unwrap();
    assert!(!cursor_after.contains("\"capy\""));

    // 4. `capy shuttle-export` reads encrypted DB cleanly
    let today_str = Local::now().format("%Y-%m-%d").to_string();
    let out_dates = Command::new(capy_bin)
        .env("CAPY_DB_KEY", KEY_A)
        .args([
            "--data-dir",
            dir.to_str().unwrap(),
            "shuttle-export",
            "dates",
        ])
        .output()
        .unwrap();
    assert!(out_dates.status.success());
    let dates: Vec<String> = serde_json::from_slice(&out_dates.stdout).unwrap();
    assert!(dates.contains(&today_str));

    let out_sessions = Command::new(capy_bin)
        .env("CAPY_DB_KEY", KEY_A)
        .args([
            "--data-dir",
            dir.to_str().unwrap(),
            "shuttle-export",
            "sessions",
            "--date",
            &today_str,
        ])
        .output()
        .unwrap();
    assert!(out_sessions.status.success());
    let sessions: serde_json::Value = serde_json::from_slice(&out_sessions.stdout).unwrap();
    assert_eq!(sessions.as_array().unwrap().len(), 1);
    assert!(sessions[0]["content"]
        .as_str()
        .unwrap()
        .contains("ULTRA_SECRET_SCREEN_DATA_42"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn mcp_rejects_oversized_query_and_huge_time_range_and_batch_array() {
    let dir = mk_temp_dir("mcp_limits");
    let db_path = dir.join("capy.db");
    let db = CapyDb::open_with_key(&db_path, KEY_A).unwrap();

    // 1. Oversized query (> 512 chars) rejected immediately
    let huge_q = "a".repeat(1024 * 64);
    let resp = handle_jsonrpc_message(
        &db,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "search_memory", "arguments": { "query": huge_q } }
        }),
    )
    .unwrap();
    assert_eq!(resp["result"]["isError"], true);

    // 2. Huge time_range (i64::MAX seconds) rejected without underflow/wrap
    let resp_dur = handle_jsonrpc_message(
        &db,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "search_memory", "arguments": { "query": "test", "time_range": "9223372036854775807s" } }
        }),
    )
    .unwrap();
    assert_eq!(resp_dur["result"]["isError"], true);

    // 3. Batch array returns JSON-RPC -32600 Invalid Request instead of silent drop
    let resp_batch = handle_jsonrpc_message(
        &db,
        &serde_json::json!([{"jsonrpc": "2.0", "id": 3, "method": "ping"}]),
    )
    .unwrap();
    assert_eq!(resp_batch["error"]["code"], -32600);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn mcp_read_session_detail_paginates_large_sessions() {
    let dir = mk_temp_dir("mcp_detail_cap");
    let db_path = dir.join("capy.db");
    let mut db = CapyDb::open_with_key(&db_path, KEY_A).unwrap();
    let now = Local::now().timestamp();
    let huge = format!("HEAD_{}_TAIL", "X".repeat(200_000));
    let sid = db
        .insert_session_with_frames(
            &NewSession {
                source_type: "screen".into(),
                app_bundle_id: "com.apple.Terminal".into(),
                app_name: "Terminal".into(),
                window_title: Some("Huge".into()),
                url: None,
                context_anchor: None,
                content: huge,
                token_estimate: 50_000,
                started_at: now - 10,
                ended_at: now,
            },
            &[],
        )
        .unwrap();

    // Default view caps at 16_000 chars and includes continuation hint
    let resp_def = handle_jsonrpc_message(
        &db,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "read_session_detail", "arguments": { "session_id": sid } }
        }),
    )
    .unwrap();
    assert_eq!(resp_def["result"]["isError"], false);
    let txt = resp_def["result"]["content"][0]["text"].as_str().unwrap();
    assert!(txt.contains("HEAD_"));
    assert!(txt.contains("Pass offset=16000 to continue."));

    // view=raw caps and reports structured pagination metadata
    let resp_raw = handle_jsonrpc_message(
        &db,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "read_session_detail", "arguments": { "session_id": sid, "view": "raw", "offset": 195_000, "max_chars": 10_000 } }
        }),
    )
    .unwrap();
    assert_eq!(resp_raw["result"]["isError"], false);
    let sc = &resp_raw["result"]["structuredContent"];
    assert_eq!(sc["truncated"], true);
    assert!(sc["text"].as_str().unwrap().ends_with("_TAIL"));
    assert!(sc.get("next_offset").is_none());

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn grant_preserves_0600_backup_perms_and_rejects_symlink_targets() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let dir = mk_temp_dir("grant_perms");
    let fake_home = dir.join("home");
    fs::create_dir_all(&fake_home).unwrap();
    let claude_cfg = fake_home.join(".claude.json");
    fs::write(
        &claude_cfg,
        r#"{"mcpServers":{"other":{"command":"x","env":{"API_KEY":"secret"}}}}"#,
    )
    .unwrap();
    fs::set_permissions(&claude_cfg, fs::Permissions::from_mode(0o600)).unwrap();

    let capyd_bin = std::path::Path::new(env!("CARGO_BIN_EXE_capyd"));
    let cfg_path = dir.join("config.toml");
    let data_path = dir.join("data");
    capy::init::configure_mcp_clients(
        &fake_home,
        capyd_bin,
        Some(&cfg_path),
        Some(&data_path),
        &["claude-code".to_string()],
        &[],
        false,
    )
    .unwrap();

    let bak = fake_home.join(".claude.capy.bak");
    assert_eq!(
        fs::symlink_metadata(&bak).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        fs::symlink_metadata(&claude_cfg)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );

    // Symlink target must be rejected without modifying the target file
    let victim = dir.join("victim.json");
    fs::write(&victim, r#"{"mcpServers":{}}"#).unwrap();
    let cursor_dir = fake_home.join(".cursor");
    fs::create_dir_all(&cursor_dir).unwrap();
    symlink(&victim, cursor_dir.join("mcp.json")).unwrap();

    let link_res = capy::init::configure_mcp_clients(
        &fake_home,
        capyd_bin,
        Some(&cfg_path),
        Some(&data_path),
        &["cursor".to_string()],
        &[],
        false,
    );
    assert!(link_res.is_err());
    assert_eq!(fs::read_to_string(&victim).unwrap(), r#"{"mcpServers":{}}"#);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn config_rejects_privacy_typos_and_fail_closes_invalid_work_schedule() {
    let dir = mk_temp_dir("cfg_validate");

    let typo_cfg = dir.join("typo.toml");
    fs::write(&typo_cfg, "allow_apps_typo = [\"Safari\"]\n").unwrap();
    assert!(CapyConfig::read(&typo_cfg).is_err());

    let bad_sched = dir.join("bad_sched.toml");
    fs::write(
        &bad_sched,
        "[work_schedule]\nenabled = true\nstart_time = \"25:99\"\nend_time = \"18:00\"\n",
    )
    .unwrap();
    let cfg = CapyConfig::read(&bad_sched).unwrap();
    assert_eq!(
        evaluate_privacy(
            &cfg,
            &ContextSnapshot {
                app_bundle_id: "com.apple.Terminal".into(),
                app_name: "Terminal".into(),
                window_title: Some("zsh".into()),
                document_path: None,
                url: None,
                is_incognito: false,
                is_locked: false,
                is_fullscreen: false,
                idle_seconds: 0.0,
                window_bounds: None,
            },
            Local::now(),
        ),
        PrivacyDecision::Pause("outside_work_hours")
    );

    let _ = fs::remove_dir_all(&dir);
}
