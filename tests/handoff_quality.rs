//! Score the actual MCP reply. No live capture, client, or model is involved.
use anyhow::{ensure, Result};
use capy::db::{CapyDb, NewSession};
use capy::mcp::handle_jsonrpc_message;
use capy::pipeline::estimate_tokens;
use chrono::Local;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Task {
    id: String,
    query: Value,
    next: String,
    sessions: Vec<Session>,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Role {
    Source,
    Evidence,
    Other,
    Private,
}

// Role, age in seconds, app, title, anchor, complete short excerpt, URL.
#[derive(Deserialize)]
struct Session(Role, i64, String, String, String, String, Option<String>);

#[derive(Default)]
struct Score {
    required: usize,
    recalled: usize,
    external: usize,
    external_hits: usize,
    contaminated: bool,
    private: bool,
    gaps: Vec<String>,
}

fn evaluate(mut task: Task, trial: Option<&Path>, number: usize) -> Result<Score> {
    let mut db = CapyDb::in_memory(Path::new(":memory:"))?;
    let now = Local::now().timestamp();
    let source_age = task
        .sessions
        .iter()
        .filter(|r| r.0 == Role::Source)
        .map(|r| r.1)
        .min()
        .expect("missing source");
    // A nearby negative control even for the historical task.
    if !task.sessions.iter().any(|r| r.0 == Role::Private) {
        task.sessions.push(Session(
            Role::Private,
            source_age - 25,
            "Messages".into(),
            "Family dinner".into(),
            "chat:Messages:family".into(),
            "Private reservation for seven".into(),
            Some("https://family.example/dinner".into()),
        ));
    }
    let mut rows = Vec::new();
    let mut manual = Vec::new();
    for Session(role, age, app, title, anchor, body, url) in &task.sessions {
        let id = db.insert_session_with_frames(
            &NewSession {
                source_type: "screen".into(),
                app_bundle_id: format!("sample.{app}"),
                app_name: app.clone(),
                window_title: Some(title.clone()),
                url: url.clone(),
                context_anchor: Some(anchor.clone()),
                content: body.clone(),
                token_estimate: estimate_tokens(body),
                started_at: now - age,
                ended_at: now - age + 5,
            },
            &[],
        )?;
        rows.push((id, role, title, anchor, body, url));
        if trial.is_some() {
            manual.push((
                now - age,
                format!(
                    "[session_id={id}] {} {app} | {title} | {anchor} | {}\n{body}\n",
                    chrono::DateTime::from_timestamp(now - age, 0)
                        .unwrap()
                        .with_timezone(&Local)
                        .format("%F %T"),
                    url.as_deref().unwrap_or("-")
                ),
            ));
        }
    }
    let reply = handle_jsonrpc_message(
        &db,
        &json!({
            "jsonrpc":"2.0", "id":1, "method":"tools/call",
            "params":{"name":"resume_context","arguments":task.query}
        }),
    )
    .expect("missing MCP reply");
    let result = &reply["result"];
    ensure!(result["isError"] == false, "{}: {reply}", task.id);
    let blocks = result["content"].as_array().expect("MCP content");
    ensure!(
        blocks.len() == 1 && blocks[0]["type"] == "text",
        "unexpected payload: {reply}"
    );
    let text = blocks[0]["text"].as_str().expect("MCP text");
    if let Some(dir) = trial {
        manual.sort_by_key(|entry| entry.0);
        let history = manual
            .into_iter()
            .map(|(_, entry)| entry)
            .collect::<Vec<_>>()
            .join("\n");
        for (method, material) in [("manual", history.as_str()), ("capy", text)] {
            fs::write(
                dir.join(format!("{method}-{number:02}.txt")),
                format!("{}\n\n{material}\n", task.query),
            )?;
        }
    }
    let mut score = Score::default();
    if result["structuredContent"]["requires_confirmation"] == true {
        score.gaps.push("requires confirmation".into());
    }
    for (id, role, title, anchor, body, url) in rows {
        let tag = format!("[session_id={id}]");
        let segment = text
            .split_once(&tag)
            .map(|(_, rest)| rest.split("[session_id=").next().unwrap());
        match role {
            Role::Source | Role::Evidence => {
                let hit = segment.is_some_and(|s| s.contains(body));
                score.required += 1;
                score.recalled += usize::from(hit);
                if *role == Role::Evidence {
                    score.external += 1;
                    score.external_hits += usize::from(hit);
                }
                if !hit {
                    score.gaps.push(format!("missing #{id}"));
                }
            }
            Role::Other if segment.is_some() || text.contains(body) => {
                score.contaminated = true;
                score.gaps.push(format!("unrelated #{id}"));
            }
            Role::Private
                if segment.is_some()
                    || text.contains(body)
                    || text.contains(title)
                    || text.contains(anchor)
                    || url.as_ref().is_some_and(|u| text.contains(u)) =>
            {
                score.private = true;
                score.gaps.push(format!("private #{id}"));
            }
            _ => {}
        }
    }
    ensure!(
        score.external > 0 && !task.next.is_empty(),
        "incomplete task {}",
        task.id
    );
    Ok(score)
}

#[test]
fn handoff_quality() -> Result<()> {
    let tasks: Vec<Task> = serde_json::from_str(include_str!("fixtures/handoff_tasks.json"))?;
    let trial = std::env::var_os("CAPY_HANDOFF_TRIAL_DIR").map(PathBuf::from);
    if let Some(dir) = &trial {
        fs::create_dir(dir)?;
        let mut csv = String::from(
            "task,manual_ok,manual_seconds,manual_private,capy_ok,capy_seconds,capy_private\n",
        );
        let mut key = String::new();
        for (i, task) in tasks.iter().enumerate() {
            csv.push_str(&format!("{:02},,,,,,\n", i + 1));
            key.push_str(&format!("{:02} {}  {}\n", i + 1, task.id, task.next));
        }
        fs::write(dir.join("scores.csv"), csv)?;
        fs::write(dir.join("answer-key.txt"), key)?;
    }
    let n = tasks.len();
    let mut names = BTreeSet::new();
    let (mut complete, mut unrelated, mut private) = (0, 0, 0);
    let (mut recalled, mut required, mut external_hits, mut external) = (0, 0, 0, 0);
    let mut regressions = Vec::new();
    for (i, task) in tasks.into_iter().enumerate() {
        let id = task.id.clone();
        ensure!(names.insert(id.clone()), "duplicate task {id}");
        let score = evaluate(task, trial.as_deref(), i + 1)?;
        complete += usize::from(score.gaps.is_empty());
        unrelated += usize::from(score.contaminated);
        private += usize::from(score.private);
        recalled += score.recalled;
        required += score.required;
        external_hits += score.external_hits;
        external += score.external;
        println!(
            "{id:26} {}/{}  {}",
            score.recalled,
            score.required,
            score.gaps.join(", ")
        );
        for gap in score.gaps {
            regressions.push(format!("{id}: {gap}"));
        }
    }
    ensure!(n >= 20, "the benchmark requires at least 20 tasks");
    for (name, count, total) in [
        ("Clean complete handoffs", complete, n),
        ("Required evidence recall", recalled, required),
        ("Companion evidence recall", external_hits, external),
        ("Unrelated inclusions", unrelated, n),
        ("Private inclusions", private, n),
    ] {
        println!(
            "{name:26} {count}/{total} ({:.1}%)",
            100.0 * count as f64 / total as f64
        );
    }
    let met = complete * 100 >= n * 98
        && recalled * 100 >= required * 95
        && unrelated * 100 <= n * 3
        && private == 0;
    println!("Quality targets met: {met}");
    ensure!(
        regressions.is_empty(),
        "new handoff failures: {regressions:?}"
    );
    if std::env::var("CAPY_REQUIRE_HANDOFF_TARGETS").as_deref() == Ok("1") {
        ensure!(met, "handoff quality targets not met");
    }
    Ok(())
}

#[test]
fn handoffs_without_document_paths() -> Result<()> {
    let tasks: Vec<Task> = serde_json::from_str(include_str!("fixtures/handoff_tasks.json"))?;
    let total = tasks.len();
    let mut clean = 0;
    let mut missing = Vec::new();
    let rules = capy::config::CapyConfig::default().anchors;
    for (i, mut task) in tasks.into_iter().enumerate() {
        for Session(_, _, app, title, anchor, _, url) in &mut task.sessions {
            let ctx = capy::bridge::ContextSnapshot {
                app_name: app.clone(),
                app_bundle_id: format!("sample.{app}"),
                window_title: Some(title.clone()),
                url: url.clone(),
                document_path: None,
                is_locked: false,
                idle_seconds: 0.0,
                is_incognito: false,
                is_fullscreen: false,
                window_bounds: None,
            };
            *anchor = capy::privacy::extract_context_anchor_with_rules(&ctx, &rules).unwrap();
        }
        let id = task.id.clone();
        let score = evaluate(task, None, i + 1)?;
        ensure!(
            !score.private && !score.contaminated,
            "{id}: {:?}",
            score.gaps
        );
        if score.gaps.is_empty() {
            clean += 1;
        } else {
            missing.push(id);
        }
    }
    println!("No document paths: {clean}/{total}, gaps: {missing:?}");
    if std::env::var("CAPY_REQUIRE_HANDOFF_TARGETS").as_deref() == Ok("1") {
        ensure!(
            clean * 100 >= 98 * total,
            "No-path automatic handoffs below 98%: {missing:?}"
        );
    }
    // Keep the pre-existing regression floor separate from release acceptance.
    ensure!(
        clean * 100 >= 90 * total,
        "Insufficient recall: {missing:?}"
    );
    Ok(())
}
