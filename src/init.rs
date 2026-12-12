use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentInitOutcome {
    pub agent_name: String,
    pub config_path: PathBuf,
    pub detected: bool,
    pub action: String, // "configured", "would_configure", "skipped_not_installed"
}

#[derive(Debug, Clone)]
enum ConfigFormat {
    JsonMcpServers,
    CodexToml,
}

struct AgentTarget {
    name: &'static str,
    detected: bool,
    config_path: PathBuf,
    format: ConfigFormat,
}

/// Discover installed AI coding/desktop agents under `home_dir` and inject `capy mcp` configuration.
pub fn auto_configure_mcp_clients(
    home_dir: &Path,
    capy_bin: &Path,
    custom_config: Option<&Path>,
    custom_data_dir: Option<&Path>,
    dry_run: bool,
) -> Result<Vec<AgentInitOutcome>> {
    let mut mcp_args = Vec::new();
    if let Some(cfg) = custom_config {
        mcp_args.push("--config".to_string());
        mcp_args.push(cfg.to_string_lossy().into_owned());
    }
    if let Some(data) = custom_data_dir {
        mcp_args.push("--data-dir".to_string());
        mcp_args.push(data.to_string_lossy().into_owned());
    }
    mcp_args.push("mcp".to_string());

    let claude_code_cfg = home_dir.join(".claude.json");
    let claude_code_detected = claude_code_cfg.exists() || home_dir.join(".claude").exists();

    let claude_desktop_dir = home_dir
        .join("Library")
        .join("Application Support")
        .join("Claude");
    let claude_desktop_detected =
        claude_desktop_dir.exists() || Path::new("/Applications/Claude.app").exists();
    let claude_desktop_cfg = claude_desktop_dir.join("claude_desktop_config.json");

    let cursor_dir = home_dir.join(".cursor");
    let cursor_detected = cursor_dir.exists() || Path::new("/Applications/Cursor.app").exists();
    let cursor_cfg = cursor_dir.join("mcp.json");

    let codex_dir = home_dir.join(".codex");
    let codex_detected = codex_dir.exists();
    let codex_cfg = codex_dir.join("config.toml");

    let antigravity_dir = home_dir.join(".gemini").join("antigravity");
    let antigravity_detected = antigravity_dir.exists();
    let antigravity_cfg = antigravity_dir.join("mcp_config.json");

    let targets = vec![
        AgentTarget {
            name: "Claude Code",
            detected: claude_code_detected,
            config_path: claude_code_cfg,
            format: ConfigFormat::JsonMcpServers,
        },
        AgentTarget {
            name: "Claude Desktop",
            detected: claude_desktop_detected,
            config_path: claude_desktop_cfg,
            format: ConfigFormat::JsonMcpServers,
        },
        AgentTarget {
            name: "Codex",
            detected: codex_detected,
            config_path: codex_cfg,
            format: ConfigFormat::CodexToml,
        },
        AgentTarget {
            name: "Antigravity",
            detected: antigravity_detected,
            config_path: antigravity_cfg,
            format: ConfigFormat::JsonMcpServers,
        },
        AgentTarget {
            name: "Cursor",
            detected: cursor_detected,
            config_path: cursor_cfg,
            format: ConfigFormat::JsonMcpServers,
        },
    ];

    let cmd_str = capy_bin.to_string_lossy().into_owned();
    let mut outcomes = Vec::with_capacity(targets.len());

    for t in targets {
        if !t.detected {
            outcomes.push(AgentInitOutcome {
                agent_name: t.name.to_string(),
                config_path: t.config_path,
                detected: false,
                action: "skipped_not_installed".to_string(),
            });
            continue;
        }

        if dry_run {
            outcomes.push(AgentInitOutcome {
                agent_name: t.name.to_string(),
                config_path: t.config_path,
                detected: true,
                action: "would_configure".to_string(),
            });
            continue;
        }

        match t.format {
            ConfigFormat::JsonMcpServers => {
                upsert_json_mcp_server(&t.config_path, &cmd_str, &mcp_args)?;
            }
            ConfigFormat::CodexToml => {
                upsert_codex_toml_mcp_server(&t.config_path, &cmd_str, &mcp_args)?;
            }
        }

        outcomes.push(AgentInitOutcome {
            agent_name: t.name.to_string(),
            config_path: t.config_path,
            detected: true,
            action: "configured".to_string(),
        });
    }

    Ok(outcomes)
}

fn upsert_json_mcp_server(config_path: &Path, command: &str, args: &[String]) -> Result<()> {
    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut root: Value = if config_path.exists() {
        let raw = fs::read_to_string(config_path)
            .with_context(|| format!("Failed to read {}", config_path.display()))?;
        let bak_path = config_path.with_extension("capy.bak");
        let _ = fs::write(&bak_path, &raw);
        if raw.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(&raw)
                .with_context(|| format!("Invalid JSON in {}", config_path.display()))?
        }
    } else {
        json!({})
    };

    let root_obj = root
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("Expected JSON object root in {}", config_path.display()))?;

    let mcp_entry = root_obj
        .entry("mcpServers")
        .or_insert_with(|| json!({}));

    let servers_obj = mcp_entry.as_object_mut().ok_or_else(|| {
        anyhow::anyhow!("Expected `mcpServers` to be an object in {}", config_path.display())
    })?;

    servers_obj.insert(
        "capy".to_string(),
        json!({
            "command": command,
            "args": args
        }),
    );

    let pretty = serde_json::to_string_pretty(&root)?;
    fs::write(config_path, format!("{}\n", pretty))
        .with_context(|| format!("Failed to write {}", config_path.display()))?;
    Ok(())
}

fn upsert_codex_toml_mcp_server(config_path: &Path, command: &str, args: &[String]) -> Result<()> {
    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut doc: toml::Value = if config_path.exists() {
        let raw = fs::read_to_string(config_path)
            .with_context(|| format!("Failed to read {}", config_path.display()))?;
        let bak_path = config_path.with_extension("capy.bak");
        let _ = fs::write(&bak_path, &raw);
        if raw.trim().is_empty() {
            toml::Value::Table(toml::map::Map::new())
        } else {
            toml::from_str(&raw)
                .with_context(|| format!("Invalid TOML in {}", config_path.display()))?
        }
    } else {
        toml::Value::Table(toml::map::Map::new())
    };

    let root_tbl = doc
        .as_table_mut()
        .ok_or_else(|| anyhow::anyhow!("Expected TOML table root in {}", config_path.display()))?;

    let mcp_servers = root_tbl
        .entry("mcp_servers")
        .or_insert_with(|| toml::Value::Table(toml::map::Map::new()))
        .as_table_mut()
        .ok_or_else(|| anyhow::anyhow!("Expected `[mcp_servers]` table in {}", config_path.display()))?;

    let mut capy_tbl = toml::map::Map::new();
    capy_tbl.insert(
        "command".to_string(),
        toml::Value::String(command.to_string()),
    );
    capy_tbl.insert(
        "args".to_string(),
        toml::Value::Array(
            args.iter()
                .map(|a| toml::Value::String(a.clone()))
                .collect(),
        ),
    );
    mcp_servers.insert("capy".to_string(), toml::Value::Table(capy_tbl));

    let serialized = toml::to_string_pretty(&doc)?;
    fs::write(config_path, serialized)
        .with_context(|| format!("Failed to write {}", config_path.display()))?;
    Ok(())
}
