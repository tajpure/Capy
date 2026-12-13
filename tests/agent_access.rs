use capy::init::{
    configure_mcp_clients, discover_mcp_clients, normalize_client_id, SUPPORTED_CLIENT_IDS,
};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

struct Home(PathBuf);
impl Home {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("capy-agents-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn write(&self, file: &str, data: &str) {
        let path = self.0.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }

    fn apply(&self, grant: &str, revoke: &str, dry_run: bool) -> anyhow::Result<()> {
        configure_mcp_clients(
            &self.0,
            Path::new("/Applications/Capy Test/capyd"),
            Some(Path::new("/tmp/demo config.toml")),
            Some(Path::new("/tmp/中文 data")),
            &[grant.into()],
            &[revoke.into()],
            dry_run,
        )?;
        Ok(())
    }
}
impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn every_client_round_trips_in_an_isolated_home() {
    let home = Home::new("all");
    let ids = SUPPORTED_CLIENT_IDS.join(",");
    home.apply(&ids, "", true).unwrap();
    assert_eq!(fs::read_dir(&home.0).unwrap().count(), 0);
    home.apply(&ids, "", false).unwrap();
    let clients = discover_mcp_clients(&home.0);
    assert_eq!(clients.len(), SUPPORTED_CLIENT_IDS.len());
    let args = json!([
        "--config",
        "/tmp/demo config.toml",
        "--data-dir",
        "/tmp/中文 data",
        "mcp"
    ]);
    for c in &clients {
        assert!(c.detected && c.mcp_enabled, "{c:?}");
        assert_eq!(normalize_client_id(&c.agent_name), Some(c.id.as_str()));
        let raw = fs::read_to_string(&c.config_path).unwrap();
        let cmd = "/Applications/Capy Test/capyd";
        match c.id.as_str() {
            "codex" | "vibe" => {
                let doc = raw.parse::<toml::Table>().unwrap();
                let entry = if c.id == "vibe" {
                    &doc["mcp_servers"][0]
                } else {
                    &doc["mcp_servers"]["capy"]
                };
                assert_eq!(entry["command"].as_str(), Some(cmd));
                assert_eq!(serde_json::to_value(&entry["args"]).unwrap(), args);
            }
            "hermes" | "goose" => {
                let doc = raw.parse::<yaml_edit::Document>().unwrap();
                let (key, program) = if c.id == "goose" {
                    ("extensions", "cmd")
                } else {
                    ("mcp_servers", "command")
                };
                let entry = doc.get_mapping(key).unwrap().get_mapping("capy").unwrap();
                assert_eq!(
                    entry.get(program).unwrap().as_scalar().unwrap().as_string(),
                    cmd
                );
                let values = entry.get("args").unwrap();
                let list = values.as_sequence().unwrap();
                for (i, v) in args.as_array().unwrap().iter().enumerate() {
                    assert_eq!(
                        list.get(i).unwrap().as_scalar().unwrap().as_string(),
                        *v,
                        "{raw}"
                    );
                }
            }
            id => {
                let doc: Value =
                    serde_json::from_str(&raw).unwrap_or_else(|_| panic!("{id}: {raw}"));
                let entry = match id {
                    "vscode" | "vscode-insiders" => &doc["servers"]["capy"],
                    "zed" => &doc["context_servers"]["capy"],
                    "openclaw" => &doc["mcp"]["servers"]["capy"],
                    "opencode" | "kilo-code" => {
                        assert_eq!(
                            doc["mcp"]["capy"],
                            json!({"type":"local","enabled":true,
                            "command":[cmd,"--config","/tmp/demo config.toml","--data-dir","/tmp/中文 data","mcp"]})
                        );
                        continue;
                    }
                    _ => &doc["mcpServers"]["capy"],
                };
                assert_eq!(entry["command"], cmd, "{id}");
                assert_eq!(entry["args"], args, "{id}");
                match id {
                    "vscode" | "vscode-insiders" | "droid" => assert_eq!(entry["type"], "stdio"),
                    "copilot-cli" => assert_eq!(entry["tools"], json!(["*"])),
                    "openclaw" => assert_eq!(entry["transport"], "stdio"),
                    _ => {}
                }
            }
        }
    }
    home.apply(&ids, "", false).unwrap();
    home.apply("", &ids, false).unwrap();
    for c in discover_mcp_clients(&home.0) {
        assert!(!c.mcp_enabled, "{c:?}");
        assert!(!fs::read_to_string(c.config_path).unwrap().contains("capyd"));
    }
}

#[test]
fn preserves_jsonc_yaml_and_per_server_approval_settings() {
    let home = Home::new("comments");
    let files = [
        (
            ".config/opencode/opencode.jsonc",
            "{ // keep\n \"mcp\":{\"other\":{},\"capy\":{\"enabled\":false,\"timeout\":1500,},},}",
        ),
        (
            "Library/Application Support/Code/User/mcp.json",
            "{ // keep\n \"servers\":{\"other\":{}},\"inputs\":[],}",
        ),
        (
            ".kiro/settings/mcp.json",
            r#"{"keep":1,"mcpServers":{"other":{},"capy":{"disabled":true,"autoApprove":["review"]}}}"#,
        ),
        (
            ".openclaw/openclaw.json",
            "{ // keep\n mcp:{servers:{other:{command:'hello'}}}}",
        ),
        (
            ".hermes/config.yaml",
            "# keep\nmodel: foo\nmcp_servers:\n  other:\n    command: node\n",
        ),
        (
            ".config/goose/config.yaml",
            "# keep\nextensions:\n  other:\n    enabled: true\n    type: builtin\n",
        ),
        (
            ".vibe/config.toml",
            "# keep\n[[mcp_servers]]\nname='other'\n",
        ),
        (".config/zed/settings.json", "{ // keep\n \"other\":true, }"),
    ];
    for (path, content) in files {
        home.write(path, content);
    }
    let ids = "OpenCode, VS Code, kiro, hermes,goose,vibe,zed,openclaw";
    assert!(discover_mcp_clients(&home.0).iter().all(|c| !c.mcp_enabled));
    home.apply(ids, "", false).unwrap();
    for (path, content) in files {
        let raw = fs::read_to_string(home.0.join(path)).unwrap();
        assert!(
            raw.contains("capyd") && raw.contains("keep") && raw.contains("other"),
            "{path} {raw}"
        );
        for attr in ["1500", "review", "inputs"] {
            if content.contains(attr) {
                assert!(raw.contains(attr), "{raw}");
            }
        }
    }
    home.apply("", ids, false).unwrap();
    for (path, _) in files {
        let raw = fs::read_to_string(home.0.join(path)).unwrap();
        assert!(
            !raw.contains("capyd") && raw.contains("keep") && raw.contains("other"),
            "{path} {raw}"
        );
    }
}

#[test]
fn invalid_selection_does_not_apply_earlier_changes() {
    let home = Home::new("invalid");
    home.write(".config/zed/settings.json", r#"{"context_servers":[]}"#);
    assert!(home.apply("codex,zed", "", false).is_err());
    assert!(!home.0.join(".codex").exists());
    assert!(home.apply("codex", "", false).is_ok());
    assert!(!home.0.join(".config/zed/settings.capy.bak").exists());
}

#[test]
fn snippet_uses_the_mcp_binary_and_absolute_overrides_without_writing() {
    let home = Home::new("manual");
    let output = Command::new(env!("CARGO_BIN_EXE_capy"))
        .env("HOME", &home.0)
        .current_dir(&home.0)
        .args([
            "agents",
            "--snippet",
            "--config",
            "my config.toml",
            "--data-dir",
            "my data",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
    let entry = &doc["mcpServers"]["capy"];
    assert_eq!(entry["command"], env!("CARGO_BIN_EXE_capyd"));
    assert_eq!(
        entry["args"],
        json!([
            "--config",
            home.0.canonicalize().unwrap().join("my config.toml"),
            "--data-dir",
            home.0.canonicalize().unwrap().join("my data"),
            "mcp"
        ])
    );
    assert_eq!(fs::read_dir(&home.0).unwrap().count(), 0);
}

#[test]
fn honors_client_specific_paths_without_selecting_sibling_apps() {
    let home = Home::new("paths");
    home.write(".gemini/antigravity/mcp_config.json", "{}");
    home.write(
        ".codex/config.toml",
        r#"mcp_servers = { capy = { enabled = false, disabled_tools = ["review"] } }"#,
    );
    home.write(".vibe/config.toml", "mcp_servers = []\n");
    home.write("Library/Application Support/Code/User/settings.json", "{}");
    let before = discover_mcp_clients(&home.0);
    for id in ["gemini-cli", "cline", "roo-code"] {
        assert!(!before.iter().find(|c| c.id == id).unwrap().detected);
    }
    home.apply(
        "antigravity,codex,vibe,vscode,github-copilot,gemini,kiro-cli,windsurf,kimi,qwen",
        "",
        false,
    )
    .unwrap();
    for path in [
        ".gemini/antigravity/mcp_config.json",
        ".gemini/settings.json",
        ".kiro/settings/mcp.json",
        ".copilot/mcp-config.json",
        "Library/Application Support/Code/User/mcp.json",
        ".codeium/windsurf/mcp_config.json",
        ".kimi/mcp.json",
        ".qwen/settings.json",
        ".codex/config.toml",
        ".vibe/config.toml",
    ] {
        assert!(
            fs::read_to_string(home.0.join(path))
                .unwrap()
                .contains("capyd"),
            "{path}"
        );
    }
    assert!(fs::read_to_string(home.0.join(".codex/config.toml"))
        .unwrap()
        .contains("review"));
    assert!(!home.0.join(".gemini/config/mcp_config.json").exists());
}
