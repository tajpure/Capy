//! User-level macOS configurations. A marker must belong to the client itself:
//! installing VS Code does not imply that all its extensions are installed.
use super::ConfigFormat::{self, *};
use std::path::{Path, PathBuf};

pub(super) struct Client {
    pub id: &'static str,
    pub name: &'static str,
    pub format: ConfigFormat,
    path: &'static str,
    marker: &'static str,
    app: Option<&'static str>,
}

macro_rules! clients {
    (@app) => { None };
    (@app $name:literal) => { Some($name) };
    ($($id:literal, $name:literal, $format:ident, $path:literal, $marker:literal $(, $app:literal)?;)+) => {
        pub const SUPPORTED_CLIENT_IDS: &[&str] = &[$($id),+];
        pub(super) const CLIENTS: &[Client] = &[$(Client {
            id: $id, name: $name, format: $format, path: $path, marker: $marker,
            app: clients!(@app $($app)?),
        }),+];
    };
}

clients! {
    "claude-code", "Claude Code", Standard, ".claude.json", ".claude";
    "claude-desktop", "Claude Desktop", Standard, "Library/Application Support/Claude/claude_desktop_config.json", "Library/Application Support/Claude", "Claude";
    "codex", "Codex", Codex, ".codex/config.toml", ".codex", "Codex";
    "antigravity", "Antigravity", Standard, ".gemini/config/mcp_config.json", ".gemini/antigravity", "Antigravity";
    "cursor", "Cursor", Standard, ".cursor/mcp.json", ".cursor", "Cursor";
    "amazon-q", "Amazon Q", Standard, ".aws/amazonq/default.json", ".aws/amazonq";
    "augment", "Augment Code", Standard, ".augment/settings.json", ".augment";
    "cline", "Cline (VS Code)", Standard, "Library/Application Support/Code/User/globalStorage/saoudrizwan.claude-dev/settings/cline_mcp_settings.json", "Library/Application Support/Code/User/globalStorage/saoudrizwan.claude-dev";
    "cline-cli", "Cline CLI", Standard, ".cline/data/settings/cline_mcp_settings.json", ".cline";
    "codebuddy", "CodeBuddy IDE", Standard, ".codebuddy/mcp.json", ".codebuddy", "CodeBuddy";
    "continue", "Continue IDE", Standard, ".continue/mcpServers/capy.json", ".continue";
    "copilot-cli", "GitHub Copilot CLI", Copilot, ".copilot/mcp-config.json", ".copilot";
    "droid", "Factory Droid", Stdio, ".factory/mcp.json", ".factory";
    "gemini-cli", "Gemini CLI", Standard, ".gemini/settings.json", ".gemini/oauth_creds.json";
    "goose", "Goose", Goose, ".config/goose/config.yaml", ".config/goose", "Goose";
    "hermes", "Hermes Agent", Hermes, ".hermes/config.yaml", ".hermes";
    "iflow", "iFlow CLI", Standard, ".iflow/settings.json", ".iflow";
    "jetbrains", "JetBrains AI", Standard, ".jetbrains/mcp/mcp.json", ".jetbrains";
    "junie", "JetBrains Junie", Standard, ".junie/mcp/mcp.json", ".junie";
    "kilo-code", "Kilo Code", Local, ".config/kilo/kilo.jsonc", ".config/kilo";
    "kimi-cli", "Kimi Code CLI", Standard, ".kimi/mcp.json", ".kimi";
    "kiro", "Kiro IDE & CLI", Standard, ".kiro/settings/mcp.json", ".kiro", "Kiro";
    "lm-studio", "LM Studio", Standard, ".lmstudio/mcp.json", ".lmstudio", "LM Studio";
    "openclaw", "OpenClaw", OpenClaw, ".openclaw/openclaw.json", ".openclaw", "OpenClaw";
    "opencode", "OpenCode", Local, ".config/opencode/opencode.json", ".config/opencode", "OpenCode";
    "qoder", "Qoder", Standard, ".qoder/settings.json", ".qoder", "Qoder";
    "qwen-code", "Qwen Code", Standard, ".qwen/settings.json", ".qwen";
    "roo-code", "Roo Code (VS Code)", Standard, "Library/Application Support/Code/User/globalStorage/rooveterinaryinc.roo-cline/settings/mcp_settings.json", "Library/Application Support/Code/User/globalStorage/rooveterinaryinc.roo-cline";
    "trae", "TRAE", Standard, "Library/Application Support/Trae/User/mcp.json", "Library/Application Support/Trae", "Trae";
    "trae-cn", "TRAE CN", Standard, "Library/Application Support/Trae CN/User/mcp.json", "Library/Application Support/Trae CN", "Trae CN";
    "trae-solo", "TRAE SOLO", Standard, "Library/Application Support/TRAE SOLO/User/mcp.json", "Library/Application Support/TRAE SOLO", "TRAE SOLO";
    "trae-solo-cn", "TRAE SOLO CN", Standard, "Library/Application Support/TRAE SOLO CN/User/mcp.json", "Library/Application Support/TRAE SOLO CN", "TRAE SOLO CN";
    "vibe", "Mistral Vibe", Vibe, ".vibe/config.toml", ".vibe";
    "vscode", "VS Code", VsCode, "Library/Application Support/Code/User/mcp.json", "Library/Application Support/Code", "Visual Studio Code";
    "vscode-insiders", "VS Code Insiders", VsCode, "Library/Application Support/Code - Insiders/User/mcp.json", "Library/Application Support/Code - Insiders", "Visual Studio Code - Insiders";
    "warp", "Warp", Standard, ".warp/.mcp.json", ".warp", "Warp";
    "windsurf", "Windsurf", Standard, ".codeium/windsurf/mcp_config.json", ".codeium/windsurf", "Windsurf";
    "zed", "Zed", Zed, ".config/zed/settings.json", ".config/zed", "Zed";
}

impl Client {
    pub fn locate(&self, home: &Path) -> (PathBuf, bool) {
        let path = home.join(self.path);
        let alternate = match self.id {
            "antigravity" => Some(".gemini/antigravity/mcp_config.json"),
            "opencode" => Some(".config/opencode/opencode.jsonc"),
            "kilo-code" => Some(".config/kilo/kilo.json"),
            "lm-studio" => Some(".cache/lm-studio/mcp.json"),
            _ => None,
        };
        let path = alternate
            .map(|p| home.join(p))
            .filter(|alt| alt.exists() && !path.exists())
            .unwrap_or(path);
        let detected = path.exists()
            || home.join(self.marker).exists()
            || self.app.is_some_and(|name| {
                let bundle = format!("Applications/{name}.app");
                home.join(&bundle).is_dir() || Path::new("/").join(bundle).is_dir()
            });
        (path, detected)
    }
}

pub fn normalize_client_id(raw: &str) -> Option<&'static str> {
    fn key(name: &str) -> String {
        name.chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
            .collect()
    }
    let input = key(raw);
    let id = match input.as_str() {
        "gemini" => "geminicli",
        "copilot" | "githubcopilot" => "copilotcli",
        "visualstudiocode" | "vscodecopilot" => "vscode",
        "kirocli" | "kiroide" => "kiro",
        "qwen" => "qwencode",
        "kimi" | "kimicode" => "kimicli",
        "roo" => "roocode",
        "kilo" => "kilocode",
        "auggie" => "augment",
        "factory" => "droid",
        _ => &input,
    };
    CLIENTS
        .iter()
        .find(|c| key(c.id) == id || key(c.name) == id)
        .map(|c| c.id)
}

/// Tailored single next step after writing MCP configuration for a client.
pub fn client_next_step(id: &str, agent_name: &str) -> String {
    match id {
        "codex" => "Restart Codex, open a new chat, and ask: \"What was I just working on?\" (or call resume_context / query_sessions).".into(),
        "claude-code" => "Start a new Claude Code session (`claude`), then ask: \"What was I just working on?\"".into(),
        "claude-desktop" => "Quit and reopen Claude Desktop (⌘Q), then ask: \"What was I just working on?\"".into(),
        "cursor" => "Restart or reload Cursor, open Agent chat, and ask: \"What was I just working on?\"".into(),
        "vscode" | "vscode-insiders" => format!(
            "Reload {agent_name} (⌘⇧P → Reload Window), open Chat, and ask: \"What was I just working on?\""
        ),
        "antigravity" => "Restart Antigravity, open a new conversation, and ask: \"What was I just working on?\"".into(),
        "gemini-cli" | "opencode" | "goose" | "hermes" | "cline-cli" | "copilot-cli"
        | "kimi-cli" | "qwen-code" | "iflow" | "droid" | "vibe" => format!(
            "Start a new {agent_name} session, then ask: \"What was I just working on?\""
        ),
        _ => format!(
            "Restart {agent_name}, open a new chat, and ask: \"What was I just working on?\""
        ),
    }
}
