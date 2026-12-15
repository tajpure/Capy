use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

#[test]
fn codex_can_discover_tools_before_unlock_and_retry_in_the_same_process() {
    let root = std::env::temp_dir().join(format!(
        "capy-mcp-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    let data = root.join("data");
    let config = root.join("config.toml");
    let mut child = Command::new(env!("CARGO_BIN_EXE_capy"))
        .arg("--config")
        .arg(&config)
        .arg("--data-dir")
        .arg(&data)
        .arg("mcp")
        .env("CAPY_DB_KEY", "ab".repeat(32))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut rpc = |id: u32, method: &str, params: Value| {
        let req = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        writeln!(child.stdin.as_mut().unwrap(), "{req}").unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let reply: Value = serde_json::from_str(&line).expect("expected MCP response");
        assert_eq!(reply["id"], id);
        reply["result"].clone()
    };
    let init = rpc(1, "initialize", json!({"protocolVersion":"2025-11-25"}));
    assert_eq!(init["serverInfo"]["name"], "capy");
    assert_eq!(init["protocolVersion"], "2025-11-25");
    let tools = rpc(2, "tools/list", json!({}));
    let tools = tools["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 3);
    for name in ["resume_context", "query_sessions", "read_session"] {
        let tool = tools.iter().find(|t| t["name"] == name).unwrap();
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
        assert_eq!(tool["annotations"]["openWorldHint"], false);
        assert_eq!(tool["annotations"]["destructiveHint"], false);
    }
    assert_eq!(
        rpc(10, "resources/templates/list", json!({})),
        json!({"resourceTemplates":[]})
    );
    assert!(!root.exists(), "discovery must not initialize storage");

    // An uninitialized database must remain absent until Capy itself starts.
    let call = json!({"name":"get_timeline_overview","arguments":{}});
    let failure = rpc(3, "tools/call", call.clone());
    assert_eq!(failure["isError"], true);
    assert!(failure["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("database unavailable"));
    assert_eq!(rpc(4, "ping", json!({})), json!({}));
    assert!(
        !root.exists(),
        "a query must not bootstrap storage or config"
    );
    let path = data.join("capy.db");
    fs::create_dir_all(&data).unwrap();
    fs::write(&path, b"not an encrypted database").unwrap();
    assert_eq!(rpc(11, "tools/call", call.clone())["isError"], true);
    assert_eq!(fs::read(&path).unwrap(), b"not an encrypted database");
    fs::remove_file(&path).unwrap();
    let mut writer = capy::db::CapyDb::open_with_key(&path, &"ab".repeat(32)).unwrap();
    let success = rpc(5, "tools/call", call);
    assert_eq!(success["isError"], false);
    // A cached reader must see records committed after the first successful call.
    let now = chrono::Local::now().timestamp();
    let session = capy::db::NewSession {
        source_type: "screen".into(),
        app_bundle_id: "test".into(),
        app_name: "Test".into(),
        window_title: None,
        url: None,
        context_anchor: None,
        content: "capy_read_probe\nCapyCheck 75316482".into(),
        token_estimate: 3,
        started_at: now - 10,
        ended_at: now,
    };
    let id = writer.insert_session_with_frames(&session, &[]).unwrap();
    let search = rpc(
        6,
        "tools/call",
        json!({"name":"search_memory","arguments":{"query":"capy_read_probe"}}),
    );
    assert_eq!(search["isError"], false, "{search}");
    assert!(search["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains(&format!("session_id={id}")));
    let detail = rpc(
        7,
        "tools/call",
        json!({"name":"read_session_detail","arguments":{"session_id":id}}),
    );
    assert_eq!(detail["isError"], false, "{detail}");
    let resume = rpc(
        8,
        "tools/call",
        json!({"name":"resume_context","arguments":{"topic":"capy_read_probe"}}),
    );
    assert_eq!(resume["isError"], false, "{resume}");
    assert_eq!(resume["structuredContent"]["history_access"], "allowed");
    assert_eq!(resume["structuredContent"]["capture_status"], "paused");
    for r in [&search, &detail, &resume] {
        assert!(r["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("history_access=allowed"));
    }
    let entries = capy::mcp::read_mcp_audit(&path, 3);
    for e in entries {
        let row = &e.returned.as_ref().unwrap()[0];
        assert_eq!(row.session_id, id);
        assert_eq!(row.setup_tag, capy::mcp::setup_tag("CapyCheck 75316482"));
    }
    let r = rpc(
        9,
        "tools/call",
        json!({"name":"query_sessions","arguments":{"query":"CapyCheck","time_range":"15m"}}),
    );
    assert!(r.to_string().contains("75316482"));
    let log = fs::read_to_string(capy::mcp::audit_log_path(&path)).unwrap();
    assert!(
        !log.contains("75316482") && !log.contains("CapyCheck") && !log.contains("capy_read_probe")
    );
    // Simulate the daemon's PID lock without starting capture. Blocking
    // history must remain effective even if the collector looks active.
    let pid_path = data.join("capyd.pid");
    let mut pid = fs::File::create(&pid_path).unwrap();
    writeln!(pid, "{}", std::process::id()).unwrap();
    pid.lock().unwrap();
    // An existing client must observe a pause without restarting or regranting.
    for (action, blocked) in [("pause", true), ("pause", true), ("resume", false)] {
        let out = Command::new(env!("CARGO_BIN_EXE_capy"))
            .arg("--config")
            .arg(&config)
            .arg("--data-dir")
            .arg(&data)
            .args(["privacy", action, "--json"])
            .output()
            .unwrap();
        assert!(out.status.success());
        let status: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(status["mcp_paused"], blocked);
        for (name, args) in [
            ("read_session_detail", json!({"session_id": id})),
            ("search_memory", json!({"query":"capy_read_probe"})),
            ("get_timeline_overview", json!({})),
            ("resume_context", json!({"source_app":"Test"})),
        ] {
            let result = rpc(12, "tools/call", json!({"name":name,"arguments":args}));
            assert_eq!(result["isError"], blocked);
            if blocked {
                assert!(!result.to_string().contains("capy_read_probe"));
                assert!(!result.to_string().contains("allowed"));
                assert!(result.get("structuredContent").is_none());
            } else if name == "resume_context" {
                assert!(result.to_string().contains("capy_read_probe"));
                assert_eq!(result["structuredContent"]["history_access"], "allowed");
                assert_eq!(result["structuredContent"]["capture_status"], "active");
            }
        }
    }
    assert!(!config.exists());
    drop(writer);
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn codex_regrant_enables_a_disabled_entry_and_keeps_tool_filters() {
    use capy::init::{configure_mcp_clients, discover_mcp_clients};
    use std::path::Path;

    let home = std::env::temp_dir().join(format!("capy-regrant-{}", std::process::id()));
    fs::create_dir_all(home.join(".codex")).unwrap();
    let cfg = home.join(".codex/config.toml");
    fs::write(
        &cfg,
        r#"[mcp_servers.capy]
command = "/previous/capy"
args = ["mcp"]
enabled = false
disabled_tools = ["read_session_detail"]
default_tools_approval_mode = "prompt"
[mcp_servers.capy.tools.search_memory]
approval_mode = "writes"
"#,
    )
    .unwrap();
    let enabled = || {
        discover_mcp_clients(&home)
            .iter()
            .any(|client| client.id == "codex" && client.mcp_enabled)
    };
    assert!(!enabled());
    configure_mcp_clients(
        &home,
        Path::new("/new/capy"),
        None,
        None,
        &["codex".into()],
        &[],
        false,
    )
    .unwrap();
    assert!(enabled());
    let doc: toml::Value = toml::from_str(&fs::read_to_string(&cfg).unwrap()).unwrap();
    let entry = &doc["mcp_servers"]["capy"];
    assert_eq!(entry["command"].as_str(), Some("/new/capy"));
    assert_eq!(
        entry["disabled_tools"][0].as_str(),
        Some("read_session_detail")
    );
    assert_eq!(
        entry["default_tools_approval_mode"].as_str(),
        Some("prompt")
    );
    assert_eq!(
        entry["tools"]["search_memory"]["approval_mode"].as_str(),
        Some("writes")
    );
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn resume_stdio_preserves_matching_lines_and_latest_state_in_long_logs() {
    let root = std::env::temp_dir().join(format!("capy-stdio-long-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let key = "ba".repeat(32);
    let mut db = capy::db::CapyDb::open_with_key(&root.join("capy.db"), &key).unwrap();
    let now = chrono::Utc::now().timestamp();
    let mut ids = Vec::new();
    for (app, title, text) in [
        (
            "Claude",
            "Store",
            format!(
                "{}\n核对支付边界 in checkout.rs\n{}\n下一步重测",
                "前文".repeat(500),
                "记录".repeat(1800)
            ),
        ),
        (
            "Terminal",
            "cargo test",
            format!(
                "{}\ncheckout.rs:34 FAIL 预期 50\n{}\nexit code 1",
                "setup ".repeat(100),
                "trace ".repeat(120)
            ),
        ),
        ("Messages", "私人", "checkout.rs PRIVATE_MARKER".into()),
        ("Terminal", "other", "oldcheckout.rs WRONG_FILE".into()),
        ("Codex", "New task", "接着 Claude 的支付边界问题做".into()),
    ] {
        let at = now - 90 + ids.len() as i64 * 10;
        ids.push(
            db.insert_session_with_frames(
                &capy::db::NewSession {
                    source_type: "screen".into(),
                    app_bundle_id: format!("app.{app}"),
                    app_name: app.into(),
                    window_title: Some(title.into()),
                    url: None,
                    context_anchor: Some(format!("app:{app}")),
                    content: text,
                    token_estimate: 1000,
                    started_at: at,
                    ended_at: at + 5,
                },
                &[],
            )
            .unwrap(),
        );
    }
    drop(db);
    let command = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_capy"));
        cmd.env("CAPY_DB_KEY", &key)
            .arg("--config")
            .arg(root.join("config.toml"))
            .arg("--data-dir")
            .arg(&root);
        cmd
    };
    let mut child = command()
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"resume_context","arguments":{"source_app":"Claude","topic":"支付边界"}}});
    writeln!(child.stdin.take().unwrap(), "{request}").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    let cli = command()
        .args(["resume", "--from", "Claude", "支付边界", "--json"])
        .output()
        .unwrap();
    assert!(cli.status.success());
    let bundle: Value = serde_json::from_slice(&cli.stdout).unwrap();
    fs::remove_dir_all(root).unwrap();
    let text = reply["result"]["content"][0]["text"].as_str().unwrap();
    for needle in [
        "核对支付边界 in checkout.rs",
        "下一步重测",
        "checkout.rs:34 FAIL 预期 50",
        "exit code 1",
    ] {
        assert!(text.contains(needle), "MCP missing {needle}");
        assert!(bundle.to_string().contains(needle), "CLI missing {needle}");
    }
    assert_eq!(bundle["primary_sessions"][0]["id"], ids[0]);
    assert_eq!(bundle["companion_sessions"][0]["session_id"], ids[1]);
    assert!(text.contains(&format!("session_id={}", ids[1])));
    assert!(!text.contains("PRIVATE_MARKER") && !text.contains("WRONG_FILE"));
    assert!(
        bundle["primary_sessions"][0]["content"]
            .as_str()
            .unwrap()
            .chars()
            .count()
            <= 2450
    );
    assert!(
        bundle["companion_sessions"][0]["excerpt"]
            .as_str()
            .unwrap()
            .chars()
            .count()
            <= 265
    );
}

#[test]
fn capyd_serves_mcp_directly() {
    let root = std::env::temp_dir().join(format!(
        "capyd-mcp-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    let data = root.join("data");
    let config = root.join("config.toml");
    let mut child = Command::new(env!("CARGO_BIN_EXE_capyd"))
        .arg("--config")
        .arg(&config)
        .arg("--data-dir")
        .arg(&data)
        .arg("mcp")
        .env("CAPY_DB_KEY", "cd".repeat(32))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let req = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}});
    writeln!(child.stdin.take().unwrap(), "{req}").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{:?}", output);
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["result"]["serverInfo"]["name"], "capy");
    assert!(!root.exists(), "MCP discovery must not initialize storage");
}
