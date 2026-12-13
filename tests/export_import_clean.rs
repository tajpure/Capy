use capy::bridge::OcrBox;
use capy::db::{
    compress_ocr_boxes, decompress_ocr_boxes, CapyDb, CleanFilter, ExportFilter, ExportFormat,
    ImportOptions, NewFrame, NewSession,
};
use chrono::Local;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const TEST_DB_KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn mk_temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "capy_eic_{}_{}_{}",
        tag,
        std::process::id(),
        Local::now().timestamp_nanos_opt().unwrap_or(0)
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn create_dummy_image(chunks_dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let day_dir = chunks_dir.join("2026-12-10");
    fs::create_dir_all(&day_dir).unwrap();
    let p = day_dir.join(name);
    fs::write(&p, bytes).unwrap();
    p
}

fn seed_sample_db(root: &Path) -> (CapyDb, PathBuf, i64, i64, i64) {
    let db_path = root.join("capy.db");
    let chunks_dir = root.join("chunks");
    fs::create_dir_all(&chunks_dir).unwrap();

    let img1 = create_dummy_image(&chunks_dir, "frame_1.heic", b"FAKE_HEIC_BYTES_ONE");
    let img2 = create_dummy_image(&chunks_dir, "frame_2.heic", b"FAKE_HEIC_BYTES_TWO_LONGER");
    // Simulate pre-encryption captures during the first writable open.
    let mut db = CapyDb::open_with_key(&db_path, TEST_DB_KEY).unwrap();

    let ocr_blob = compress_ocr_boxes(&[OcrBox {
        text: "报价单 12800".into(),
        x: 0.1,
        y: 0.2,
        w: 0.3,
        h: 0.05,
        confidence: 0.99,
    }])
    .unwrap();

    let base_ts = 1_765_324_800; // 2025-12-10 UTC

    let s1 = db
        .insert_session_with_frames(
            &NewSession {
                source_type: "screen".into(),
                app_bundle_id: "com.tencent.xinWeChat".into(),
                app_name: "WeChat".into(),
                window_title: Some("客户群".into()),
                url: None,
                context_anchor: Some("chat:客户群".into()),
                content: "最终报价单确认 12800 元，下周二签约".into(),
                token_estimate: 16,
                started_at: base_ts,
                ended_at: base_ts + 120,
            },
            &[NewFrame {
                video_chunk_path: img1.to_string_lossy().into_owned(),
                frame_offset_ms: 0,
                ocr_boxes_zstd: Some(ocr_blob),
                captured_at: base_ts + 10,
            }],
        )
        .unwrap();

    let s2 = db
        .insert_session_with_frames(
            &NewSession {
                source_type: "screen".into(),
                app_bundle_id: "com.todesktop.230313mzl4w4u92".into(),
                app_name: "Cursor".into(),
                window_title: Some("capy — db.rs".into()),
                url: None,
                context_anchor: Some("project:capy".into()),
                content: "重构 SQLCipher 导出备份与清理模块".into(),
                token_estimate: 14,
                started_at: base_ts + 86_400,
                ended_at: base_ts + 86_500,
            },
            &[NewFrame {
                video_chunk_path: img2.to_string_lossy().into_owned(),
                frame_offset_ms: 0,
                ocr_boxes_zstd: None,
                captured_at: base_ts + 86_420,
            }],
        )
        .unwrap();

    let s3 = db
        .insert_session_with_frames(
            &NewSession {
                source_type: "meeting".into(),
                app_bundle_id: "us.zoom.xos".into(),
                app_name: "Zoom".into(),
                window_title: Some("架构评审".into()),
                url: Some("https://zoom.us/j/123456".into()),
                context_anchor: Some("meeting:架构评审".into()),
                content: "[我] 确认网关超时 504 已修复".into(),
                token_estimate: 12,
                started_at: base_ts + 2 * 86_400,
                ended_at: base_ts + 2 * 86_400 + 300,
            },
            &[],
        )
        .unwrap();

    (db, chunks_dir, s1, s2, s3)
}

#[test]
fn export_and_import_roundtrip_with_images_and_dedup() {
    let src_dir = mk_temp_dir("src");
    let dst_dir = mk_temp_dir("dst");
    let backup_dir = mk_temp_dir("backup_bundle");

    let (src_db, _, _, _, _) = seed_sample_db(&src_dir);

    // 1. Export JSON bundle with images
    let (exp_report, stdout_opt) = src_db
        .export_backup(
            &ExportFilter::default(),
            ExportFormat::Json,
            Some(&backup_dir),
            true,
        )
        .unwrap();
    assert!(stdout_opt.is_none());
    assert_eq!(exp_report.sessions_exported, 3);
    assert_eq!(exp_report.frames_exported, 2);
    assert_eq!(exp_report.images_copied, 2);
    assert_eq!(exp_report.images_missing, 0);
    assert!(backup_dir.join("backup.json").is_file());

    // 2. Dry-run import into a fresh DB
    let mut dst_db = CapyDb::open_with_key(&dst_dir.join("capy.db"), &"af".repeat(32)).unwrap();
    let dst_chunks = dst_dir.join("chunks");
    let dry_report = dst_db
        .import_backup(
            &backup_dir,
            &dst_chunks,
            &ImportOptions {
                skip_images: false,
                allow_duplicates: false,
                dry_run: true,
            },
        )
        .unwrap();
    assert!(dry_report.dry_run);
    assert_eq!(dry_report.imported_sessions, 3);
    assert_eq!(dry_report.images_restored, 2);
    assert!(dst_db
        .search_sessions("报价单", None, None, 10, 80)
        .unwrap()
        .is_empty());

    // 3. Real import with images
    let imp_report = dst_db
        .import_backup(
            &backup_dir,
            &dst_chunks,
            &ImportOptions {
                skip_images: false,
                allow_duplicates: false,
                dry_run: false,
            },
        )
        .unwrap();
    assert_eq!(imp_report.imported_sessions, 3);
    assert_eq!(imp_report.skipped_duplicates, 0);
    assert_eq!(imp_report.imported_frames, 2);
    assert_eq!(imp_report.images_restored, 2);
    assert_eq!(imp_report.images_missing, 0);

    // Verify FTS5 search works on imported sessions
    let hits = dst_db
        .search_sessions("报价单", None, None, 10, 80)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].app_name, "WeChat");

    // Verify restored image file exists inside dst_chunks and OCR boxes roundtrip cleanly
    let detail = dst_db
        .read_session_detail(hits[0].session_id)
        .unwrap()
        .unwrap();
    assert_eq!(detail.frames.len(), 1);
    let restored_path = PathBuf::from(&detail.frames[0].video_chunk_path);
    assert!(restored_path.starts_with(&dst_chunks));
    assert!(fs::read(&restored_path)
        .unwrap()
        .starts_with(b"CAPYIMG\x01"));
    assert_eq!(
        dst_db.frame_bytes(detail.frames[0].id).unwrap(),
        b"FAKE_HEIC_BYTES_ONE"
    );
    assert!(detail.frames[0].has_ocr_boxes);

    // Verify OCR boxes compressed blob is still valid zstd JSON
    let shuttle = dst_db
        .query_export_sessions(
            &ExportFilter {
                app_filter: Some("WeChat".into()),
                ..Default::default()
            },
            true,
        )
        .unwrap();
    assert_eq!(shuttle.len(), 1);
    assert!(shuttle[0].frames[0].ocr_boxes_zstd_b64.is_some());

    // 4. Re-importing same backup deduplicates all 3 sessions
    let dup_report = dst_db
        .import_backup(
            &backup_dir,
            &dst_chunks,
            &ImportOptions {
                skip_images: false,
                allow_duplicates: false,
                dry_run: false,
            },
        )
        .unwrap();
    assert_eq!(dup_report.imported_sessions, 0);
    assert_eq!(dup_report.skipped_duplicates, 3);
    assert_eq!(dup_report.images_restored, 0);

    // 5. Export JSONL and Markdown formats
    let jsonl_file = src_dir.join("export.jsonl");
    let (jl_rep, _) = src_db
        .export_backup(
            &ExportFilter {
                app_filter: Some("Cursor".into()),
                ..Default::default()
            },
            ExportFormat::Jsonl,
            Some(&jsonl_file),
            false,
        )
        .unwrap();
    assert_eq!(jl_rep.sessions_exported, 1);

    let md_dir = mk_temp_dir("md_bundle");
    let (md_rep, _) = src_db
        .export_backup(
            &ExportFilter::default(),
            ExportFormat::Markdown,
            Some(&md_dir),
            true,
        )
        .unwrap();
    assert_eq!(md_rep.sessions_exported, 3);
    assert_eq!(md_rep.images_copied, 2);
    let md_text = fs::read_to_string(md_dir.join("backup.md")).unwrap();
    assert!(md_text.contains("# Capy Memory Export"));
    assert!(md_text.contains("![snapshot](images/"));

    // 6. Verify JSONL import into another DB
    let dst2_dir = mk_temp_dir("dst_jsonl");
    let mut dst2_db = CapyDb::open_with_key(&dst2_dir.join("capy.db"), TEST_DB_KEY).unwrap();
    let jl_imp = dst2_db
        .import_backup(
            &jsonl_file,
            &dst2_dir.join("chunks"),
            &ImportOptions {
                skip_images: true,
                allow_duplicates: false,
                dry_run: false,
            },
        )
        .unwrap();
    assert_eq!(jl_imp.imported_sessions, 1);
    assert_eq!(jl_imp.images_restored, 0);

    let _ = fs::remove_dir_all(&src_dir);
    let _ = fs::remove_dir_all(&dst_dir);
    let _ = fs::remove_dir_all(&dst2_dir);
    let _ = fs::remove_dir_all(&backup_dir);
    let _ = fs::remove_dir_all(&md_dir);
}

#[test]
fn import_rejects_image_path_traversal() {
    let dir = mk_temp_dir("traversal");
    let secret_file = dir.join("secret.txt");
    fs::write(&secret_file, b"TOP_SECRET").unwrap();

    let backup_dir = dir.join("backup");
    fs::create_dir_all(&backup_dir).unwrap();
    let malicious_json = serde_json::json!({
        "format_version": 1,
        "exported_at": 1765324800,
        "app_version": "0.1.0",
        "includes_images": true,
        "session_count": 1,
        "frame_count": 1,
        "sessions": [{
            "id": 1,
            "source_type": "screen",
            "app_bundle_id": "com.example.app",
            "app_name": "TestApp",
            "window_title": "Test",
            "url": null,
            "context_anchor": null,
            "content": "hello world",
            "token_estimate": 2,
            "started_at": 1765324800,
            "ended_at": 1765324810,
            "frames": [{
                "captured_at": 1765324805,
                "frame_offset_ms": 0,
                "original_image_path": "",
                "image_rel_path": "../secret.txt",
                "ocr_boxes_zstd_b64": null
            }]
        }]
    });
    fs::write(
        backup_dir.join("backup.json"),
        serde_json::to_string_pretty(&malicious_json).unwrap(),
    )
    .unwrap();

    let mut db = CapyDb::open_with_key(&dir.join("capy.db"), TEST_DB_KEY).unwrap();
    let rep = db
        .import_backup(&backup_dir, &dir.join("chunks"), &ImportOptions::default())
        .unwrap();
    assert_eq!(rep.imported_sessions, 1);
    assert_eq!(rep.images_restored, 0);
    assert_eq!(rep.images_missing, 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn clean_by_app_query_id_time_media_only_and_all() {
    let dir = mk_temp_dir("clean");
    let (mut db, chunks_dir, s1, s2, _s3) = seed_sample_db(&dir);

    // Empty filter must fail closed
    assert!(db
        .clean(&CleanFilter::default(), &chunks_dir, false)
        .is_err());

    // 1. Dry-run by app = WeChat
    let preview = db
        .clean(
            &CleanFilter {
                app_filter: Some("WeChat".into()),
                ..Default::default()
            },
            &chunks_dir,
            true,
        )
        .unwrap();
    assert!(preview.dry_run);
    assert_eq!(preview.deleted_sessions, 1);
    assert_eq!(preview.deleted_frame_rows, 1);
    assert_eq!(preview.deleted_frame_files, 1);
    let sealed_size = chunks_dir
        .join("2026-12-10/frame_1.heic")
        .metadata()
        .unwrap()
        .len();
    assert_eq!(preview.freed_media_bytes, sealed_size);

    // 2. Media-only cleanup for WeChat (keeps text session, deletes image)
    let media_rep = db
        .clean(
            &CleanFilter {
                app_filter: Some("WeChat".into()),
                media_only: true,
                ..Default::default()
            },
            &chunks_dir,
            false,
        )
        .unwrap();
    assert_eq!(media_rep.deleted_sessions, 0);
    assert_eq!(media_rep.deleted_frame_rows, 1);
    assert_eq!(media_rep.deleted_frame_files, 1);
    assert!(!chunks_dir.join("2026-12-10/frame_1.heic").exists());
    // Text session s1 still exists and is searchable
    assert!(db.read_session_detail(s1).unwrap().is_some());

    // 3. Delete by session ID (s2)
    let id_rep = db
        .clean(
            &CleanFilter {
                session_ids: vec![s2],
                ..Default::default()
            },
            &chunks_dir,
            false,
        )
        .unwrap();
    assert_eq!(id_rep.deleted_sessions, 1);
    assert_eq!(id_rep.deleted_frame_rows, 1);
    assert_eq!(id_rep.deleted_frame_files, 1);
    assert!(db.read_session_detail(s2).unwrap().is_none());
    assert!(db
        .search_sessions("SQLCipher", None, None, 10, 80)
        .unwrap()
        .is_empty());

    // 4. Delete by query ("504")
    let q_rep = db
        .clean(
            &CleanFilter {
                query: Some("504".into()),
                ..Default::default()
            },
            &chunks_dir,
            false,
        )
        .unwrap();
    assert_eq!(q_rep.deleted_sessions, 1);

    // 5. Full reset (`--all`) removes remaining s1
    let all_rep = db
        .clean(
            &CleanFilter {
                all: true,
                ..Default::default()
            },
            &chunks_dir,
            false,
        )
        .unwrap();
    assert_eq!(all_rep.deleted_sessions, 1);
    let stats = db.get_stats(0, &chunks_dir).unwrap();
    assert_eq!(stats.total_sessions, 0);
    assert_eq!(stats.active_frames, 0);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_export_import_clean_end_to_end() {
    let bin = env!("CARGO_BIN_EXE_capy");
    let src_dir = mk_temp_dir("cli_src");
    let dst_dir = mk_temp_dir("cli_dst");
    // Hermetic config path: first run against a fresh data dir auto-initializes config + DB
    let dst_cfg = dst_dir.join("config.toml");
    let backup_dir = mk_temp_dir("cli_backup");

    let (db, _, _, _, _) = seed_sample_db(&src_dir);
    drop(db);

    // 1. CLI export with images
    let out = Command::new(bin)
        .env("CAPY_DB_KEY", TEST_DB_KEY)
        .args([
            "--data-dir",
            src_dir.to_str().unwrap(),
            "export",
            "--format",
            "json",
            "--with-images",
            "--output",
            backup_dir.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "export failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let exp_json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(exp_json["sessions_exported"], 3);
    assert_eq!(exp_json["images_copied"], 2);

    // 2. CLI import into fresh data dir
    let imp = Command::new(bin)
        .env("CAPY_DB_KEY", TEST_DB_KEY)
        .args([
            "--config",
            dst_cfg.to_str().unwrap(),
            "--data-dir",
            dst_dir.to_str().unwrap(),
            "import",
            backup_dir.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        imp.status.success(),
        "import failed: {}",
        String::from_utf8_lossy(&imp.stderr)
    );
    let imp_json: serde_json::Value = serde_json::from_slice(&imp.stdout).unwrap();
    assert_eq!(imp_json["imported_sessions"], 3);
    assert_eq!(imp_json["images_restored"], 2);

    // 3. CLI clean without --yes in non-TTY must refuse
    let refuse = Command::new(bin)
        .env("CAPY_DB_KEY", TEST_DB_KEY)
        .args([
            "--config",
            dst_cfg.to_str().unwrap(),
            "--data-dir",
            dst_dir.to_str().unwrap(),
            "clean",
            "--all",
        ])
        .output()
        .unwrap();
    assert!(!refuse.status.success());

    // 4. CLI clean with --yes succeeds
    let clean = Command::new(bin)
        .env("CAPY_DB_KEY", TEST_DB_KEY)
        .args([
            "--config",
            dst_cfg.to_str().unwrap(),
            "--data-dir",
            dst_dir.to_str().unwrap(),
            "clean",
            "--all",
            "--yes",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        clean.status.success(),
        "clean failed: {}",
        String::from_utf8_lossy(&clean.stderr)
    );
    let clean_json: serde_json::Value = serde_json::from_slice(&clean.stdout).unwrap();
    assert_eq!(clean_json["deleted_sessions"], 3);
    assert_eq!(clean_json["deleted_frame_files"], 2);

    // Suppress unused import warning on decompress_ocr_boxes
    let _ = decompress_ocr_boxes;

    let _ = fs::remove_dir_all(&src_dir);
    let _ = fs::remove_dir_all(&dst_dir);
    let _ = fs::remove_dir_all(&backup_dir);
}

fn data_cli(root: &Path, args: &[&str], password: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_capy"))
        .env("CAPY_DB_KEY", TEST_DB_KEY)
        .env("CAPY_BACKUP_PASSWORD", password)
        .arg("--config")
        .arg(root.join("config.toml"))
        .arg("--data-dir")
        .arg(root)
        .args(args)
        .arg("--json")
        .output()
        .unwrap()
}

fn run_json(root: &Path, args: &[&str]) -> serde_json::Value {
    let output = data_cli(root, args, "test's 密码");
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn encrypted_archive_verification_and_merge() {
    use std::os::unix::fs::PermissionsExt;

    let root = mk_temp_dir("encrypted");
    let src = root.join("source");
    let dst = root.join("target");
    let file = root.join("full.capybak");
    let path = file.to_str().unwrap();
    drop(seed_sample_db(&src));
    let config = "retention_days = 17\n";
    fs::write(src.join("config.toml"), config).unwrap();
    let create = ["backup", "--output", path];
    let backup = run_json(&src, &create);
    assert_eq!(backup["encrypted"], true);
    assert_eq!(backup["verified"], true);
    assert_eq!(backup["sessions"], 3);
    assert_eq!(backup["frames"], 2);
    assert_eq!(backup["topics"], 3);
    assert_eq!(backup["files"], 2);
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    assert!(!capy::db::is_plaintext_sqlite_file(&file));
    assert!(!data_cli(&src, &create, "replacement").status.success());
    assert_eq!(run_json(&dst, &["backup", "--verify", path]), backup);
    assert!(
        !dst.exists(),
        "verification should not initialize a database"
    );

    fs::create_dir(&dst).unwrap();
    let local = dst.join("config.toml");
    fs::write(&local, "retention_days = 8\n").unwrap();
    let restore = ["restore", path, "--restore-config"];
    assert!(!data_cli(&dst, &restore, "wrong").status.success());
    let corrupt = root.join("broken.capybak");
    let mut bytes = fs::read(&file).unwrap();
    let last = bytes.last_mut().unwrap();
    *last ^= 1;
    fs::write(&corrupt, bytes).unwrap();
    let broken = corrupt.to_str().unwrap();
    for args in [
        vec!["backup", "--verify", broken],
        vec!["restore", broken, "--restore-config"],
    ] {
        assert!(!data_cli(&dst, &args, "test's 密码").status.success());
    }

    assert!(
        !dst.join("capy.db").exists(),
        "invalid archives must not initialize the target"
    );
    let preview = run_json(&dst, &["restore", path, "--dry-run", "--restore-config"]);
    assert!(!dst.join("capy.db").exists());
    assert!(!dst.join("chunks").exists());
    assert_eq!(preview["imported_sessions"], 3);
    assert_eq!(preview["images_restored"], 2);
    assert_eq!(preview["config_restored"], false);
    let merge = ["restore", path];
    let first = run_json(&dst, &merge);
    assert_eq!(first["imported_sessions"], 3);
    assert_eq!(first["images_restored"], 2);
    assert_eq!(fs::read_to_string(&local).unwrap(), "retention_days = 8\n");
    let duplicates = run_json(&dst, &["restore", path, "--dry-run"]);
    assert_eq!(duplicates["skipped_duplicates"], 3);
    assert_eq!(duplicates["images_restored"], 0);
    let again = run_json(&dst, &restore);
    assert_eq!(again["skipped_duplicates"], 3);
    assert_eq!(again["imported_frames"], 0);
    assert_eq!(again["config_restored"], true);
    assert_eq!(fs::read_to_string(&local).unwrap(), config);

    let clean = run_json(&dst, &["clean", "--media-only", "--yes"]);
    assert_eq!(clean["deleted_sessions"], 0);
    assert_eq!(clean["deleted_frame_files"], 2);
    let repaired = run_json(&dst, &merge);
    assert_eq!(repaired["imported_sessions"], 0);
    assert_eq!(repaired["images_restored"], 2);
    let db = CapyDb::open_with_key(&dst.join("capy.db"), TEST_DB_KEY).unwrap();
    let rows = db
        .query_export_sessions(&ExportFilter::default(), true)
        .unwrap();
    assert_eq!(rows.len(), 3);
    assert!(fs::read(&rows[0].frames[0].original_image_path)
        .unwrap()
        .starts_with(b"CAPYIMG\x01"));
    let detail = db.read_session_detail(rows[0].id).unwrap().unwrap();
    assert_eq!(
        db.frame_bytes(detail.frames[0].id).unwrap(),
        b"FAKE_HEIC_BYTES_ONE"
    );
    assert!(rows[0].frames[0].ocr_boxes_zstd_b64.is_some());
    drop(db);
    let all = run_json(&dst, &["clean", "--all", "--dry-run"]);
    assert_eq!(all["deleted_orphan_topics"], 3);
    // AUTOINCREMENT retains the old high-water mark even after cleaning.
    // Restore original citations in an empty history, then merge safely.
    run_json(&dst, &["clean", "--all", "--yes"]);
    assert_eq!(run_json(&dst, &merge)["imported_sessions"], 3);
    let db = CapyDb::open_with_key(&dst.join("capy.db"), TEST_DB_KEY).unwrap();
    for row in &rows {
        let restored = db.read_session_detail(row.id).unwrap().unwrap();
        assert_eq!(restored.session.content, row.content);
    }
    drop(db);
    assert_eq!(
        run_json(&dst, &["restore", path, "--allow-duplicates"])["imported_sessions"],
        3
    );
    assert_eq!(
        run_json(&dst, &["clean", "--all", "--dry-run"])["deleted_sessions"],
        6
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn plaintext_archive_checks_media_before_import() {
    use capy::config::CapyPaths;
    let root = mk_temp_dir("plaintext");
    let (mut db, _, _, _, _) = seed_sample_db(&root);
    let paths = CapyPaths::resolve(Some(&root.join("config.toml")), Some(&root)).unwrap();
    let file = root.join("full.capybak");
    let report = db.backup(&paths, &file, None).unwrap();
    assert!(!report.encrypted);
    let conn = rusqlite::Connection::open(&file).unwrap();
    conn.execute("UPDATE assets SET data = zeroblob(length(data))", [])
        .unwrap();
    drop(conn);
    let err = db
        .restore(&paths, &file, None, &ImportOptions::default(), false)
        .unwrap_err();
    assert!(err.to_string().contains("checksum"), "{err}");
    drop(db);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn retention_separates_text_images_and_media_budget() {
    let root = mk_temp_dir("retention");
    let (mut db, chunks, s1, s2, s3) = seed_sample_db(&root);
    let now = 1_765_324_800 + 3 * 86_400;
    let images = db.apply_retention(2, 0, 0, now).unwrap();
    assert_eq!(images.deleted_frame_files, 1);
    assert!(db.read_session_detail(s1).unwrap().is_some());
    let budget = db.apply_retention(7, 0, 21, now).unwrap();
    assert_eq!(budget.deleted_frame_files, 1);
    assert_eq!(db.get_stats(0, &chunks).unwrap().total_sessions, 3);
    db.apply_retention(7, 2, 0, now).unwrap();
    assert!(db.read_session_detail(s1).unwrap().is_none());
    assert!(db.read_session_detail(s2).unwrap().is_some());
    assert!(db.read_session_detail(s3).unwrap().is_some());
    drop(db);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn selective_cleanup_preserves_other_media_and_matches_preview() {
    let dir = mk_temp_dir("selective");
    let (mut db, chunks, s1, _, _) = seed_sample_db(&dir);
    let start = 1_765_324_800;
    let filter = CleanFilter {
        app_filter: Some("WeChat".into()),
        media_only: true,
        since_ts: Some(start + 60),
        ..Default::default()
    };
    let early = CleanFilter {
        since_ts: None,
        older_than_ts: Some(start + 60),
        ..filter.clone()
    };
    let earlier = db.clean(&early, &chunks, true).unwrap();
    assert_eq!(earlier.deleted_frame_rows, 1);
    let mut preview = db.clean(&filter, &chunks, true).unwrap();
    assert_eq!(preview.deleted_frame_rows, 0);
    let actual = db.clean(&filter, &chunks, false).unwrap();
    preview.dry_run = false;
    assert_eq!(
        serde_json::to_value(preview).unwrap(),
        serde_json::to_value(actual).unwrap()
    );
    assert_eq!(db.read_session_detail(s1).unwrap().unwrap().frames.len(), 1);
    drop(db);
    for args in [
        ["clean", "--media-only", "--id", ",", "--yes"],
        ["clean", "--media-only", "--app", " ", "--yes"],
        ["clean", "--media-only", "--query", "", "--yes"],
    ] {
        assert!(!data_cli(&dir, &args, "").status.success());
    }
    let untouched = run_json(&dir, &["clean", "--media-only", "--dry-run"]);
    assert_eq!(untouched["deleted_frame_rows"], 2);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn daemon_backs_up_before_expiry_and_resumes_after_maintenance() {
    use std::time::{Duration, Instant};

    struct Daemon(std::process::Child);
    impl Drop for Daemon {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let root = mk_temp_dir("scheduled");
    let src = root.join("data");
    let dir = root.join("archives");
    drop(seed_sample_db(&src));
    let config = src.join("config.toml");
    // Block every foreground app. Only the synthetic fixture may be archived.
    fs::write(
        &config,
        format!(
            "deny_apps = ['*']\nretention_days = 0\n[backup]\ninterval_hours = 24\ndirectory = {:?}\n",
            dir
        ),
    )
    .unwrap();

    let mut daemon = Daemon(
        Command::new(env!("CARGO_BIN_EXE_capyd"))
            .env("CAPY_DB_KEY", TEST_DB_KEY)
            .env("CAPY_BACKUP_PASSWORD", "test's 密码")
            .arg("--data-dir")
            .arg(&src)
            .arg("--config")
            .arg(&config)
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(15);
    while !src.join("last-backup").exists() {
        assert!(daemon.0.try_wait().unwrap().is_none(), "daemon exited");
        assert!(Instant::now() < deadline, "scheduled backup timed out");
        std::thread::sleep(Duration::from_millis(50));
    }
    let stamp = fs::read_to_string(src.join("last-backup")).unwrap();
    let scheduled = dir.join(format!("capy-{stamp}.capybak"));
    let file = scheduled.to_str().unwrap();
    let verified = run_json(&src, &["backup", "--verify", file]);
    assert_eq!(verified["encrypted"], true);
    assert_eq!(verified["files"], 2);
    let manual = root.join("manual.capybak");
    let after = run_json(
        &src,
        &["backup", "-o", manual.to_str().unwrap(), "--encrypt"],
    );
    assert_eq!(after["sessions"], 3);
    assert_eq!(after["files"], 0);
    let clean = run_json(&src, &["clean", "--all", "--yes"]);
    assert_eq!(clean["deleted_sessions"], 3);
    let restored = run_json(&src, &["restore", file]);
    assert_eq!(restored["imported_sessions"], 3);
    assert_eq!(restored["images_restored"], 2);
    assert!(daemon.0.try_wait().unwrap().is_none());
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
    drop(daemon);
    fs::remove_dir_all(root).unwrap();
}
