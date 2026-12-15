#![cfg(target_os = "macos")]

use capy::bridge::OcrBox;
use capy::db::{compress_ocr_boxes, CapyDb, NewFrame, NewSession};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

fn frame(at: i64, words: &[(&str, f32)]) -> NewFrame {
    let boxes: Vec<_> = words
        .iter()
        .map(|(text, x)| OcrBox {
            text: text.to_string(),
            x: *x,
            y: 0.2,
            w: 0.1,
            h: 0.03,
            confidence: 1.0,
        })
        .collect();
    NewFrame {
        captured_at: at,
        video_chunk_path: String::new(),
        frame_offset_ms: 0,
        ocr_boxes_zstd: Some(compress_ocr_boxes(&boxes).unwrap()),
    }
}

#[test]
fn shuttle_views_over_one_stdio_connection() {
    let root = std::env::temp_dir().join(format!(
        "capy-views-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("capy.db");
    let key = "37".repeat(32);
    let mut db = CapyDb::open_with_key(&path, &key).unwrap();
    let at = chrono::Local::now()
        .date_naive()
        .and_hms_opt(12, 0, 0)
        .unwrap()
        .and_local_timezone(chrono::Local)
        .single()
        .unwrap()
        .timestamp();
    let original = "运费规则：\n\n• 复核边界\n$ npm test\nFAIL shipping.js\n";
    let session = NewSession {
        source_type: "screen".into(),
        app_bundle_id: "com.example.demo".into(),
        app_name: "Demo".into(),
        window_title: Some("Review".into()),
        url: None,
        context_anchor: None,
        content: original.into(),
        token_estimate: 12,
        started_at: at,
        ended_at: at + 5,
    };
    let mut missing = frame(at + 4, &[]);
    missing.ocr_boxes_zstd = None;
    let sid = db
        .insert_session_with_frames(
            &session,
            &[
                frame(at + 3, &[("PASS later", 0.1)]),
                frame(at + 1, &[("美元包邮", 0.32), ("订单满", 0.1), ("50", 0.21)]),
                missing,
            ],
        )
        .unwrap();
    let other = NewSession {
        content: "unrelated-record".into(),
        started_at: at + 6,
        ended_at: at + 7,
        ..session.clone()
    };
    let other_id = db
        .insert_session_with_frames(&other, &[frame(at + 6, &[("unrelated-frame", 0.1)])])
        .unwrap();
    let other_frame = db.read_session_detail(other_id).unwrap().unwrap().frames[0].id;
    let text_only = db.insert_session_with_frames(&other, &[]).unwrap();
    let mut broken = frame(at + 6, &[]);
    broken.ocr_boxes_zstd = Some(vec![1, 2, 3]);
    let corrupted = db.insert_session_with_frames(&other, &[broken]).unwrap();
    drop(db);

    let mut child = Command::new(env!("CARGO_BIN_EXE_capy"))
        .arg("--data-dir")
        .arg(&root)
        .arg("--config")
        .arg(root.join("config.toml"))
        .arg("mcp")
        .env("CAPY_DB_KEY", key)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut id = 0;
    let mut rpc = |method: &str, params: Value| {
        id += 1;
        let request = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        writeln!(child.stdin.as_mut().unwrap(), "{request}").unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["id"], id);
        let result = &reply["result"];
        if let Some(data) = result.get("structuredContent") {
            assert_eq!(result["isError"], false);
            assert_eq!(data["history_access"], "allowed");
            assert_eq!(result["content"].as_array().unwrap().len(), 1);
            assert_eq!(
                serde_json::from_str::<Value>(result["content"][0]["text"].as_str().unwrap())
                    .unwrap(),
                *data
            );
        }
        result.clone()
    };
    let tools = rpc("tools/list", json!({}));
    let tool = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "read_session")
        .unwrap();
    assert_eq!(
        tool["inputSchema"]["properties"]["view"]["enum"],
        json!(["session", "raw", "timeline", "frame"])
    );
    let day = rpc(
        "tools/call",
        json!({"name":"get_timeline_overview","arguments":{
            "view":"timeline", "date":chrono::Local::now().format("%Y-%m-%d").to_string()
        }}),
    );
    assert_eq!(
        day["structuredContent"]["sessions"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    assert_eq!(day["structuredContent"]["sessions"][0]["session_id"], sid);
    assert!(!day.to_string().contains("unrelated-record"));

    let mut read = |args: Value| {
        rpc(
            "tools/call",
            json!({"name":"read_session_detail","arguments":args}),
        )
    };
    let legacy = read(json!({"session_id":sid}));
    assert!(legacy.get("structuredContent").is_none());
    assert!(legacy["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains(original));
    let timeline = read(json!({"session_id":sid,"view":"timeline"}));
    assert!(!timeline.to_string().contains("shipping.js"));
    assert!(!timeline.to_string().contains("PASS later"));
    let frames = timeline["structuredContent"]["frames"].as_array().unwrap();
    assert_eq!(frames.len(), 3);
    assert_eq!(frames[0]["captured_at"], at + 1);
    assert_eq!(frames[2]["has_ocr_boxes"], false);
    let first = read(json!({"session_id":sid,"view":"frame","frame_id":frames[0]["frame_id"]}));
    assert_eq!(
        first["structuredContent"]["blocks"][0]["text"],
        "订单满 50 美元包邮"
    );
    assert!(!first.to_string().contains("shipping.js"));
    assert!(!first.to_string().contains("PASS later"));
    let latest = read(json!({"session_id":sid,"view":"frame"}));
    assert_eq!(
        latest["structuredContent"]["blocks"][0],
        json!({"style":"code","text":"PASS later"})
    );
    let session = read(json!({"session_id":sid,"view":"session"}));
    assert_eq!(
        session["structuredContent"]["blocks"],
        json!([
            {"style":"heading","text":"运费规则："},{"style":"list","text":"• 复核边界"},
            {"style":"code","text":"$ npm test\nFAIL shipping.js"}
        ])
    );
    let raw = read(json!({"session_id":sid,"view":"raw"}));
    assert_eq!(raw["structuredContent"]["text"], original);
    for args in [
        json!({"session_id":sid,"view":"frame","frame_id":other_frame}),
        json!({"session_id":sid,"view":"frame","frame_id":frames[2]["frame_id"]}),
        json!({"session_id":sid,"view":"frame","frame_id":"1"}),
        json!({"session_id":sid,"view":"frame","frame_id":0}),
        json!({"session_id":sid,"view":"raw","frame_id":1}),
        json!({"session_id":sid,"frame_id":1}),
        json!({"session_id":sid,"view":"other"}),
        json!({"session_id":text_only,"view":"frame"}),
        json!({"session_id":corrupted,"view":"frame"}),
    ] {
        let r = read(args);
        assert_eq!(r["isError"], true, "{r}");
        assert!(!r.to_string().contains("unrelated"));
        assert!(r.get("structuredContent").is_none());
    }
    let batch = read(json!({"session_ids":[sid,999999]}));
    assert_eq!(batch["isError"], false);
    let page = read(json!({"session_id":sid,"view":"raw","offset":99999}));
    assert_eq!(page["structuredContent"]["text"], "");
    let audit = capy::mcp::read_mcp_audit(&path, 50);
    let returned = |index: usize| audit[index].returned.as_ref().unwrap();
    assert_eq!(returned(0)[0].kind, "metadata");
    assert_eq!(returned(1).len(), 1);
    assert_eq!(returned(1)[0].session_id, sid);
    assert_eq!(returned(1)[0].app, "Demo");
    assert_eq!(audit[1].images, Some(0));
    assert_eq!(audit[2].status.as_deref(), Some("error"));
    assert!(returned(2).is_empty());
    assert_eq!(returned(audit.len() - 1).len(), 4);
    assert!(audit.iter().any(|entry| entry
        .returned
        .as_ref()
        .unwrap()
        .iter()
        .any(|r| r.kind == "frame")));
    let log = std::fs::read_to_string(capy::mcp::audit_log_path(&path)).unwrap();
    for marker in ["shipping.js", "unrelated-record", "Review", "订单满"] {
        assert!(!log.contains(marker));
    }
    std::fs::write(capy::mcp::pause_marker(&path), "").unwrap();
    for view in ["frame", "session", "raw", "timeline"] {
        let blocked = read(json!({"session_id":sid,"view":view}));
        assert_eq!(blocked["isError"], true);
        assert!(blocked.to_string().contains("paused"));
    }
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
    std::fs::remove_dir_all(root).unwrap();
}
