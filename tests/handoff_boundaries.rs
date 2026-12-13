//! Negative controls beyond the scored tasks. Check all returned metadata too.
use capy::db::{CapyDb, NewSession};
use capy::mcp::handle_jsonrpc_message;
use chrono::Local;
use serde_json::{json, Value};
use std::path::Path;

type Row<'a> = (i64, &'a str, &'a str, &'a str, &'a str, Option<&'a str>);

fn seed(db: &mut CapyDb, rows: &[Row<'_>]) {
    let now = Local::now().timestamp();
    for &(age, app, title, anchor, text, url) in rows {
        db.insert_session_with_frames(
            &NewSession {
                source_type: "screen".into(),
                app_bundle_id: format!("sample.{app}"),
                app_name: app.into(),
                window_title: Some(title.into()),
                url: url.map(str::to_owned),
                context_anchor: Some(anchor.into()),
                content: text.into(),
                token_estimate: 20,
                started_at: now - age,
                ended_at: now - age + 5,
            },
            &[],
        )
        .unwrap();
    }
}

fn run(rows: &[Row<'_>], args: Value) -> String {
    let mut db = CapyDb::in_memory(Path::new(":memory:")).unwrap();
    seed(&mut db, rows);
    let reply = handle_jsonrpc_message(
        &db,
        &json!({
            "jsonrpc":"2.0", "id":1, "method":"tools/call",
            "params":{"name":"resume_context","arguments":args}
        }),
    )
    .unwrap();
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    reply["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn filename_conflicts_are_resolved_per_file_before_truncation() {
    let rows = [
        (
            500,
            "Claude",
            "Aurora",
            "project:aurora",
            "Check handlers.rs and scheduler.ts.",
            None,
        ),
        (
            440,
            "Terminal",
            "~/Aurora — test",
            "app:Terminal",
            "handlers.rs first FAIL",
            None,
        ),
        (
            410,
            "Terminal",
            "~/Aurora — retest",
            "app:Terminal",
            "handlers.rs then PASS",
            None,
        ),
        (
            360,
            "Terminal",
            "tests",
            "app:Terminal",
            "scheduler.ts timeout",
            None,
        ),
        (
            350,
            "Cursor",
            "scheduler.ts — aurora",
            "project:aurora",
            "edit scheduler.ts",
            None,
        ),
        (
            330,
            "Terminal",
            "notaurora",
            "app:Terminal",
            "handlers.rs unwanted",
            None,
        ),
        (
            280,
            "Terminal",
            "aurora-old",
            "app:Terminal",
            "handlers.rs unwanted",
            None,
        ),
        (
            200,
            "Terminal",
            "aurora",
            "project:foreign",
            "handlers.rs unwanted",
            None,
        ),
        (
            160,
            "Terminal",
            "elsewhere",
            "app:Terminal",
            "oldhandlers.rs unwanted",
            None,
        ),
        (
            120,
            "Terminal",
            "elsewhere",
            "app:Terminal",
            "handlers.rs.bak unwanted",
            None,
        ),
        (
            90,
            "Terminal",
            "elsewhere",
            "app:Terminal",
            "handlers.rs unwanted",
            None,
        ),
    ];
    let text = run(&rows, json!({"source_app":"Claude"}));
    assert!(text.find("first FAIL").unwrap() < text.find("then PASS").unwrap());
    assert!(text.contains("scheduler.ts timeout"));
    assert!(
        !text.contains("unwanted") && !text.contains("foreign"),
        "{text}"
    );
}

#[test]
fn terminal_siblings_need_a_link_and_must_not_be_other_agents() {
    let text = run(
        &[
            (
                400,
                "iTerm2",
                "Claude Code — Nova",
                "git:nova",
                "Modify workers.py",
                None,
            ),
            (310, "iTerm2", "pytest", "git:nova", "confirmed test", None),
            (
                280,
                "iTerm2",
                "shell",
                "app:iTerm2",
                "workers.py trace",
                None,
            ),
            (
                240,
                "iTerm2",
                "Codex — Nova",
                "git:nova",
                "workers.py unwanted",
                None,
            ),
            (
                210,
                "iTerm2",
                "test",
                "git:other",
                "workers.py unwanted",
                None,
            ),
            (180, "iTerm2", "mail", "app:iTerm2", "unwanted", None),
            (
                150,
                "iTerm2",
                "Claude Code — Old",
                "git:old",
                "workers.py unwanted",
                None,
            ),
        ],
        json!({"source_app":"Claude Code","topic":"Nova"}),
    );
    assert!(
        text.contains("confirmed test") && text.contains("workers.py trace"),
        "{text}"
    );
    assert!(!text.contains("unwanted"), "{text}");
}

#[test]
fn browser_siblings_exclude_query_only_matches_and_other_conversations() {
    let text = run(
        &[
            (
                500,
                "Chrome",
                "OIDC",
                "domain:claude.ai",
                "OIDC check",
                Some("https://claude.ai/chat/main"),
            ),
            (
                400,
                "Chrome",
                "OIDC specification",
                "domain:docs.example",
                "good spec",
                Some("https://docs.example/openid"),
            ),
            (
                560,
                "Chrome",
                "OIDC",
                "domain:claude.ai",
                "unwanted",
                Some("https://claude.ai/chat/old"),
            ),
            (
                310,
                "Chrome",
                "OIDC",
                "domain:chatgpt.com",
                "unwanted",
                Some("https://chatgpt.com/c/42"),
            ),
            (
                290,
                "Chrome",
                "OIDC",
                "domain:claude.ai.example",
                "unwanted",
                Some("https://claude.ai.example/fake"),
            ),
            (
                260,
                "Chrome",
                "OIDC",
                "domain:mail.example",
                "unwanted",
                Some("https://mail.example/inbox"),
            ),
            (
                230,
                "Chrome",
                "Search",
                "domain:other.example",
                "unwanted",
                Some("https://other.example/?q=OIDC"),
            ),
            (
                200,
                "Chrome",
                "Inbox",
                "domain:other.example",
                "OIDC unwanted",
                Some("https://other.example/dm"),
            ),
        ],
        json!({"source_app":"Claude","topic":"OIDC"}),
    );
    assert!(
        text.contains("good spec") && text.contains("OIDC check"),
        "{text}"
    );
    for bad in [
        "unwanted",
        "/chat/old",
        "chatgpt.com",
        "claude.ai.example",
        "mail.example",
        "other.example",
    ] {
        assert!(!text.contains(bad), "{text}");
    }
}

#[test]
fn implicit_reply_needs_a_specific_work_group_question_and_timing() {
    let mut rows = [
        (
            500,
            "Claude",
            "北辰定价",
            "project:north",
            "是否保留折扣？",
            None,
        ),
        (
            440,
            "WeChat",
            "北辰运营群",
            "chat:WeChat:北辰运营群",
            "同意，保留到月底。",
            None,
        ),
        (
            380,
            "WeChat",
            "北辰家庭群",
            "chat:WeChat:家庭",
            "确认，unwanted",
            None,
        ),
        (
            340,
            "WeChat",
            "北辰二期运营群",
            "chat:WeChat:二期",
            "确认，unwanted",
            None,
        ),
        (
            320,
            "WeChat",
            "北辰运营群",
            "chat:WeChat:北辰运营群",
            "确认了吗？unwanted",
            None,
        ),
        (
            260,
            "WeChat",
            "北辰运营群",
            "chat:WeChat:北辰运营群",
            "确认\nunwanted",
            None,
        ),
        (
            180,
            "WeChat",
            "北辰运营群",
            "chat:WeChat:北辰运营群",
            "确认，unwanted",
            None,
        ),
        (
            600,
            "WeChat",
            "北辰运营群",
            "chat:WeChat:北辰运营群",
            "确认，unwanted",
            None,
        ),
    ];
    let args = json!({"source_app":"Claude"});
    let text = run(&rows, args.clone());
    assert!(
        text.contains("保留到月底") && !text.contains("unwanted"),
        "{text}"
    );
    let mut ambiguous = rows.to_vec();
    ambiguous.push((
        410,
        "WeChat",
        "北辰产品组",
        "chat:WeChat:北辰产品组",
        "确认，月底取消。",
        None,
    ));
    assert!(!run(&ambiguous, args.clone()).contains("WeChat"));
    rows[0].4 = "正在整理定价方案。";
    assert!(!run(&rows, args).contains("WeChat"));
}

#[test]
fn coincident_chat_topics_do_not_expose_contacts_or_metadata() {
    let rows = [
        (
            400,
            "Codex",
            "退款",
            "project:orders",
            "退款期限需要确认",
            None,
        ),
        (
            330,
            "WeChat",
            "财务",
            "chat:WeChat:财务",
            "退款期限已更新",
            None,
        ),
        (
            290,
            "WeChat",
            "财务",
            "chat:WeChat:财务",
            "退款 unlinked",
            None,
        ),
        (
            240,
            "WeChat",
            "王小明",
            "chat:WeChat:个人",
            "退款期限私聊",
            None,
        ),
        (
            200,
            "Messages",
            "家庭财务",
            "chat:Messages:家庭",
            "退款期限私聊",
            None,
        ),
        (
            170,
            "WeChat",
            "研发",
            "chat:WeChat:研发",
            "退款期限私聊",
            Some("https://hidden.example/"),
        ),
    ];
    let text = run(&rows, json!({"source_app":"Codex","topic":"退款"}));
    assert!(
        text.contains("已更新") && !text.contains("unlinked"),
        "{text}"
    );
    for result in [text, run(&rows, json!({"topic":"退款"}))] {
        for bad in [
            "私聊",
            "王小明",
            "个人",
            "家庭",
            "Messages",
            "研发",
            "hidden.example",
        ] {
            assert!(!result.contains(bad), "{result}");
        }
    }
}

#[test]
fn extended_history_is_backward_only_and_requires_an_exact_project() {
    let rows = [
        (
            1400,
            "Cursor",
            "archive",
            "git:atlas",
            "See archive.rs",
            None,
        ),
        (
            2300,
            "Notes",
            "repro",
            "git:atlas",
            "prior reproduction",
            None,
        ),
        (
            2400,
            "Terminal",
            "atlas",
            "app:Terminal",
            "archive.rs unwanted",
            None,
        ),
        (
            3300,
            "Terminal",
            "build",
            "git:atlas",
            "archive.rs unwanted",
            None,
        ),
        (350, "Notes", "later", "git:atlas", "unwanted", None),
    ];
    let text = run(&rows, json!({"source_app":"Cursor"}));
    assert!(
        text.contains("prior reproduction") && !text.contains("unwanted"),
        "{text}"
    );
    let explicit = run(&rows, json!({"source_app":"Cursor","window_minutes":10}));
    assert!(!explicit.contains("prior reproduction") && !explicit.contains("unwanted"));
}

#[test]
fn cli_window_overrides_the_same_default_as_mcp() {
    use std::{fs, process::Command};
    let root = std::env::temp_dir().join(format!(
        "capy-window-{}-{}",
        std::process::id(),
        Local::now().timestamp_nanos_opt().unwrap()
    ));
    fs::create_dir(&root).unwrap();
    let key = "bc".repeat(32);
    let mut db = CapyDb::open_with_key(&root.join("capy.db"), &key).unwrap();
    seed(
        &mut db,
        &[
            (300, "Cursor", "editor", "project:aurora", "new task", None),
            (
                1200,
                "Notes",
                "repro",
                "project:aurora",
                "earlier steps",
                None,
            ),
        ],
    );
    drop(db);
    for (args, count) in [
        (vec![], 1),
        (vec!["--window", "10m"], 0),
        (vec!["--window", "20m"], 1),
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_capy"))
            .env("HOME", &root)
            .env("CAPY_DB_KEY", &key)
            .arg("--data-dir")
            .arg(&root)
            .arg("--config")
            .arg(root.join("config.toml"))
            .args(["resume", "--from", "Cursor", "--json"])
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        let bundle: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(
            bundle["companion_sessions"].as_array().unwrap().len(),
            count
        );
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn resume_prefers_apps_over_mentions_and_explains_topic_hits() {
    use std::{fs, process::Command};
    let root = std::env::temp_dir().join(format!(
        "capy-resume-app-{}-{}",
        std::process::id(),
        Local::now().timestamp_nanos_opt().unwrap()
    ));
    fs::create_dir(&root).unwrap();
    let key = "ac".repeat(32);
    let mut db = CapyDb::open_with_key(&root.join("capy.db"), &key).unwrap();
    let doc = format!(
        "capy config deny add WeChat\n{}",
        "More README text. ".repeat(240)
    );
    seed(
        &mut db,
        &[
            (
                90_000,
                "微信",
                "微信",
                "chat:微信:微信",
                "会议时间已更新",
                None,
            ),
            (
                2400,
                "Notes",
                "Project plan",
                "app:Notes",
                "Quarterly plan",
                None,
            ),
            (60, "ChatGPT", "README", "app:ChatGPT", &doc, None),
        ],
    );
    drop(db);

    let cli = |args: &[&str], color: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_capy"));
        command
            .env("HOME", &root)
            .env("CAPY_DB_KEY", &key)
            .env_remove("NO_COLOR")
            .env("CLICOLOR_FORCE", "1")
            .arg("--data-dir")
            .arg(&root)
            .arg("--config")
            .arg(root.join("config.toml"))
            .arg("resume")
            .args(args);
        if !color {
            command.env("NO_COLOR", "1");
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let json = |args: &[&str]| {
        let mut args = args.to_vec();
        args.push("--json");
        serde_json::from_str::<Value>(&cli(&args, true)).unwrap()
    };
    for args in [
        vec!["wechat"],
        vec!["WeChat"],
        vec!["微信"],
        vec!["@WECHAT"],
        vec!["--from", "wechat"],
        vec!["--from", "微信", "时间"],
    ] {
        let result = json(&args);
        assert_eq!(
            result["primary_sessions"][0]["app_name"], "微信",
            "{args:?}"
        );
        assert!(!result.to_string().contains("README"));
    }
    assert_eq!(json(&["wechat", "--lookback-days", "1"])["found"], false);
    assert_eq!(json(&["@unknown"])["found"], false);
    for name in ["notes", "SAMPLE.Notes"] {
        assert_eq!(json(&[name])["primary_sessions"][0]["app_name"], "Notes");
    }
    for args in [
        vec!["?wechat"],
        vec!["--topic", "wechat"],
        vec!["--from", "ChatGPT", "wechat"],
        vec!["deny add"],
    ] {
        assert_eq!(json(&args)["primary_sessions"][0]["app_name"], "ChatGPT");
    }

    let app = cli(&["wechat"], false);
    assert!(
        app.contains("App · wechat → 微信") && !app.contains('\x1b'),
        "{app}"
    );
    let topic = cli(&["--topic", "wechat"], true);
    let preview = topic.split("# Context Resume").next().unwrap();
    let marked = capy::ui::Theme { color: true }.highlight_matches("deny add WeChat", "wechat");
    assert!(
        preview.contains("Text match") && preview.contains(&marked),
        "{preview}"
    );
    assert!(cli(&["Project plan"], false).contains("Title match"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn conflicting_unverified_runs_withhold_both_excerpts_in_either_order() {
    for (first, later) in [("PASS", "FAIL"), ("FAIL", "PASS")] {
        let text = run(
            &[
                (
                    200,
                    "Claude",
                    "Chat",
                    "app:Claude",
                    "Verify payment.swift",
                    None,
                ),
                (
                    180,
                    "Terminal",
                    "zsh",
                    "app:Terminal",
                    &format!("payment.swift {first} alpha"),
                    None,
                ),
                (
                    130,
                    "Terminal",
                    "zsh",
                    "app:Terminal",
                    &format!("payment.swift {later} beta"),
                    None,
                ),
            ],
            json!({"source_app":"Claude"}),
        );
        assert!(
            text.contains("Conflicting runs")
                && text.contains("#2 #3")
                && text.contains("No result selected")
                && !text.contains("alpha"),
            "{text}"
        );
        assert!(!text.contains("beta"), "{text}");
    }
}

#[test]
fn generic_filename_needs_corroboration_and_long_logs_keep_failure_and_tail() {
    let content = format!(
        "main.rs FAIL at line 39\n{}\nmain.rs PASS after fix",
        "other output\n".repeat(100)
    );
    let text = run(
        &[
            (
                360,
                "Claude",
                "Alpine",
                "app:Claude",
                "Verify main.rs",
                None,
            ),
            (330, "Terminal", "Alpine ci", "app:Terminal", &content, None),
            (
                305,
                "Terminal",
                "other",
                "app:Terminal",
                "main.rs PASS wrong",
                None,
            ),
            (
                300,
                "Messages",
                "Family",
                "chat:Messages:Family",
                "main.rs FAIL private",
                None,
            ),
        ],
        json!({"source_app":"Claude"}),
    );
    assert!(
        text.contains("FAIL at line 39") && text.contains("PASS after fix"),
        "{text}"
    );
    assert!(
        !text.contains("wrong") && !text.contains("private"),
        "{text}"
    );
    let text = run(
        &[
            (200, "Claude", "Chat", "app:Claude", "Open main.rs", None),
            (
                180,
                "Terminal",
                "zsh",
                "app:Terminal",
                "main.rs unrelated",
                None,
            ),
        ],
        json!({"source_app":"Claude"}),
    );
    assert!(!text.contains("main.rs unrelated"), "{text}");
}

#[test]
fn generic_name_and_an_unrelated_verdict_do_not_correlate() {
    let text = run(
        &[
            (200, "Claude", "Chat", "app:Claude", "Verify main.rs", None),
            (
                180,
                "Terminal",
                "zsh",
                "app:Terminal",
                "opened main.rs\ninvoice.py PASS unrelated",
                None,
            ),
        ],
        json!({"source_app":"Claude"}),
    );
    assert!(!text.contains("invoice.py"), "{text}");
}

#[test]
fn simultaneous_unverified_runs_require_project_confirmation() {
    let mut db = CapyDb::in_memory(Path::new(":memory:")).unwrap();
    seed(
        &mut db,
        &[
            (200, "Codex", "Chat", "app:Codex", "Verify main.rs", None),
            (
                180,
                "Terminal",
                "zsh",
                "app:Terminal",
                "main.rs PASS alpha",
                None,
            ),
            (
                180,
                "Terminal",
                "zsh",
                "app:Terminal",
                "main.rs FAIL beta",
                None,
            ),
        ],
    );
    let reply = handle_jsonrpc_message(
        &db,
        &json!({
            "jsonrpc":"2.0","id":1,"method":"tools/call",
            "params":{"name":"resume_context","arguments":{"source_app":"Codex"}}
        }),
    )
    .unwrap();
    let data = &reply["result"]["structuredContent"];
    assert_eq!(data["status"], "ambiguous");
    assert_eq!(data["requires_confirmation"], true);
    assert_eq!(
        data["conflicts"],
        json!([{"file":"main.rs","session_ids":[2,3]}])
    );
    assert!(data.get("recommended_session").unwrap().is_null());
    for marker in ["alpha", "beta"] {
        assert!(!reply.to_string().contains(marker));
    }
}

#[test]
fn github_owner_and_repo_both_bound_topic_matches() {
    let mut db = CapyDb::in_memory(Path::new(":memory:")).unwrap();
    seed(
        &mut db,
        &[
            (
                300,
                "Safari",
                "PR",
                "url:github.com/beta/store",
                "shipping.js unrelated owner",
                Some("https://github.com/beta/store/pull/1"),
            ),
            (
                240,
                "Safari",
                "PR",
                "url:github.com/acme/tools",
                "shipping.js unrelated repo",
                Some("https://github.com/acme/tools/pull/2"),
            ),
            (
                180,
                "Safari",
                "PR",
                "url:github.com/acme/store",
                "shipping.js target",
                Some("https://github.com/acme/store/pull/3"),
            ),
            (
                120,
                "Terminal",
                "zsh",
                "ocr-project:tools",
                "shipping.js unrelated prompt",
                None,
            ),
        ],
    );
    let bundle = db
        .resume_from("Safari", "shipping.js", 1, 10, Local::now().timestamp())
        .unwrap();
    assert_eq!(bundle.primary_sessions[0].id, 3);
    assert!(!serde_json::to_string(&bundle)
        .unwrap()
        .contains("unrelated"));
    let topic = db
        .resume_context("shipping.js", 1, 10, Local::now().timestamp())
        .unwrap();
    assert_eq!(
        topic
            .primary_sessions
            .iter()
            .map(|r| r.id)
            .collect::<Vec<_>>(),
        vec![2, 4]
    );
    assert!(!serde_json::to_string(&topic)
        .unwrap()
        .contains("github.com/beta"));
}

#[test]
fn mixed_terminal_session_cannot_silently_pick_the_last_outcome() {
    let text = run(
        &[
            (200, "Codex", "Chat", "app:Codex", "Verify report.py", None),
            (
                170,
                "Terminal",
                "zsh",
                "app:Terminal",
                "report.py FAIL alpha\nreport.py PASS beta",
                None,
            ),
        ],
        json!({"source_app": "Codex"}),
    );
    assert!(
        text.contains("No result selected") && text.contains("Check #2"),
        "{text}"
    );
    assert!(!text.contains("alpha") && !text.contains("beta") && !text.contains("#2 #2"));
}

#[test]
fn correct_only_corroborated_ocr_filename_punctuation_and_keep_raw() {
    let mut db = CapyDb::in_memory(Path::new(":memory:")).unwrap();
    seed(
        &mut db,
        &[
            (
                300,
                "Claude",
                "Chat",
                "ocr-project:nova",
                "Verify invoice.ts",
                None,
            ),
            (
                270,
                "Terminal",
                "zsh",
                "ocr-project:nova",
                "invoice•ts FAIL",
                None,
            ),
            (
                240,
                "Terminal",
                "zsh",
                "ocr-project:nova",
                "invoice•ts unrelated",
                None,
            ),
            (
                210,
                "Terminal",
                "zsh",
                "ocr-project:nova",
                "invoices•ts PASS",
                None,
            ),
            (
                190,
                "Terminal",
                "zsh",
                "ocr-project:other",
                "invoice•ts PASS",
                None,
            ),
            (
                170,
                "Terminal",
                "zsh",
                "app:Terminal",
                "invoice•ts PASS",
                None,
            ),
            (
                150,
                "Messages",
                "Family",
                "chat:Messages:Family",
                "invoice•ts PASS",
                None,
            ),
        ],
    );
    let b = db
        .resume_from("Claude", "", 1, 10, Local::now().timestamp())
        .unwrap();
    assert_eq!(b.companion_sessions.len(), 1, "{b:?}");
    assert_eq!(b.companion_sessions[0].session_id, 2);
    assert_eq!(b.companion_sessions[0].excerpt, "invoice.ts FAIL");
    assert_eq!(
        db.read_session_detail(2).unwrap().unwrap().session.content,
        "invoice•ts FAIL"
    );
}

#[test]
fn literal_source_lookup_preserves_non_ascii_uppercase() {
    for topic in ["CAFÉ", "ПРОЕКТ", "ΣΧΕΔΙΟ", "İZMİR", "ÅNGSTRÖM"] {
        let text = run(
            &[(100, "Claude", "Chat", "app:Claude", topic, None)],
            json!({"source_app":"Claude","topic":topic}),
        );
        assert!(text.contains("[session_id=1]"), "{text}");
    }
}

#[test]
fn standalone_topic_beats_a_recent_partial_match_in_another_project() {
    let rows = [
        (
            240,
            "Claude",
            "Chat",
            "git:store",
            "Latest café report",
            None,
        ),
        (
            150,
            "Claude",
            "Chat",
            "git:lab",
            "Experimental caféine",
            None,
        ),
    ];
    let text = run(&rows, json!({"topic":"CAFÉ"}));
    assert!(
        text.contains("Latest café report") && !text.contains("Experimental"),
        "{text}"
    );
}
