use crate::cli::daemon::resolve_sibling_capyd;
use anyhow::{anyhow, Result};
use capy::config::CapyPaths;
use capy::init::{
    client_next_step, configure_mcp_clients, discover_mcp_clients, mcp_snippet, AgentInitOutcome,
};
use capy::mcp::{load_mcp_verification, McpVerificationState};
use capy::ui::{shorten_home, ClientPickerItem, Theme};
use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};

/// Keep new MCP grants working after a Homebrew upgrade. Only use an alias
/// when it already resolves to this installation.
pub(super) fn mcp_binary() -> Result<PathBuf> {
    let bin = resolve_sibling_capyd()?;
    Ok(stable_mcp_path(&bin).unwrap_or(bin))
}

pub(super) fn stable_mcp_path(bin: &Path) -> Option<PathBuf> {
    let cellar = bin.ancestors().nth(4)?;
    if !bin.ancestors().nth(3)?.ends_with("Cellar/capy") {
        return None;
    }
    let alias = cellar.parent()?.join("opt/capy/bin").join(bin.file_name()?);
    (alias.canonicalize().ok()? == bin.canonicalize().ok()?).then_some(alias)
}

pub(super) const ACCESS_TITLE: &str = "Agent access";

pub(super) struct AccessSelectionResult {
    pub configured: Vec<AgentInitOutcome>,
    pub revoked: Vec<AgentInitOutcome>,
}

fn client_status_text(
    c: &capy::init::AgentClientStatus,
    verification: &McpVerificationState,
) -> &'static str {
    if c.mcp_enabled {
        if let Some(activity) = verification.match_client(&c.id, &c.agent_name) {
            if activity.keychain_denied_at.is_some() {
                return "Keychain denied (capy doctor)";
            }
            if activity.last_tool_call_at.is_some() {
                return "verified";
            }
            if activity.initialized_at.is_some() {
                return "connected (unverified)";
            }
        }
        "configured (unverified)"
    } else if c.detected {
        "detected"
    } else {
        "not detected"
    }
}

fn print_agent_list(
    ui: &Theme,
    discovered: &[capy::init::AgentClientStatus],
    verification: &McpVerificationState,
) {
    ui.print_section("AI Clients (MCP Access)");
    for (idx, c) in discovered.iter().enumerate() {
        let name = format!("{:<19}", c.agent_name);
        let slug = format!("{:<15}", c.id);
        let status = client_status_text(c, verification);
        let state = if status == "verified" {
            ui.green("verified")
        } else if c.mcp_enabled {
            ui.amber(status)
        } else if c.detected {
            ui.dim("detected (not granted)")
        } else {
            ui.dim("not detected")
        };
        let icon = if status == "verified" {
            ui.green("✓")
        } else if c.mcp_enabled {
            ui.amber("◐")
        } else if c.detected {
            ui.accent("○")
        } else {
            ui.dim("○")
        };
        println!(
            "  {} {:>2}. {}  {}  {}{}{}",
            icon,
            idx + 1,
            if c.detected || c.mcp_enabled {
                ui.bold(&name)
            } else {
                ui.dim(&name)
            },
            ui.dim(&slug),
            state,
            ui.dot_sep(),
            ui.dim(&shorten_home(&c.config_path))
        );
    }
}

fn print_access_hints(ui: &Theme) {
    println!("  Verified means a tool call succeeded, even if no records matched.");
    println!(
        "\n  {}  {}",
        ui.dim("Manage:"),
        ui.bold(&format!("capy  (select {ACCESS_TITLE})"))
    );
    println!(
        "  {}  {}",
        ui.dim("Other MCP clients"),
        ui.bold("capy agents --snippet")
    );
}

pub(super) fn cmd_agents(
    as_json: bool,
    snippet: bool,
    config: Option<&Path>,
    data: Option<&Path>,
) -> Result<()> {
    if snippet {
        let doc = mcp_snippet(&mcp_binary()?, config, data)?;
        println!("{}", serde_json::to_string_pretty(&doc)?);
        return Ok(());
    }
    let home = dirs::home_dir().ok_or_else(|| anyhow!("Cannot resolve user home directory"))?;
    let discovered = discover_mcp_clients(&home);
    if as_json {
        println!("{}", serde_json::to_string_pretty(&discovered)?);
        return Ok(());
    }
    let paths = CapyPaths::resolve(config, data)?;
    let verification = load_mcp_verification(&paths.db_file);
    let ui = Theme::detect();
    ui.print_header("Capy Agents", "AI clients & MCP access status");
    print_agent_list(&ui, &discovered, &verification);
    print_access_hints(&ui);
    Ok(())
}

pub(super) fn pick_and_apply_mcp_access(
    paths: &CapyPaths,
    custom_cfg: Option<&Path>,
    custom_data: Option<&Path>,
    first_run: bool,
) -> Result<AccessSelectionResult> {
    let home = dirs::home_dir().ok_or_else(|| anyhow!("Cannot resolve user home directory"))?;
    let mcp_bin = mcp_binary()?;
    let mut discovered = discover_mcp_clients(&home);
    discovered.sort_by_key(|c| {
        (
            !c.mcp_enabled,
            !c.detected,
            c.agent_name.to_ascii_lowercase(),
        )
    });
    let verification = load_mcp_verification(&paths.db_file);

    let ui = Theme::detect();
    if !capy::ui::MenuSession::active() {
        ui.print_header(
            if first_run {
                "Connect an AI client"
            } else {
                "Capy Agents"
            },
            if first_run {
                "Choose one client to start (you can add more later)"
            } else {
                "Manage MCP access for AI clients"
            },
        );
    }
    if first_run {
        println!(
            "  Pick one AI client you use right now; you can add more anytime in Agent access."
        );
    } else {
        println!("  Agents may send search results to their AI provider.");
    }
    if capy::mcp::access_paused(&paths.db_file) {
        println!("  Agent access stays paused until you resume it.");
    }

    if !io::stdin().is_terminal() {
        print_agent_list(&ui, &discovered, &verification);
        println!(
            "\n  {}",
            ui.dim("No AI client configs were modified (explicit opt-in required).")
        );
        print_access_hints(&ui);
        return Ok(AccessSelectionResult {
            configured: Vec::new(),
            revoked: Vec::new(),
        });
    }

    let detected_count = discovered
        .iter()
        .filter(|c| c.detected || c.mcp_enabled)
        .count();
    let section_meta = if detected_count > 0 && detected_count < discovered.len() {
        format!(
            "Showing {detected_count} detected · press f for all {} · capy agents --snippet",
            discovered.len()
        )
    } else {
        "Other MCP clients · capy agents --snippet".to_string()
    };
    ui.print_section_with_meta("Agents", &section_meta);

    let mut picker_items: Vec<ClientPickerItem> = discovered
        .iter()
        .map(|c| ClientPickerItem {
            label: c.agent_name.clone(),
            status: client_status_text(c, &verification).to_string(),
            config_path: shorten_home(&c.config_path),
            detected: c.detected || c.mcp_enabled,
            initially_selected: c.mcp_enabled,
            selected: c.mcp_enabled,
        })
        .collect();

    let Some(final_selection) = ui.prompt_client_picker(&mut picker_items, true)? else {
        if !first_run {
            println!(
                "  {}",
                ui.dim("Cancelled. No AI client configs were modified.")
            );
        }
        return Ok(AccessSelectionResult {
            configured: Vec::new(),
            revoked: Vec::new(),
        });
    };

    let mut grant_ids: Vec<String> = Vec::new();
    let mut revoke_ids: Vec<String> = Vec::new();
    for (c, &picked) in discovered.iter().zip(final_selection.iter()) {
        if picked && !c.mcp_enabled {
            grant_ids.push(c.id.clone());
        } else if !picked && c.mcp_enabled {
            revoke_ids.push(c.id.clone());
        }
    }

    if grant_ids.is_empty() && revoke_ids.is_empty() {
        if !first_run {
            println!(
                "  {}",
                ui.dim("No changes selected. AI client configs were left untouched.")
            );
        }
        return Ok(AccessSelectionResult {
            configured: Vec::new(),
            revoked: Vec::new(),
        });
    }

    let outcomes = configure_mcp_clients(
        &home,
        &mcp_bin,
        custom_cfg,
        custom_data,
        &grant_ids,
        &revoke_ids,
        false,
    )?;

    let configured: Vec<AgentInitOutcome> = outcomes
        .iter()
        .filter(|o| o.action == "configured")
        .cloned()
        .collect();
    let revoked: Vec<AgentInitOutcome> = outcomes
        .iter()
        .filter(|o| o.action == "revoked")
        .cloned()
        .collect();

    Ok(AccessSelectionResult {
        configured,
        revoked,
    })
}

pub(super) fn cmd_mcp_access(
    paths: &CapyPaths,
    custom_cfg: Option<&Path>,
    custom_data: Option<&Path>,
) -> Result<()> {
    let result = pick_and_apply_mcp_access(paths, custom_cfg, custom_data, false)?;
    if result.configured.is_empty() && result.revoked.is_empty() {
        return Ok(());
    }

    let ui = Theme::detect();
    ui.open_page(&format!("{ACCESS_TITLE}  /  Changes"))?;
    for o in &result.configured {
        let name = format!("{:<19}", o.agent_name);
        println!(
            "  {} {}  {}{}{}",
            ui.green("✓"),
            ui.bold(&name),
            ui.green("Config written"),
            ui.dot_sep(),
            ui.dim(&shorten_home(&o.config_path))
        );
    }
    for o in &result.revoked {
        let name = format!("{:<19}", o.agent_name);
        println!(
            "  {} {}  {}{}{}",
            ui.amber("−"),
            ui.bold(&name),
            ui.amber("Access removed"),
            ui.dot_sep(),
            ui.dim(&shorten_home(&o.config_path))
        );
    }

    if !result.configured.is_empty() {
        println!();
        if result.configured.len() == 1 {
            let client = &result.configured[0];
            println!(
                "  {} {}",
                ui.accent_bold("Next step:"),
                client_next_step(&client.id, &client.agent_name)
            );
        } else {
            println!(
                "  {} Restart the updated AI clients, open a new chat, and ask: \"What was I just working on?\"",
                ui.accent_bold("Next step:")
            );
            for client in &result.configured {
                if client.id == "codex" {
                    println!(
                        "  Codex: {}",
                        client_next_step(&client.id, &client.agent_name)
                    );
                }
            }
        }
        println!(
            "  {}",
            ui.dim("Status will update to verified after the first MCP query succeeds (`capy status`).")
        );
    }
    ui.wait_for_back("Home")?;
    Ok(())
}
