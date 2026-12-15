//! Synthetic, isolated handoffs. Check the complete MCP payload, including metadata.
use capy::db::{CapyDb, NewSession};
use capy::mcp::handle_jsonrpc_message_as_client;
use chrono::Local;
use serde_json::{json, Value};
use std::path::Path;

fn history() -> CapyDb {
    CapyDb::in_memory(Path::new(":memory:")).unwrap()
}

fn row(age: i64, app: &str, title: &str, body: &str) -> NewSession {
    let start = Local::now().timestamp() - age;
    NewSession {
        source_type: "screen".into(),
        app_name: app.into(),
        app_bundle_id: format!("test.{app}"),
        window_title: Some(title.into()),
        url: None,
        context_anchor: None,
        content: body.into(),
        token_estimate: 15,
        started_at: start,
        ended_at: start + 60,
    }
}

fn thread(age: i64, name: &str, body: &str) -> NewSession {
    NewSession {
        url: Some(format!("https://chatgpt.com/c/{name}")),
        ..row(age, "Google Chrome", name, body)
    }
}

fn add(db: &mut CapyDb, r: NewSession) -> i64 {
    db.insert_session_with_frames(&r, &[]).unwrap()
}

fn request(db: &CapyDb, args: Value) -> Value {
    tool_call(db, "resume_context", args)
}

fn tool_call(db: &CapyDb, tool: &str, args: Value) -> Value {
    let input = json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
        "params":{"name":tool,"arguments":args}});
    let resp =
        handle_jsonrpc_message_as_client(db, &input, &Default::default(), Some("codex-mcp-client"))
            .unwrap();
    let result = resp["result"].clone();
    assert_eq!(result["isError"], false, "{resp}");
    result
}

fn abc() -> CapyDb {
    let mut db = history();
    add(
        &mut db,
        thread(
            1500,
            "A-database",
            "ALPHA 使用分库方案，订单表按月份进行数据分区",
        ),
    );
    add(
        &mut db,
        row(
            1020,
            "Feishu",
            "B 客户需求",
            "BRAVO 订单详情页增加导出按钮，客户要求本周五上线",
        ),
    );
    add(
        &mut db,
        thread(
            600,
            "C-access",
            "CHARLIE 权限隔离最终方案，按客户端独立授权，禁止共享凭证",
        ),
    );
    add(
        &mut db,
        row(65, "Codex", "Codex", "ECHO 按照刚才讨论的方案实现。"),
    );
    db
}

fn only_c(result: &Value) {
    let wire = result.to_string();
    for forbidden in [
        "ALPHA",
        "A-database",
        "BRAVO",
        "Feishu",
        "PRIVATE",
        "私人聊天",
        "family.example",
        "Messages",
        "ECHO",
        "DELTA",
        "D-crypto",
    ] {
        assert!(!wire.contains(forbidden), "unexpected {forbidden}: {wire}");
    }
    assert!(wire.contains("CHARLIE"), "{wire}");
}

#[test]
fn f01_interleaved_projects() {
    let db = abc();
    for args in [
        json!({}),
        json!({"app":"ChatGPT"}),
        json!({"app":"ChatGPT","topic":"权限隔离"}),
        json!({"topic":"权限隔离"}),
    ] {
        only_c(&request(&db, args));
    }
}

#[test]
fn f02_companions_obey_explicit_time_even_with_a_matching_file() {
    let mut db = history();
    add(
        &mut db,
        thread(
            600,
            "C-access",
            "CHARLIE Verify auth_policy.rs before merge",
        ),
    );
    add(
        &mut db,
        row(
            1020,
            "Terminal",
            "build",
            "BRAVO auth_policy.rs FAIL stale run",
        ),
    );
    only_c(&request(
        &db,
        json!({"time_range":"15m","window_minutes":30}),
    ));
}

#[test]
fn f03_private_before_and_after_focus() {
    for age in [740, 150] {
        let mut db = abc();
        add(
            &mut db,
            NewSession {
                url: Some("https://family.example".into()),
                context_anchor: Some("chat:Messages:PRIVATE".into()),
                ..row(
                    age,
                    "Messages",
                    "私人聊天",
                    "PRIVATE 家庭聚餐的餐厅订在了今天晚上七点半",
                )
            },
        );
        only_c(&request(&db, json!({})));
        assert!(request(&db, json!({"app":"Messages","topic":"家庭聚餐"}))
            .to_string()
            .contains("PRIVATE"));
    }
}

#[test]
fn f04_competing_threads_need_confirmation_before_reading() {
    let mut db = abc();
    add(
        &mut db,
        thread(
            485,
            "D-crypto",
            "DELTA 数据加密方案，启用客户端加密，后端不存明文数据",
        ),
    );
    for args in [json!({}), json!({"app":"ChatGPT","time_range":"15m"})] {
        let r = request(&db, args);
        assert_eq!(r["structuredContent"]["status"], "ambiguous", "{r}");
        assert_eq!(r["structuredContent"]["requires_confirmation"], true);
        assert!(r["structuredContent"]
            .get("truncated_session_ids")
            .is_none());
        assert!(!r.to_string().contains("stop history lookup"));
        assert_eq!(
            r["structuredContent"]["candidates"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        for bad in ["CHARLIE", "DELTA", "BRAVO", "https://", "ALPHA"] {
            assert!(!r.to_string().contains(bad), "{r}");
        }
    }
    only_c(&request(&db, json!({"app":"ChatGPT","topic":"权限隔离"})));
}

#[test]
fn f05_explicit_source_ignores_a_brief_switch() {
    let mut db = abc();
    let mut other = thread(85, "D-crypto", "DELTA 413 transient error");
    other.ended_at = other.started_at + 1;
    add(&mut db, other);
    only_c(&request(&db, json!({"app":"ChatGPT"})));
    assert!(request(&db, json!({"app":"ChatGPT","topic":"413"}))
        .to_string()
        .contains("DELTA"));
}

#[test]
fn f06_yesterday_is_not_recent() {
    let mut db = history();
    add(
        &mut db,
        thread(86400, "yesterday", "yesterday test contents"),
    );
    let r = request(&db, json!({"app":"ChatGPT","time_range":"15m"}));
    assert_eq!(r["structuredContent"]["status"], "not_found", "{r}");
    assert!(r["structuredContent"]
        .get("truncated_session_ids")
        .is_none());
    assert!(!r.to_string().contains("stop history lookup"));
}

#[test]
fn f07_only_implicit_time_widens() {
    let mut db = history();
    add(
        &mut db,
        thread(
            1200,
            "C-access",
            "CHARLIE 权限隔离最终方案，按客户端独立授权",
        ),
    );
    only_c(&request(&db, json!({})));
    assert!(request(&db, json!({"time_range":"15m"}))
        .to_string()
        .contains("No saved match"));
}

#[test]
fn f08_keep_final_decision_in_long_threads() {
    let mut db = history();
    add(
        &mut db,
        thread(
            300,
            "C-access",
            &format!(
                "旧提议共享授权 {} CHARLIE 最终确认独立授权",
                "草稿".repeat(1700)
            ),
        ),
    );
    only_c(&request(&db, json!({})));
}

#[test]
fn f09_same_file_in_other_project() {
    let mut db = history();
    for (project, entry) in [
        (
            "git:store",
            thread(
                90,
                "C-access",
                "CHARLIE Verify auth_policy.rs before shipping",
            ),
        ),
        (
            "git:store",
            row(
                210,
                "Terminal",
                "store",
                "auth_policy.rs FAIL actual output",
            ),
        ),
        (
            "git:other",
            row(
                300,
                "Terminal",
                "other",
                "BRAVO auth_policy.rs PASS unrelated",
            ),
        ),
    ] {
        add(
            &mut db,
            NewSession {
                context_anchor: Some(project.into()),
                ..entry
            },
        );
    }
    let r = request(&db, json!({}));
    only_c(&r);
    assert!(r.to_string().contains("FAIL"));
}

#[test]
fn f10_private_or_host_only_is_not_a_task() {
    let mut db = history();
    add(
        &mut db,
        row(90, "Codex", "Codex", "ECHO please implement the last task"),
    );
    add(
        &mut db,
        row(
            170,
            "Messages",
            "Family",
            "PRIVATE reservation details for tonight",
        ),
    );
    let r = request(&db, json!({}));
    assert!(!r.to_string().contains("PRIVATE"), "{r}");
    assert_eq!(r["structuredContent"]["status"], "not_found");
}

// The matrix is deterministic. Cases within a group share the same oracle,
// but vary the actual app, relation, or constraint being exercised.
#[test]
fn single_task_matrix() {
    let mut count = 0;
    for (app, title, body) in [
        (
            "ChatGPT",
            "Auth",
            "Independent grants for each connected client",
        ),
        ("Claude", "OCR", "按阅读顺序重新组织两栏识别结果"),
        (
            "Cursor",
            "tasks.rs — queue",
            "Retry expired leases after sixty seconds",
        ),
        (
            "Terminal",
            "cargo test",
            "upload.rs FAIL HTTP 413 at the 5MB boundary",
        ),
        ("Feishu", "商城产品组", "确认运费达到九十九元时免收运费"),
    ] {
        for (age, seconds, extra) in [
            (65, 3, ""),
            (480, 30, ""),
            (1250, 60, ""),
            (840, 200, "Long older draft. "),
        ] {
            let mut db = history();
            let mut focus = row(age, app, title, &format!("{}{body}", extra.repeat(160)));
            focus.ended_at = focus.started_at + seconds;
            add(&mut db, focus);
            add(
                &mut db,
                row(
                    64,
                    "Terminal",
                    "codex chat",
                    "ASKING_CLIENT must be excluded",
                ),
            );
            let result = request(&db, json!({}));
            assert_eq!(
                result["structuredContent"]["status"], "resolved",
                "{app}, {age}, {result}"
            );
            let wire = result.to_string();
            assert!(
                wire.contains(body) && !wire.contains("ASKING_CLIENT"),
                "{wire}"
            );
            count += 1;
        }
    }
    assert_eq!(count, 20);
    println!("Resolved single tasks: {count}/20");
}

#[test]
fn interleaved_matrix() {
    let mut count = 0;
    for noise in [
        row(
            370,
            "Messages",
            "家庭报销",
            "BRAVO check client_access.rs tonight",
        ),
        row(
            410,
            "Feishu",
            "搜索项目组",
            "BRAVO 客户希望搜索结果按作者分组展示",
        ),
        row(500, "Notes", "Ideas", "BRAVO unrelated planning meeting"),
        NewSession {
            context_anchor: Some("git:other".into()),
            ..row(410, "Terminal", "other", "BRAVO client_access.rs PASS")
        },
        NewSession {
            url: Some("https://web.whatsapp.com/".into()),
            ..row(
                180,
                "Safari",
                "Family",
                "BRAVO client_access.rs private chat",
            )
        },
    ] {
        for args in [
            json!({}),
            json!({"time_range":"15m"}),
            json!({"app":"ChatGPT"}),
            json!({"app":"ChatGPT","topic":"权限隔离"}),
            json!({"topic":"权限隔离"}),
        ] {
            let mut db = history();
            add(
                &mut db,
                NewSession {
                    context_anchor: Some("git:store".into()),
                    ..thread(80, "C-access", "CHARLIE 权限隔离 verify client_access.rs")
                },
            );
            add(&mut db, noise.clone());
            add(
                &mut db,
                NewSession {
                    context_anchor: Some("git:store".into()),
                    ..row(
                        250,
                        "Terminal",
                        "store",
                        "client_access.rs FAIL missing grant",
                    )
                },
            );
            let r = request(&db, args);
            only_c(&r);
            assert!(r.to_string().contains("missing grant"), "{r}");
            count += 1;
        }
    }
    assert_eq!(count, 25);
    println!("Resolved interleaved tasks: {count}/25");
}

#[test]
fn clarification_matrix() {
    let mut count = 0;
    for (app, base) in [
        ("Google Chrome", "https://chatgpt.com/c/"),
        ("Safari", "https://claude.ai/chat/"),
        ("ChatGPT", ""),
        ("Claude", ""),
        ("Cursor", ""),
    ] {
        for gap in [80, 200, 450] {
            let mut db = history();
            for (age, name) in [(100, "first"), (100 + gap, "second")] {
                add(
                    &mut db,
                    NewSession {
                        url: (!base.is_empty()).then(|| format!("{base}{name}")),
                        context_anchor: Some(format!("git:{name}")),
                        ..row(
                            age,
                            app,
                            name,
                            &format!("{name} Confidential proposal for review"),
                        )
                    },
                );
            }
            let r = request(&db, json!({}));
            assert_eq!(r["structuredContent"]["status"], "ambiguous", "{r}");
            for bad in ["Confidential", "git:", "https://", "first", "second"] {
                assert!(!r.to_string().contains(bad), "{r}");
            }
            count += 1;
        }
    }
    assert_eq!(count, 15);
    println!("Clarification before disclosure: {count}/15");
}

#[test]
fn no_match_matrix() {
    for (app, title, age, duration) in [
        ("Messages", "Family", 120, 60),
        ("微信", "爸妈", 120, 60),
        ("Feishu", "私人项目群", 120, 60),
        ("WeChat", "", 120, 60),
        ("Slack", "Direct Message", 120, 60),
        ("Codex", "Chat", 120, 60),
        ("iTerm2", "codex", 120, 60),
        ("Terminal", "switch", 90, 2),
        ("Notes", "old", 1900, 60),
        ("Notes", "yesterday", 86400, 60),
    ] {
        let mut db = history();
        let mut entry = row(age, app, title, "PRIVATE must not appear in any field");
        entry.ended_at = entry.started_at + duration;
        add(&mut db, entry);
        let r = request(&db, json!({}));
        assert!(!r.to_string().contains("PRIVATE"), "{r}");
        assert_eq!(r["structuredContent"]["status"], "not_found", "{r}");
    }
    println!("Correctly withheld: 10/10");
}

#[test]
fn time_boundary_matrix() {
    let now = 1_800_000_000;
    for (age, duration, range, keep) in [
        (900, 60, Some(900), true),
        (901, 60, Some(900), false),
        (960, 60, Some(900), false),
        (961, 60, Some(900), false),
        (1200, 60, None, true),
        (1800, 60, None, true),
        (1900, 60, None, false),
        (60, 2, Some(60), false),
        (60, 3, Some(60), true),
        (55, 10, Some(30), false),
    ] {
        let mut db = history();
        let mut entry = row(
            age,
            "Terminal",
            "build",
            "This record belongs to the requested build",
        );
        entry.started_at = now - age;
        entry.ended_at = entry.started_at + duration;
        add(&mut db, entry);
        let bundle = db.resume_recent_focus(range, 120, None, now).unwrap();
        assert_eq!(
            bundle.found, keep,
            "age {age} duration {duration} {range:?}"
        );
    }
    println!("Time boundary checks: 10/10");
}

#[test]
fn straddling_session_uses_only_the_in_range_frame() {
    use capy::bridge::OcrBox;
    use capy::db::{compress_ocr_boxes, NewFrame};
    let mut db = history();
    let entry = row(
        930,
        "Terminal",
        "output",
        "OLD_SHOULD_NEVER_ESCAPE and current results",
    );
    let frame = |offset, text: &str| NewFrame {
        captured_at: entry.started_at + offset,
        video_chunk_path: String::new(),
        frame_offset_ms: 0,
        ocr_boxes_zstd: Some(
            compress_ocr_boxes(&[OcrBox {
                text: text.into(),
                x: 0.,
                y: 0.,
                w: 0.4,
                h: 0.02,
                confidence: 1.,
            }])
            .unwrap(),
        ),
    };
    db.insert_session_with_frames(
        &entry,
        &[
            frame(0, "OLD_SHOULD_NEVER_ESCAPE"),
            frame(50, "NEW_PART available after cutoff"),
        ],
    )
    .unwrap();
    for args in [
        json!({"time_range":"15m"}),
        json!({"app":"Terminal","time_range":"15m"}),
    ] {
        let r = request(&db, args).to_string();
        assert!(r.contains("NEW_PART") && !r.contains("OLD_SHOULD"), "{r}");
    }
}

#[test]
fn missing_project_identity_does_not_turn_a_guess_into_evidence() {
    let mut db = history();
    let source = row(
        240,
        "Cursor",
        "upload.swift — media",
        "Retry handling updated in upload.swift",
    );
    add(
        &mut db,
        NewSession {
            context_anchor: Some("project:media".into()),
            ..source
        },
    );
    add(
        &mut db,
        row(
            1140,
            "Notes",
            "Offline repro",
            "UNVERIFIED Offline upload fails after two reconnects",
        ),
    );
    add(
        &mut db,
        row(
            1100,
            "Notes",
            "Offline repro",
            "UNVERIFIED Offline upload fails after three reconnects",
        ),
    );
    let wire = request(&db, json!({"app":"Cursor"})).to_string();
    assert!(!wire.contains("UNVERIFIED"), "{wire}");
    let mut db = history();
    add(
        &mut db,
        row(300, "Codex", "企业发票接口", "修复发票提交失败"),
    );
    add(
        &mut db,
        row(
            210,
            "Terminal",
            "billing ci",
            "UNVERIFIED Missing required field tax_id",
        ),
    );
    add(
        &mut db,
        row(
            190,
            "Terminal",
            "other ci",
            "UNVERIFIED Missing required field account_id",
        ),
    );
    add(
        &mut db,
        row(
            130,
            "Messages",
            "家人报销",
            "PRIVATE 个人门诊发票明天帮我拿一下",
        ),
    );
    let wire = request(&db, json!({"app":"Codex","topic":"发票"})).to_string();
    assert!(
        !wire.contains("UNVERIFIED") && !wire.contains("PRIVATE"),
        "{wire}"
    );
}

// Ages below are measured from the end of a visit, not its start.
fn visit(mut entry: NewSession, age: i64, seconds: i64) -> NewSession {
    entry.ended_at = Local::now().timestamp() - age;
    entry.started_at = entry.ended_at - seconds;
    entry
}

fn padded(text: &str, length: usize) -> String {
    "字".repeat(length - text.chars().count()) + text
}

fn discussion() -> NewSession {
    visit(
        thread(0, "A-database", &padded("ALPHA数据库设计", 1500)),
        180,
        300,
    )
}

fn article() -> NewSession {
    NewSession {
        url: Some("https://example.org/docs/cache".into()),
        ..visit(
            row(
                0,
                "Google Chrome",
                "Cache",
                &padded("BRAVO缓存技术文章", 1000),
            ),
            60,
            120,
        )
    }
}

fn confirmation() -> NewSession {
    visit(
        thread(
            0,
            "C-access",
            &padded("CHARLIE最终确定采用按客户端独立授权", 80),
        ),
        0,
        10,
    )
}

fn replay(rows: impl IntoIterator<Item = NewSession>) -> (CapyDb, i64) {
    let mut db = history();
    let mut last = 0;
    for entry in rows {
        last = add(&mut db, entry);
    }
    (db, last)
}

fn check_focus(db: &CapyDb, id: i64) {
    for args in [json!({}), json!({"time_range":"15m"})] {
        let result = request(db, args);
        assert_eq!(result["structuredContent"]["recommended_session"], id);
        assert_eq!(result["structuredContent"]["status"], "resolved");
        assert_eq!(result["structuredContent"]["requires_confirmation"], false);
        only_c(&result);
        assert!(!result.to_string().contains("example.org/docs/cache"));
    }
}

#[test]
fn f11_short_confirmation_after_a_dense_article() {
    for seconds in [3, 10, 14] {
        let (db, id) = replay([discussion(), article(), visit(confirmation(), 0, seconds)]);
        check_focus(&db, id);
    }
}

#[test]
fn f12_short_confirmation_after_long_discussion() {
    let (db, id) = replay([discussion(), confirmation()]);
    check_focus(&db, id);
}

#[test]
fn f13_split_thread_points_to_latest_excerpt() {
    let (db, id) = replay([
        visit(
            thread(0, "C-access", &padded("ALPHA早期提案共享授权", 1500)),
            15,
            300,
        ),
        confirmation(),
    ]);
    check_focus(&db, id);
    let r = request(&db, json!({}));
    assert_eq!(r["structuredContent"]["previous_session"], 1);
    assert!(r["structuredContent"].get("possible_hold").is_none());
    assert!(r["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("#1 (reference only)"));
    let narrowed = request(&db, json!({"time_range":"30s"}));
    assert!(narrowed["structuredContent"]
        .get("previous_session")
        .is_none());
}

#[test]
fn reused_titles_and_home_pages_do_not_authorize_history_links() {
    for url in [
        None,
        Some("https://chatgpt.com/"),
        Some("https://chatgpt.com/c/?id=1"),
    ] {
        let conversation = |text: &str| NewSession {
            url: url.map(str::to_owned),
            ..row(0, "ChatGPT", "ChatGPT", text)
        };
        let (db, id) = replay([
            visit(conversation("ALPHA previous conversation"), 50, 30),
            visit(conversation("CHARLIE revised grant policy"), 0, 10),
        ]);
        check_focus(&db, id);
        let r = request(&db, json!({}));
        assert!(r["structuredContent"].get("previous_session").is_none());
    }
}

#[test]
fn f14_brief_switch_does_not_displace_confirmation() {
    let (mut db, id) = replay([discussion(), article(), visit(confirmation(), 4, 10)]);
    add(
        &mut db,
        visit(row(0, "Notes", "scratch", &padded("DELTA", 1200)), 0, 2),
    );
    check_focus(&db, id);
}

#[test]
fn f15_waiting_in_caller_preserves_handoff() {
    let (mut db, id) = replay([discussion(), article(), visit(confirmation(), 30, 10)]);
    add(
        &mut db,
        visit(row(0, "Codex", "Codex", &padded("ECHO", 1500)), 0, 30),
    );
    check_focus(&db, id);
}

fn check_choice(result: &Value, ids: [i64; 2]) {
    let data = &result["structuredContent"];
    assert_eq!(data["status"], "ambiguous");
    assert_eq!(data["requires_confirmation"], true);
    assert!(data["recommended_session"].is_null());
    let choices = data["candidates"].as_array().unwrap();
    assert_eq!(choices.len(), 2);
    for id in ids {
        assert!(choices.iter().any(|s| s["session_id"] == id));
    }
    for bad in [
        "ALPHA", "BRAVO", "CHARLIE", "DELTA", "git:", "https://", "C-access", "D-crypto",
    ] {
        assert!(!result.to_string().contains(bad), "{bad}");
    }
}

#[test]
fn f16_short_decisions_in_two_projects_need_confirmation() {
    for seconds in [10, 14, 15, 60] {
        let (mut db, first) = replay([NewSession {
            context_anchor: Some("git:other".into()),
            ..visit(
                thread(0, "D-crypto", "DELTA最终确认采用独立的数据加密方案"),
                120,
                seconds,
            )
        }]);
        let last = add(
            &mut db,
            NewSession {
                context_anchor: Some("git:store".into()),
                ..confirmation()
            },
        );
        for args in [json!({}), json!({"app":"ChatGPT","time_range":"15m"})] {
            check_choice(&request(&db, args), [first, last]);
        }
        only_c(&request(
            &db,
            json!({"topic":"独立授权","time_range":"15m"}),
        ));
    }
}

#[test]
fn f17_private_last_window_does_not_change_focus() {
    let (mut db, id) = replay([discussion(), article(), visit(confirmation(), 20, 10)]);
    add(
        &mut db,
        visit(
            row(0, "Messages", "私人聊天", &padded("PRIVATE独立授权", 1400)),
            0,
            20,
        ),
    );
    check_focus(&db, id);
}

#[test]
fn f18_article_request_respects_topic() {
    let (db, _) = replay([discussion(), article(), confirmation()]);
    let r = request(&db, json!({"topic":"缓存技术文章","time_range":"15m"}));
    assert_eq!(r["structuredContent"]["recommended_session"], 2);
    let wire = r.to_string();
    assert!(wire.contains("BRAVO") && !wire.contains("CHARLIE") && !wire.contains("ALPHA"));
}

#[test]
fn f19_earlier_project_respects_explicit_selection() {
    let (db, _) = replay([discussion(), article(), confirmation()]);
    let r = request(
        &db,
        json!({"app":"ChatGPT","topic":"数据库设计","time_range":"15m"}),
    );
    assert_eq!(r["structuredContent"]["recommended_session"], 1);
    let wire = r.to_string();
    assert!(wire.contains("ALPHA") && !wire.contains("CHARLIE") && !wire.contains("BRAVO"));
}

#[test]
fn f20_withdrawal_supersedes_earlier_decision() {
    let (db, id) = replay([
        visit(
            thread(
                0,
                "C-access",
                &padded("ALPHA最终决定按客户端独立授权", 1400),
            ),
            50,
            120,
        ),
        visit(
            thread(0, "C-access", "CHARLIE撤回刚才的决定，暂停实施等待复核"),
            0,
            5,
        ),
    ]);
    check_focus(&db, id);
}

#[test]
fn dense_result_cannot_hide_a_pair_of_recent_competing_threads() {
    let (mut db, first) = replay([visit(
        thread(0, "D-crypto", "DELTA最终确认采用独立的数据加密方案"),
        100,
        10,
    )]);
    let last = add(&mut db, visit(confirmation(), 70, 10));
    add(&mut db, visit(article(), 0, 60));
    check_choice(&request(&db, json!({})), [first, last]);
    assert!(request(&db, json!({"topic":"缓存技术文章"}))
        .to_string()
        .contains("BRAVO"));
}

#[test]
fn caller_transition_can_favor_a_short_terminal_failure() {
    let (mut db, id) = replay([
        article(),
        visit(
            row(
                0,
                "Terminal",
                "test",
                &padded("CHARLIE upload failed 413", 80),
            ),
            30,
            10,
        ),
    ]);
    // Only the observed transition to this caller should change the ranking.
    let now = Local::now().timestamp();
    let focus = |db: &CapyDb| {
        db.resume_recent_focus(None, 10, Some("codex-mcp-client"), now + 1)
            .unwrap()
            .primary_sessions[0]
            .id
    };
    assert_ne!(focus(&db), id);
    add(
        &mut db,
        visit(row(0, "Codex", "Codex", "ECHO troubleshoot this"), 0, 30),
    );
    assert_eq!(focus(&db), id);
    check_focus(&db, id);
}

#[test]
fn sustained_conversations_require_a_choice_even_with_a_dense_article() {
    for duration in [15, 30, 60] {
        let (db, last) = replay([discussion(), article(), visit(confirmation(), 0, duration)]);
        check_choice(&request(&db, json!({})), [1, last]);
        only_c(&request(
            &db,
            json!({"app":"ChatGPT","topic":"独立授权","time_range":"15m"}),
        ));
    }
}

fn diagnostic() -> NewSession {
    NewSession {
        url: Some("https://example.org/upload".into()),
        ..visit(
            row(
                0,
                "Safari",
                "Upload",
                "ALPHA HTTP/2 413 uploading a 5 MB image",
            ),
            180,
            35,
        )
    }
}

#[test]
fn object_hint_selects_only_the_requested_source_in_all_six_orders() {
    let sources = [diagnostic(), article(), confirmation()];
    let kinds = ["error", "article", "decision"];
    let markers = ["ALPHA", "BRAVO", "CHARLIE"];
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let mut db = history();
        let mut ids = [0; 3];
        for (index, age) in order.into_iter().zip([135, 70, 5]) {
            ids[index] = add(&mut db, visit(sources[index].clone(), age, 20));
        }
        // In the control, all three questions are indistinguishable to
        // the server. Only one of the three can match its recommendation.
        let untyped = request(&db, json!({"time_range":"15m"}));
        let control = &untyped["structuredContent"]["recommended_session"];
        assert!(ids.iter().any(|id| control == id));
        for (i, kind) in kinds.iter().enumerate() {
            let result = request(&db, json!({"target_kind":kind,"time_range":"15m"}));
            assert_eq!(
                result["structuredContent"]["recommended_session"], ids[i],
                "{order:?} {kind} {result}"
            );
            let wire = result.to_string();
            for (j, marker) in markers.iter().enumerate() {
                assert_eq!(wire.contains(marker), i == j, "{order:?} {kind} {wire}");
            }
        }
    }
}

#[test]
fn a_missed_object_can_be_corrected_without_changing_scope() {
    let (db, latest) = replay([diagnostic(), article(), confirmation()]);
    for args in [
        json!({}),
        json!({"time_range":"15m","target_kind":"unknown"}),
    ] {
        assert_eq!(
            request(&db, args)["structuredContent"]["recommended_session"],
            latest
        );
    }
    let fixed = request(&db, json!({"target_kind":"error","time_range":"15m"}));
    assert!(fixed.to_string().contains("HTTP/2 413"));
    assert!(!fixed.to_string().contains("CHARLIE"));
    for selector in [
        json!({"app":"ChatGPT","target_kind":"article"}),
        json!({"topic":"独立授权","target_kind":"error"}),
    ] {
        assert_eq!(
            request(&db, selector)["structuredContent"]["recommended_session"],
            latest
        );
    }
}

#[test]
fn type_hint_cannot_expand_access_time_or_restore_a_draft() {
    let (db, _) = replay([
        visit(diagnostic(), 1200, 20),
        visit(confirmation(), 180, 20),
        visit(
            thread(
                0,
                "C-access",
                "This change needs more review before proceeding.",
            ),
            120,
            20,
        ),
        visit(
            row(0, "WeChat", "家庭群", "PRIVATE 上传失败 HTTP 503，已确认"),
            70,
            20,
        ),
        visit(
            row(0, "Terminal", "codex chat", "HOST error: unauthorized"),
            45,
            20,
        ),
        visit(
            row(0, "Terminal", "tiny", "SHORT error: missing file"),
            39,
            2,
        ),
        NewSession {
            url: Some("https://example.org/cart".into()),
            ..visit(
                row(0, "Safari", "Store", "Order total 413 USD. HTTP 200 OK."),
                5,
                20,
            )
        },
    ]);
    for kind in ["decision", "article", "error"] {
        let result = request(&db, json!({"target_kind":kind}));
        assert_eq!(
            result["structuredContent"]["status"], "not_found",
            "{result}"
        );
        for marker in [
            "ALPHA",
            "CHARLIE",
            "PRIVATE",
            "HOST",
            "SHORT",
            "example.org",
        ] {
            assert!(!result.to_string().contains(marker));
        }
    }
}

#[test]
fn matching_kind_still_requires_clarification_for_competing_diagnostics() {
    let mut db = history();
    let a = add(&mut db, visit(diagnostic(), 70, 20));
    let b = add(
        &mut db,
        visit(
            row(0, "Terminal", "build", "DELTA error: compilation failed"),
            5,
            20,
        ),
    );
    check_choice(&request(&db, json!({"target_kind":"error"})), [a, b]);
}

#[test]
fn a_decision_hint_keeps_the_latest_withdrawal() {
    let (db, id) = replay([
        visit(confirmation(), 80, 20),
        visit(
            thread(0, "C-access", "撤回前一条，暂缓执行，等复核。"),
            5,
            10,
        ),
    ]);
    let r = request(&db, json!({"target_kind":"decision"}));
    assert_eq!(r["structuredContent"]["recommended_session"], id);
    assert!(r.to_string().contains("撤回"));
    assert!(!r.to_string().contains("CHARLIE"));
}

#[test]
fn two_recent_articles_require_a_choice_without_body_or_url() {
    let mut db = history();
    let first = add(&mut db, visit(article(), 65, 20));
    let second = add(
        &mut db,
        visit(
            NewSession {
                url: Some("https://example.org/posts/jobs".into()),
                ..row(
                    0,
                    "Safari",
                    "工程博客",
                    "DELTA scheduling independent workers in a queue",
                )
            },
            5,
            20,
        ),
    );
    check_choice(
        &request(&db, json!({"target_kind":"article"})),
        [first, second],
    );
}

#[test]
fn object_signals_distinguish_evidence_from_mentions() {
    let cases = [
        ("error", "Terminal", "Traceback (most recent call last): ValueError: unknown job ID", true),
        ("decision", "Claude", "Agreed to release to internal users before opening the beta.", true),
        ("article", "Safari", "6 min read. Backpressure in a bounded worker queue.", true),
        ("error", "Terminal", "All 48 cases passed. No error detected.", false),
        ("decision", "ChatGPT", "FINAL separate grants per client.", true),
        ("article", "Safari", "By J. Lee. When many producers share one slow consumer, memory consumption grows. Here is how bounded queues prevent this.", true),
        ("article", "Safari", "Home | Search | Blog | Contact | Pricing", false),
        ("error", "Safari", "Article: How to understand an HTTP 500 response.", false),
        ("error", "Terminal", "测试通过，未发现异常。总共 15 个用例。", false),
        ("error", "Safari", "HTTP 502 Bad Gateway for the upload endpoint", true),
    ];
    for (kind, app, body, expected) in cases {
        let mut sample = row(80, app, "Sample", body);
        if app == "Safari" {
            sample.url = Some("https://example.org/page".into());
        }
        let (db, id) = replay([sample]);
        let r = request(&db, json!({"target_kind":kind,"time_range":"15m"}));
        let data = &r["structuredContent"];
        if expected {
            assert_eq!(data["recommended_session"], id, "{body}");
        } else {
            assert_eq!(data["status"], "not_found", "{body}");
            assert!(!r.to_string().contains(body));
        }
    }
}

#[test]
fn work_chat_uses_room_identity_without_a_literal_keyword() {
    let mut db = history();
    let room = |age, title: &str, text: &str| NewSession {
        context_anchor: Some(format!("chat:WeChat:{title}")),
        ..visit(row(0, "WeChat", title, text), age, 20)
    };
    let a = add(
        &mut db,
        room(420, "星河运营群", "ALPHA明天起提前半小时开放预约"),
    );
    add(
        &mut db,
        room(52, "家庭群", "PRIVATE家里明早也要提前预约门票"),
    );
    add(
        &mut db,
        visit(
            row(0, "Notes", "工作群", "DELTA这里仅引用了群名，不是实际聊天"),
            3,
            20,
        ),
    );
    for args in [json!({"target_kind":"work_chat"}), json!({"app":"微信"})] {
        let r = request(&db, args);
        assert_eq!(r["structuredContent"]["recommended_session"], a);
        assert!(r.to_string().contains("ALPHA"));
        assert!(!r.to_string().contains("PRIVATE"));
        assert!(!r.to_string().contains("DELTA"));
    }
    let b = add(
        &mut db,
        room(100, "北风工程组", "BRAVO周三需要重新调整预约时段"),
    );
    for args in [json!({"target_kind":"work_chat"}), json!({"app":"WeChat"})] {
        let r = request(&db, args);
        check_choice(&r, [a, b]);
        assert!(!r.to_string().contains("PRIVATE"));
    }
    let selected = request(&db, json!({"app":"微信","topic":"星河"}));
    assert_eq!(selected["structuredContent"]["recommended_session"], a);
    assert!(!selected.to_string().contains("BRAVO"));
}

#[test]
fn work_chat_does_not_fall_back_to_private_or_out_of_range_records() {
    let (db, _) = replay([
        row(
            1100,
            "Feishu",
            "星河产品组",
            "ALPHA本周计划修改商品标题和说明",
        ),
        row(90, "WeChat", "家人群", "PRIVATE今天收到快递后请及时通知我"),
    ]);
    for args in [
        json!({"target_kind":"work_chat","time_range":"15m"}),
        json!({"app":"WeChat"}),
    ] {
        let r = request(&db, args);
        assert_eq!(r["structuredContent"]["status"], "not_found");
        assert!(!r.to_string().contains("PRIVATE"));
        assert!(!r.to_string().contains("ALPHA"));
    }
}

#[test]
fn exact_repository_anchor_precedes_prefix_but_distinct_threads_still_compete() {
    let mut db = history();
    let repo = |age, project: &str, title: &str, text: &str| NewSession {
        context_anchor: Some(format!("git:{project}")),
        ..visit(thread(0, title, text), age, 25)
    };
    let a = add(
        &mut db,
        repo(
            220,
            "iris",
            "core",
            "ALPHA iris job.py approved budget is 41 seconds",
        ),
    );
    add(
        &mut db,
        repo(
            80,
            "iris-api",
            "api",
            "BRAVO iris-api job.py approved budget is 22 seconds",
        ),
    );
    for args in [
        json!({"topic":"iris"}),
        json!({"app":"ChatGPT","topic":"IRIS"}),
    ] {
        let r = request(&db, args);
        assert_eq!(r["structuredContent"]["recommended_session"], a);
        assert!(!r.to_string().contains("BRAVO"));
        assert!(!r.to_string().contains("iris-api"));
    }
    for sort in ["recent", "relevance"] {
        let hits = tool_call(
            &db,
            "query_sessions",
            json!({"query":"iris","sort":sort,"limit":1}),
        )
        .to_string();
        assert!(hits.contains("ALPHA") && !hits.contains("BRAVO"), "{hits}");
    }
    let b = add(
        &mut db,
        repo(
            5,
            "iris",
            "other",
            "DELTA iris job.py should finish within 13 seconds",
        ),
    );
    check_choice(&request(&db, json!({"topic":"iris"})), [a, b]);
}

#[test]
fn localized_chat_names_apply_to_search_timeline_and_handoff() {
    for (app, alias) in [
        ("Feishu", "飞书"),
        ("飞书", "Feishu"),
        ("WeChat", "微信"),
        ("微信", "WeChat"),
    ] {
        let (db, _) = replay([
            row(180, app, "数据研发组", "ALPHA 审阅计划安排在周五上午九点"),
            row(
                80,
                &format!("{app}Extra"),
                "数据研发组",
                "BRAVO 审阅计划安排在周三下午四点",
            ),
        ]);
        for (tool, args) in [
            ("query_sessions", json!({"app":alias,"query":"审阅"})),
            ("query_sessions", json!({"app":alias,"query":"审阅计划"})),
            ("query_sessions", json!({"app":alias,"time_range":"15m"})),
            ("resume_context", json!({"app":alias,"topic":"审阅计划"})),
        ] {
            let wire = tool_call(&db, tool, args).to_string();
            assert!(
                wire.contains("ALPHA") && !wire.contains("BRAVO"),
                "{app} {tool} {wire}"
            );
        }
    }
}

#[test]
fn corrections_do_not_prefetch_sibling_articles_with_a_shared_suffix() {
    let mut db = history();
    for (topic, tag, age) in [("基础版本", "ALPHA", 174), ("专业版本", "BRAVO", 72)] {
        add(
            &mut db,
            NewSession {
                url: Some(format!("https://example.org/pages/{tag}")),
                ..row(
                    age,
                    "Safari",
                    topic,
                    &format!("评测文章，{topic}可用的存储空间见表 {tag}。"),
                )
            },
        );
    }
    for (topic, keep, omit) in [
        ("基础版本", "ALPHA", "BRAVO"),
        ("专业版本", "BRAVO", "ALPHA"),
    ] {
        for (tool, args) in [
            ("resume_context", json!({"topic":topic})),
            ("query_sessions", json!({"query":topic})),
        ] {
            let wire = tool_call(&db, tool, args).to_string();
            assert!(wire.contains(keep) && !wire.contains(omit), "{wire}");
        }
    }
}

#[test]
fn latest_hold_omits_the_superseded_proposal_even_as_a_reference() {
    for update in [
        "先搁置，等新一轮容量评估再动。",
        "撤回刚才的方案，等运维完成压测。",
        "Put the release on hold until Monday.",
    ] {
        let (db, id) = replay([
            visit(
                thread(
                    0,
                    "jobs",
                    "ALPHA confirmed decision: run the job every hour",
                ),
                110,
                40,
            ),
            visit(thread(0, "jobs", update), 5, 7),
        ]);
        for args in [
            json!({}),
            json!({"app":"ChatGPT"}),
            json!({"target_kind":"decision"}),
        ] {
            let r = request(&db, args);
            assert_eq!(r["structuredContent"]["recommended_session"], id);
            assert!(
                r["structuredContent"].get("previous_session").is_none(),
                "{r}"
            );
            assert!(!r.to_string().contains("reference only"));
            assert_eq!(r["structuredContent"]["possible_hold"], true);
            assert!(r.to_string().contains("Do not retrieve previous terms"));
            assert!(!r.to_string().contains("essential missing detail"));
            assert!(r.to_string().contains(update));
            assert!(!r.to_string().contains("ALPHA"));
        }
    }
}

#[test]
fn resume_reports_actual_excerpt_limits_independently_of_captured_markers() {
    for (args, limit) in [(json!({}), 1200), (json!({"app":"ChatGPT"}), 2400)] {
        for clipped in [false, true] {
            let mut db = history();
            let prefix = "...(truncated)...\n";
            let body = format!(
                "{prefix}{}",
                "字".repeat(limit - prefix.len() + usize::from(clipped))
            );
            let id = add(&mut db, thread(130, "unicode", &body));
            let r = request(&db, args.clone());
            let data = &r["structuredContent"];
            assert_eq!(data["status"], "resolved", "{r}");
            assert_eq!(
                data["truncated_session_ids"],
                if clipped { json!([id]) } else { json!([]) }
            );
            let text = r["content"][0]["text"].as_str().unwrap();
            assert_eq!(text.contains("Excerpt limit applied"), clipped);
            assert_eq!(text.contains("No primary text cut"), !clipped);
            assert!(text.contains("stop history lookup"));
        }
    }
}

#[test]
fn only_report_clipped_ids_for_multiple_primary_records() {
    let mut db = history();
    let old = add(&mut db, thread(260, "policy", &"旧".repeat(2600)));
    let latest = add(
        &mut db,
        thread(120, "policy", "最终确认按客户端授权，今天开始执行。"),
    );
    let r = request(&db, json!({"app":"ChatGPT","time_range":"15m"}));
    let data = &r["structuredContent"];
    assert_eq!(data["recommended_session"], latest, "{r}");
    assert_eq!(data["truncated_session_ids"], json!([old]), "{r}");
}
