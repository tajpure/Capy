use crate::cli::daemon::resolve_sibling_capyd;
use anyhow::{anyhow, Result};
use capy::config::CapyPaths;
use capy::init::{configure_mcp_clients, discover_mcp_clients, mcp_snippet};
use capy::ui::{shorten_home, MultiSelectItem, Theme};
use std::io::{self, IsTerminal};
use std::path::Path;

pub(super) const ACCESS_TITLE: &str = "Agent access";

fn print_agent_list(ui: &Theme, discovered: &[capy::init::AgentClientStatus]) {
    ui.print_section("AI Clients (MCP Access)");
    for (idx, c) in discovered.iter().enumerate() {
        let name = format!("{:<19}", c.agent_name);
        let slug = format!("{:<15}", c.id);
        let state = if c.mcp_enabled {
            ui.green("configured")
        } else if c.detected {
            ui.amber("detected (not granted)")
        } else {
            ui.dim("not detected")
        };
        let icon = if c.mcp_enabled {
            ui.green("✓")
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
        let doc = mcp_snippet(&resolve_sibling_capyd()?, config, data)?;
        println!("{}", serde_json::to_string_pretty(&doc)?);
        return Ok(());
    }
    let home = dirs::home_dir().ok_or_else(|| anyhow!("Cannot resolve user home directory"))?;
    let discovered = discover_mcp_clients(&home);
    if as_json {
        println!("{}", serde_json::to_string_pretty(&discovered)?);
        return Ok(());
    }
    let ui = Theme::detect();
    ui.print_header("Capy Agents", "AI clients & MCP access status");
    print_agent_list(&ui, &discovered);
    print_access_hints(&ui);
    Ok(())
}

pub(super) fn cmd_mcp_access(
    paths: &CapyPaths,
    custom_cfg: Option<&Path>,
    custom_data: Option<&Path>,
) -> Result<()> {
    let home = dirs::home_dir().ok_or_else(|| anyhow!("Cannot resolve user home directory"))?;
    let mcp_bin = resolve_sibling_capyd()?;
    let mut discovered = discover_mcp_clients(&home);
    discovered.sort_by_key(|c| {
        (
            !c.mcp_enabled,
            !c.detected,
            c.agent_name.to_ascii_lowercase(),
        )
    });

    let ui = Theme::detect();
    if !capy::ui::MenuSession::active() {
        ui.print_header("Capy Agents", "Manage MCP access for AI clients");
    }
    println!("  Agents may send results to their AI provider.");
    if capy::mcp::access_paused(&paths.db_file) {
        println!("  Agent access stays paused until you resume it.");
    }

    if !io::stdin().is_terminal() {
        print_agent_list(&ui, &discovered);
        println!(
            "\n  {}",
            ui.dim("No AI client configs were modified (explicit opt-in required).")
        );
        print_access_hints(&ui);
        return Ok(());
    }

    ui.print_section_with_meta("Agents", "Other MCP clients · capy agents --snippet");
    let mut picker_items: Vec<MultiSelectItem> = discovered
        .iter()
        .map(|c| {
            let status_tag = if c.mcp_enabled {
                "configured"
            } else if c.detected {
                "detected"
            } else {
                "not detected"
            };
            MultiSelectItem {
                label: format!("{:<19}", c.agent_name),
                detail: format!("{status_tag:<12}  {}", shorten_home(&c.config_path)),
                detected: c.detected || c.mcp_enabled,
                selected: c.mcp_enabled,
            }
        })
        .collect();

    let Some(final_selection) = ui.prompt_multi_select(&mut picker_items)? else {
        println!(
            "  {}",
            ui.dim("Cancelled. No AI client configs were modified.")
        );
        return Ok(());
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
        println!(
            "  {}",
            ui.dim("No changes selected. AI client configs were left untouched.")
        );
        return Ok(());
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

    ui.open_page(&format!("{ACCESS_TITLE}  /  Changes"))?;
    let mut changed_count = 0;
    for o in &outcomes {
        let name = format!("{:<19}", o.agent_name);
        match o.action.as_str() {
            "configured" => {
                changed_count += 1;
                println!(
                    "  {} {}  {}{}{}",
                    ui.green("✓"),
                    ui.bold(&name),
                    ui.green("Access added"),
                    ui.dot_sep(),
                    ui.dim(&shorten_home(&o.config_path))
                );
            }
            "revoked" => {
                changed_count += 1;
                println!(
                    "  {} {}  {}{}{}",
                    ui.amber("−"),
                    ui.bold(&name),
                    ui.amber("Access removed"),
                    ui.dot_sep(),
                    ui.dim(&shorten_home(&o.config_path))
                );
            }
            _ => continue,
        }
    }

    if changed_count > 0 {
        println!(
            "\n  {} {}",
            ui.green("✓"),
            ui.bold("Configuration saved. Restart the updated AI clients to apply changes.")
        );
        if grant_ids.iter().any(|id| id == "codex") {
            println!(
                "  Codex: open a new chat after restart and try Capy's get_timeline_overview."
            );
        }
    }
    ui.wait_for_back("Home")?;
    Ok(())
}
