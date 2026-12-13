//! Generate the isolated MCP response used by scripts/demo/render.sh.
use anyhow::{Context, Result};
use capy::db::{CapyDb, NewSession};
use capy::mcp::handle_jsonrpc_message;
use capy::pipeline::estimate_tokens;
use chrono::Local;
use serde_json::json;
use std::path::Path;

fn main() -> Result<()> {
    let mut db = CapyDb::in_memory(Path::new(":memory:"))?;
    let now = Local::now().timestamp();
    for (age, app, title, text) in [
        (120, "Claude", "Free shipping", "Free shipping starts at $50.\nFound in shipping.js: total > 50\nNext: test the $50 boundary."),
        (90, "Terminal", "Store tests", "shipping.js  FAIL  $50 order: expected $0, received $5"),
        (60, "Messages", "Dinner", "Pick up dinner at six."),
        (30, "Codex", "New chat", "Continue from Claude."),
    ] {
        db.insert_session_with_frames(&NewSession {
            source_type: "screen".into(), app_bundle_id: format!("demo.{app}"),
            app_name: app.into(), window_title: Some(title.into()), url: None,
            context_anchor: None, content: text.into(), token_estimate: estimate_tokens(text),
            started_at: now-age, ended_at: now-age+15,
        }, &[])?;
    }
    let req = json!({"jsonrpc":"2.0", "id":1, "method":"tools/call",
        "params":{"name":"resume_context","arguments":{"source_app":"Claude"}}});
    let reply = handle_jsonrpc_message(&db, &req).context("Missing MCP response")?;
    let text = reply["result"]["content"][0]["text"]
        .as_str()
        .context("No checkpoint")?;
    anyhow::ensure!(
        reply["result"]["isError"] == false
            && text.contains("shipping.js")
            && text.contains("FAIL")
            && !text.contains("Dinner"),
        "Demo handoff failed"
    );
    println!("{}", json!({"sample":true,"request":req,"response":reply}));
    Ok(())
}
