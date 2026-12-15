use capy::db::{CapyDb, NewSession};
use capy::mcp::handle_jsonrpc_message;
use chrono::Local;
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::process::Command;

#[test]
fn first_run_preview_is_read_only_and_preserves_existing_config() {
    let home = std::env::temp_dir().join(format!(
        "capy-setup-{}-{}",
        std::process::id(),
        Local::now().timestamp_nanos_opt().unwrap()
    ));
    let run = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_capy"))
            .env("HOME", &home)
            .env_remove("CAPY_CONFIG_PATH")
            .env_remove("CAPY_DATA_DIR")
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output);
        String::from_utf8(output.stdout).unwrap()
    };
    assert!(!run(&["--help"]).contains("demo"));
    for args in [&["setup", "--preview"][..], &["setup"]] {
        let preview = run(args);
        assert!(!preview.contains("shipping.js"));
        assert!(preview.contains("Preview only") && preview.contains("7 days"));
    }
    let inv: Value = serde_json::from_str(&run(&["privacy", "inventory", "--json"])).unwrap();
    assert_eq!(inv["inventory"]["sessions"], 0);
    assert_eq!(inv["inventory"]["range"], Value::Null);
    run(&["agents", "--json"]);
    run(&["resume", "--from", "Claude"]);
    run(&["search", "never-saved", "--json"]);
    run(&["timeline", "--json"]);
    for args in [&["status", "--json"][..], &["config", "show", "--json"]] {
        let config: Value = serde_json::from_str(&run(args)).unwrap();
        assert_eq!(config["capture_mode"], "full");
        assert_eq!(config["save_images"], true);
    }
    assert!(run(&["setup", "--preview"]).contains("7 days"));
    assert!(!home.exists());
    let config = home.join(".config/capy/config.toml");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    let old = "retention_days = 13\n[mcp]\ninclude_screenshots = true\n";
    fs::write(&config, old).unwrap();
    let preview = run(&["setup", "--preview"]);
    assert!(preview.contains("13 days") && preview.contains("on explicit request"));
    assert_eq!(fs::read_to_string(config).unwrap(), old);
    assert!(!home.join(".local").exists());
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn source_selection_and_companion_filtering_work_across_clients() {
    let now = Local::now().timestamp();
    let mut db = CapyDb::in_memory(Path::new(":memory:")).unwrap();
    for (offset, app, title, url, content) in [
        (
            600,
            "Safari",
            "Order tracking",
            Some("https://claude.ai/chat/1"),
            "web task",
        ),
        (
            400,
            "iTerm2",
            "Claude Code — Store",
            None,
            "改好 shipping.js 后验证包邮边界",
        ),
        (350, "Terminal", "tests", None, "shipping.js failed at 50"),
        (
            345,
            "Messages",
            "Dinner",
            Some("https://private.example"),
            "irrelevant",
        ),
        (320, "Claude", "Gardening", None, "order seeds"),
        (290, "Claude", "Journal", None, "other topic"),
        (
            230,
            "Safari",
            "Fake link",
            Some("https://claude.ai.evil.example/chat/2"),
            "ignore",
        ),
        (
            200,
            "ChatGPT",
            "Codex question",
            None,
            "continue from Claude Code",
        ),
    ] {
        db.insert_session_with_frames(
            &NewSession {
                source_type: "screen".into(),
                app_bundle_id: format!("example.{app}"),
                app_name: app.into(),
                window_title: Some(title.into()),
                url: url.map(String::from),
                context_anchor: Some(format!("app:{app}")),
                content: content.into(),
                token_estimate: 10,
                started_at: now - offset,
                ended_at: now - offset + 5,
            },
            &[],
        )
        .unwrap();
    }
    let query = |args: Value| {
        let result = handle_jsonrpc_message(&db,&json!({"id":1,"jsonrpc":"2.0","method":"tools/call","params":{"name":"resume_context","arguments":args}})).unwrap();
        result["result"].clone()
    };
    let handoff = query(json!({"source_app":"claude-code"})).to_string();
    assert!(handoff.contains("包邮") && handoff.contains("failed at 50"));
    for noise in [
        "Dinner",
        "private.example",
        "Messages",
        "other topic",
        "Codex question",
        "app:Messages",
    ] {
        assert!(!handoff.contains(noise), "{handoff}");
    }
    let latest = query(json!({"source_app":"Claude"})).to_string();
    assert!(
        latest.contains("other topic")
            && !latest.contains("order seeds")
            && !latest.contains("ignore")
    );
    assert!(query(json!({"source_app":"Claude","topic":"tracking"}))
        .to_string()
        .contains("web task"));
    assert!(query(json!({"source_app":"Cursor","topic":"shipping"}))
        .to_string()
        .contains("No saved match"));
    // Parameterless resume_context({}) now returns recent focus instead of erroring.
    assert_eq!(query(json!({}))["isError"], false);
    for args in [
        json!({"topic":" "}),
        json!({"source_app":false,"topic":"shipping"}),
    ] {
        assert_eq!(query(args)["isError"], true);
    }
    let generic = query(json!({"topic":"包邮"})).to_string();
    assert!(generic.contains("failed at 50") && !generic.contains("private.example"));
}

#[test]
fn resume_handles_sentence_punctuation_and_conflicting_projects() {
    let now = Local::now().timestamp();
    let mut db = CapyDb::in_memory(Path::new(":memory:")).unwrap();
    for (age, app, anchor, text) in [
        (
            200,
            "Claude",
            "project:store",
            "Test shipping.js. Review billing.js too.",
        ),
        (160, "Terminal", "app:terminal", "shipping.js FAIL for $50"),
        (
            120,
            "Terminal",
            "project:sandbox",
            "billing.js PASS in another repo",
        ),
        (80, "Safari", "project:store", "Store test results"),
    ] {
        db.insert_session_with_frames(
            &NewSession {
                source_type: "screen".into(),
                app_bundle_id: format!("sample.{app}"),
                app_name: app.into(),
                window_title: Some(app.into()),
                url: None,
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
    let bundle = db.resume_from("Claude", "", 1, 10, now).unwrap();
    let excerpts: Vec<_> = bundle
        .companion_sessions
        .iter()
        .map(|s| s.excerpt.as_str())
        .collect();
    assert_eq!(excerpts, ["shipping.js FAIL for $50", "Store test results"]);
}

struct Sandbox(std::path::PathBuf);
impl Sandbox {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "capy-{tag}-{}-{}",
            std::process::id(),
            Local::now().timestamp_nanos_opt().unwrap()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_capy"));
        c.env("HOME", &self.0)
            .env("CAPY_DB_KEY", "ba".repeat(32))
            .arg("--config")
            .arg(self.0.join("config.toml"))
            .arg("--data-dir")
            .arg(self.0.join("data"))
            .args(args);
        c
    }
    fn run(&self, args: &[&str]) -> String {
        let output = self.command(args).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    }
}
impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn cli_omits_removed_unlock_grant_and_revoke_commands() {
    let s = Sandbox::new("removed-cmds");
    for removed in [
        &["unlock"][..],
        &["unlock", "--check"],
        &["grant", "codex"],
        &["revoke", "codex"],
    ] {
        assert!(
            !s.command(removed).output().unwrap().status.success(),
            "expected `{removed:?}` to be rejected"
        );
    }
    assert!(!s.0.join("data").exists());
}

#[test]
fn privacy_distinguishes_configured_assistants_from_paused_access() {
    let s = Sandbox::new("privacy-access");
    let preview = s.run(&["privacy"]);
    assert!(preview.contains("none configured"));
    let (status, actions) = preview.split_once("Optional actions").unwrap();
    assert!(!status.contains("capy privacy inventory"));
    let (actions, checks) = actions.split_once("Read-only commands").unwrap();
    assert!(actions.contains("capy privacy pause") && actions.contains("capy start"));
    assert!(checks.contains("capy privacy inventory"));
    assert!(checks.contains("capy clean --last 15m --dry-run"));
    assert!(!s.0.join("data").exists());

    let capyd_bin = Path::new(env!("CARGO_BIN_EXE_capyd"));
    capy::init::configure_mcp_clients(
        &s.0,
        capyd_bin,
        Some(&s.0.join("config.toml")),
        Some(&s.0.join("data")),
        &["codex".to_string()],
        &[],
        false,
    )
    .unwrap();
    let paused = s.run(&["privacy", "pause"]);
    assert!(paused.contains("Paused for this history") && paused.contains("Codex"));
    assert!(paused.contains("capy privacy resume") && !paused.contains("capy privacy pause"));
    let report = s.run(&["privacy", "inventory"]);
    assert!(report.contains("Screen capture") && report.contains("Saved records"));
    assert!(!report.contains("capy privacy inventory"));
    assert!(!report.contains("MCP reads") && !report.contains("Daemon"));
    let state: Value = serde_json::from_str(&s.run(&["privacy", "--json"])).unwrap();
    assert_eq!(state["configured_clients"], json!(["Codex"]));
    assert_eq!(state["mcp_paused"], true);
    let resumed = s.run(&["privacy", "resume"]);
    assert!(resumed.contains("Enabled for linked apps") && resumed.contains("Codex"));
}

#[test]
fn balanced_region_ocr_is_independent_of_mode_and_retention() {
    let s = Sandbox::new("balanced-regions");
    let show = || serde_json::from_str::<Value>(&s.run(&["config", "show", "--json"])).unwrap();
    assert_eq!(show()["balanced_region_ocr"], false);
    s.run(&[
        "config",
        "set",
        "--mode",
        "balanced",
        "--balanced-region-ocr",
        "on",
    ]);
    let config = show();
    assert_eq!(config["balanced_region_ocr"], true);
    assert_eq!(config["capture_mode"], "balanced");
    assert_eq!(config["save_images"], false);
    s.run(&["config", "set", "--balanced-region-ocr", "off"]);
    assert_eq!(show()["balanced_region_ocr"], false);
    assert_eq!(show()["capture_mode"], "balanced");
}

#[test]
fn new_installation_policy_and_external_rules() {
    let s = Sandbox::new("policy");
    s.run(&["stop"]);
    assert!(!s.0.join("data").exists() && !s.0.join("config.toml").exists());
    let privacy = || serde_json::from_str::<Value>(&s.run(&["privacy", "--json"])).unwrap();
    let initial = privacy();
    assert_eq!(initial["capture_mode"], "full");
    assert_eq!(initial["save_images"], true);
    assert_eq!(initial["image_days"], 7);
    assert_eq!(initial["mcp_images_on_request"], false);
    let initial_cfg = serde_json::from_str::<Value>(&s.run(&["config", "show", "--json"])).unwrap();
    assert_eq!(initial_cfg["event_capture"], true);
    assert_eq!(initial_cfg["checkpoint_secs"], 2);
    let file = s.0.join("locales/test.toml");
    fs::create_dir(file.parent().unwrap()).unwrap();
    fs::write(&file, "deny_apps=['overlay-only-app']").unwrap();
    s.run(&["config", "set", "--event-capture", "on"]);
    assert!(s
        .run(&["config", "show", "--json"])
        .contains("overlay-only-app"));
    fs::remove_file(file).unwrap();
    assert!(!s
        .run(&["config", "show", "--json"])
        .contains("overlay-only-app"));
    s.run(&["config", "allow", "add", "TextEdit"]);
    assert!(s.run(&["setup", "--preview"]).contains("7 days"));
    assert_eq!(privacy()["capture_mode"], "full");
    let path = s.0.join("config.toml");
    fs::write(&path, "event_capture = true").unwrap();
    assert_eq!(privacy()["capture_mode"], "legacy");
    assert_eq!(privacy()["image_days"], 7);
    fs::write(&path, "retention_days = 0").unwrap();
    assert_eq!(privacy()["save_images"], false);
    let old = "retention_days = 7\n[retention]\nimage_days = 3\n";
    fs::write(&path, old).unwrap();
    let out = s
        .command(&["config", "set", "--retention-days", "0"])
        .output()
        .unwrap();
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("image_days"));
    assert_eq!(fs::read_to_string(path).unwrap(), old);
}

#[test]
fn quick_modes_are_read_only_until_selected_and_keep_custom_policies() {
    let s = Sandbox::new("quick-modes");
    let path = s.0.join("config.toml");
    let mode = |args: &[&str]| serde_json::from_str::<Value>(&s.run(args)).unwrap();
    assert_eq!(mode(&["mode", "--json"])["capture_mode"], "full");
    assert!(s.run(&["mode"]).contains("full"));
    assert!(!s
        .command(&["mode", "legacy"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!path.exists());

    fs::write(
        &path,
        "allow_apps = ['Editor']\n[retention]\nimage_days = 13\n",
    )
    .unwrap();
    for name in ["balanced", "lite", "full"] {
        let result = mode(&["mode", name, "--json"]);
        assert_eq!(result["capture_mode"], name);
        assert_eq!(result["daemon_reloaded"], false);
        let policy = mode(&["privacy", "--json"]);
        assert_eq!(policy["capture_mode"], name);
        assert_eq!(policy["save_images"], name == "full");
        assert_eq!(policy["image_days"], 13);
        assert_eq!(policy["allow_apps"], json!(["Editor"]));
        assert_eq!(policy["mcp_images_on_request"], false);
    }
    assert!(!s.0.join("data").exists());
}

#[test]
fn quick_full_restores_disabled_images() {
    let s = Sandbox::new("quick-full");
    for config in [
        "retention_days = 0",
        "retention_days = 11\n[retention]\nimage_days = 0",
    ] {
        fs::write(s.0.join("config.toml"), config).unwrap();
        s.run(&["config", "mode", "full"]);
        let policy: Value = serde_json::from_str(&s.run(&["privacy", "--json"])).unwrap();
        assert_eq!(policy["capture_mode"], "full");
        assert_eq!(policy["image_days"], 7);
        assert_eq!(policy["save_images"], true);
    }
}

#[test]
fn capture_mode_overrides_survive_unrelated_config_edits() {
    let s = Sandbox::new("modes");
    for mode in ["balanced", "lite", "full"] {
        s.run(&["config", "set", "--mode", mode]);
        s.run(&["config", "set", "--event-capture", "on"]);
        let policy: Value = serde_json::from_str(&s.run(&["privacy", "--json"])).unwrap();
        assert_eq!(policy["capture_mode"], mode);
        assert_eq!(policy["save_images"], mode == "full");
        assert_eq!(policy["image_days"], 7);
    }
}

#[test]
fn config_edit_can_repair_invalid_toml() {
    let s = Sandbox::new("retry");
    let path = s.0.join("config.toml");
    fs::write(&path, "bad = [").unwrap();
    let edit = |program: &str| {
        s.command(&["config", "edit"])
            .env("VISUAL", program)
            .output()
            .unwrap()
    };
    assert!(!edit("/usr/bin/true").status.success());
    assert_eq!(fs::read_to_string(&path).unwrap(), "bad = [");
    let script = s.0.join("repair.sh");
    fs::write(&script, "echo 'retention_days = 5' > \"$1\"").unwrap();
    assert!(edit(&format!("/bin/sh {}", script.display()))
        .status
        .success());
    assert!(fs::read_to_string(path)
        .unwrap()
        .contains("retention_days = 5"));
}

#[test]
fn start_is_a_noop_when_the_daemon_is_running() {
    let s = Sandbox::new("already-running");
    fs::create_dir(s.0.join("data")).unwrap();
    let pid = std::process::id();
    let path = s.0.join("data/capyd.pid");
    fs::write(&path, pid.to_string()).unwrap();
    let owner = fs::File::open(&path).unwrap();
    owner.try_lock().unwrap();
    for args in [&["start"][..], &["start", "--foreground"]] {
        assert_eq!(
            s.run(args).trim(),
            format!("Capy is already running (PID {pid}).")
        );
    }
    assert!(!s.0.join("config.toml").exists());
    assert!(!s.0.join("data/capyd.log").exists());
}

#[test]
fn demo_is_not_a_cli_command() {
    let s = Sandbox::new("removed-demo");
    let out = s.command(&["demo"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("unrecognized subcommand"));
}

#[cfg(target_os = "macos")]
#[test]
fn start_recognizes_legacy_capture_without_a_pid_lock() {
    let s = Sandbox::new("legacy-start");
    let dir = s.0.join("data");
    fs::create_dir(&dir).unwrap();
    let pid_file = dir.join("capyd.pid");
    let exe = s.0.join("capyd");
    fs::copy("/bin/sleep", &exe).unwrap();
    let mut child = Command::new(exe).arg("20").spawn().unwrap();
    let pid = child.id();
    fs::write(&pid_file, pid.to_string()).unwrap();
    let writer = fs::File::create(dir.join("capture.lock")).unwrap();
    assert_eq!(capy::daemon::active_daemon_pid(&pid_file), None);
    writer.try_lock().unwrap();
    assert_eq!(capy::daemon::read_running_pid(&pid_file), None);
    assert_eq!(capy::daemon::active_daemon_pid(&pid_file), Some(pid as i32));
    assert_eq!(
        s.run(&["start"]).trim(),
        format!("Capy is already running (PID {pid}).")
    );
    assert!(!s.0.join("config.toml").exists());
    assert!(!dir.join("capyd.log").exists());
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(capy::daemon::active_daemon_pid(&pid_file), None);
}

#[test]
fn stale_pid_never_controls_an_unrelated_process() {
    let s = Sandbox::new("stale");
    fs::create_dir(s.0.join("data")).unwrap();
    let mut child = Command::new("/bin/sleep").arg("30").spawn().unwrap();
    fs::write(s.0.join("data/capyd.pid"), child.id().to_string()).unwrap();
    let out = s.command(&["stop"]).output().unwrap();
    let alive = child.try_wait().unwrap().is_none();
    let _ = child.kill();
    child.wait().unwrap();
    assert!(out.status.success() && alive);
}

#[test]
fn legacy_writer_does_not_look_stopped() {
    let s = Sandbox::new("legacy-writer");
    fs::create_dir(s.0.join("data")).unwrap();
    fs::write(s.0.join("data/capyd.pid"), "12345").unwrap();
    let writer = fs::File::create(s.0.join("data/capture.lock")).unwrap();
    writer.try_lock().unwrap();
    let out = s.command(&["stop"]).output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("older capyd"));
}

#[test]
fn concurrent_rule_changes_are_not_lost() {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Barrier;
    let s = Sandbox::new("config-concurrent");
    let barrier = Barrier::new(12);
    std::thread::scope(|scope| {
        for i in 0..12 {
            let mut cmd = s.command(&[
                "config",
                if i % 2 == 0 { "allow" } else { "deny" },
                "add",
                &format!("Rule{i}"),
                "--json",
            ]);
            let start = &barrier;
            scope.spawn(move || {
                start.wait();
                let output = cmd.output().unwrap();
                assert!(output.status.success(), "{output:?}");
                let result: Value = serde_json::from_slice(&output.stdout).unwrap();
                assert_eq!(result["added"], json!([format!("Rule{i}")]));
            });
        }
    });
    for (i, kind) in ["allow", "deny"].iter().enumerate() {
        let list: Value =
            serde_json::from_str(&s.run(&["config", kind, "list", "--json"])).unwrap();
        let saved = list[format!("{kind}_apps")].as_array().unwrap();
        for n in (i..12).step_by(2) {
            assert!(saved.contains(&json!(format!("Rule{n}"))));
        }
    }
    assert_eq!(
        fs::metadata(s.0.join("config.toml"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
}

#[test]
fn stale_editor_cannot_overwrite_an_acknowledged_rule() {
    let s = Sandbox::new("config-stale");
    s.run(&["mode", "balanced"]);
    let script = s.0.join("draft.sh");
    fs::write(&script, r#""$TEST_CAPY" --config "$HOME/config.toml" --data-dir "$HOME/data" config deny add NewRule || exit 1
echo 'retention_days = 5' > "$1""#).unwrap();
    let result = s
        .command(&["config", "edit"])
        .env("VISUAL", format!("/bin/sh {}", script.display()))
        .env("TEST_CAPY", env!("CARGO_BIN_EXE_capy"))
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("Settings changed"));
    assert!(s
        .run(&["config", "deny", "list", "--json"])
        .contains("NewRule"));
    assert!(s.run(&["mode", "--json"]).contains("balanced"));
}
